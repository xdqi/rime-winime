//! A TIP can keep a single composition per thread even after a successful
//! SetFocus on another document. Own one STA, TIP and document per session.
//! Only owned requests and results cross the channel, never COM interfaces.
use futures_channel::oneshot;
use futures_intrusive::sync::Mutex;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::LazyLock;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::{diag::tsf_step, registry::TipInfo, Apartment, TsfSession};
use crate::win_model::{Context, KeyEvent};

// Each live session owns native resources. Bound the cost of abandoned RPC sessions.
const MAX_SESSIONS: usize = 32;
type Job = Box<dyn FnOnce(&Rc<Apartment>, &mut Option<TsfSession>) + Send>;

// Win32 foreground input and the clipboard are shared by all session STAs.
// Fair handoff prevents an idle try_lock from overtaking a waiting STA job.
static DESKTOP: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new((), true));

struct Worker {
    sender: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
    #[cfg(ime_companion)]
    delivery: Option<String>,
}

impl Worker {
    fn start(info: TipInfo, ui_less: bool, wine_compat: bool) -> Result<Self, String> {
        let (sender, jobs) = mpsc::channel::<Job>();
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("tsf-session".into())
            .spawn(move || {
                #[cfg(ime_companion)]
                let _guard = crate::StaGuard;
                let result =
                    unsafe { Apartment::new(info, ui_less, wine_compat) }.and_then(|sta| {
                        let sta = Rc::new(sta);
                        let document = sta.open_document().ok_or("TSF document creation failed")?;
                        Ok((sta, Some(document)))
                    });
                let (sta, mut session) = match result {
                    Ok(pair) => pair,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                loop {
                    match jobs.recv_timeout(Duration::from_millis(20)) {
                        Ok(job) => job(&sta, &mut session),
                        Err(RecvTimeoutError::Timeout) => Self::pump_idle(&sta),
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(|e| format!("TSF thread: {e}"))?;
        let worker = Self {
            sender: Some(sender),
            thread: Some(thread),
            #[cfg(ime_companion)]
            delivery: None,
        };
        started
            .recv()
            .map_err(|_| "TSF worker exited during startup")??;
        Ok(worker)
    }

    fn reopen(&self) -> bool {
        self.transition(|sta, slot| {
            sta.pump_thread_messages("before_reopen");
            use windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState;
            if slot.is_some()
                || sta.capped.get()
                || !sta.ui_empty()
                || unsafe { SetKeyboardState(&[0; 256]) }.is_err()
            {
                return false;
            }
            sta.state.recycled.set(true);
            *slot = sta.open_document();
            slot.as_ref().is_some_and(TsfSession::ready_for_reuse)
        })
    }

    fn retire(self) -> Option<Self> {
        if !self.transition(|_, slot| slot.take().is_some_and(|mut s| s.detach())) {
            return None;
        }
        #[cfg(ime_companion)]
        let worker = {
            let mut worker = self;
            worker.delivery = None;
            worker
        };
        #[cfg(not(ime_companion))]
        let worker = self;
        Some(worker)
    }

    // The adapter already owns DESKTOP. Complete the transition on the STA
    // before giving up the permit, even if an EXE RPC is cancelled.
    fn transition(
        &self,
        f: impl FnOnce(&Rc<Apartment>, &mut Option<TsfSession>) -> bool + Send + 'static,
    ) -> bool {
        let (reply, result) = mpsc::sync_channel(1);
        let job: Job = Box::new(move |sta, slot| {
            let _ = reply.send(f(sta, slot));
        });
        if self.sender.as_ref().is_some_and(|tx| tx.send(job).is_ok()) {
            if let Ok(ok) = result.recv() {
                return ok;
            }
        }
        #[cfg(ime_companion)]
        crate::mark_terminal();
        false
    }

    fn pump_idle(sta: &Apartment) {
        use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_QS_SENDMESSAGE};

        // A TIP timer may restore the clipboard during another session's paste.
        // Never block the STA on a permit that its own queued job can hold.
        if !Self::try_pump_idle(|| sta.pump_thread_messages("idle")) {
            // A peer can be waiting on a synchronous window message. Service
            // sends without dequeuing timers.
            unsafe {
                let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_QS_SENDMESSAGE);
            }
        }
    }

    fn try_pump_idle(pump: impl FnOnce()) -> bool {
        let Some(_permit) = DESKTOP.try_lock() else {
            return false;
        };
        // Drop before the permit, not after the STA's session destructors.
        #[cfg(ime_companion)]
        let _guard = crate::StaGuard;
        #[cfg(ime_companion)]
        if crate::check_alive().is_err() {
            return false;
        }
        pump();
        true
    }

    async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut TsfSession) -> T + Send + 'static,
    ) -> Option<T> {
        // The RPC mutex is released if its waiter is cancelled. The queued
        // STA job can still move focus, so it must own the desktop until the
        // TIP and the post-key message pump have both finished.
        let permit = DESKTOP.lock().await;
        // An idle pump may have failed while we were waiting for its permit.
        #[cfg(ime_companion)]
        crate::check_alive().ok()?;
        let (reply, result) = oneshot::channel();
        self.sender
            .as_ref()?
            .send(Box::new(move |_, session| {
                let _permit = permit;
                #[cfg(ime_companion)]
                let _guard = crate::StaGuard;
                #[cfg(ime_companion)]
                if crate::check_alive().is_err() {
                    return;
                }
                let _ = reply.send(f(session.as_mut().expect("active TSF document")));
            }))
            .map_err(|_| {
                #[cfg(ime_companion)]
                crate::mark_terminal();
            })
            .ok()?;
        let result = result.await;
        #[cfg(ime_companion)]
        if result.is_err() {
            crate::mark_terminal();
        }
        result.ok()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                tracing::error!("TSF worker panicked");
            }
        }
    }
}

pub struct TsfRimeAdapter {
    info: TipInfo,
    ui_less: bool,
    wine_compat: bool,
    show_window: bool,
    first: Option<Worker>,
    idle: Vec<Worker>,
    sessions: HashMap<usize, Worker>,
    next_id: usize,
}

impl TsfRimeAdapter {
    pub(super) fn new_with_ui_mode(
        info: TipInfo,
        ui_less: bool,
        wine_compat: bool,
    ) -> Result<Self, String> {
        // Keep startup fail-fast, and avoid loading the first TIP on the RPC deadline.
        let first = Some(Worker::start(info.clone(), ui_less, wine_compat)?);
        if let Some(grace) = super::tip_policy::startup_grace(info.clsid, wine_compat) {
            // Only before binding the RPC port, while the first STA pumps messages.
            thread::sleep(grace);
        }
        Ok(Self {
            info,
            ui_less,
            wine_compat,
            show_window: false,
            first,
            idle: Vec::new(),
            sessions: HashMap::new(),
            next_id: 0,
        })
    }

    /// Opt in to a real foreground edit control on a dedicated desktop.
    pub fn with_visible_editor(mut self, show: bool) -> Self {
        self.show_window = show;
        self
    }
}

impl TsfRimeAdapter {
    pub(crate) async fn open_async(&mut self) -> Option<usize> {
        if self.sessions.len() >= MAX_SESSIONS {
            tracing::warn!("TSF session limit reached");
            return None;
        }
        let id = self.next_id.checked_add(1)?;
        let worker = match self.first.take() {
            Some(first) => first,
            None => {
                // Opening the document pumps messages outside Worker::call.
                let _permit = DESKTOP.lock().await;
                #[cfg(ime_companion)]
                crate::check_alive().ok()?;
                match self.idle.pop() {
                    Some(worker) if worker.reopen() => worker,
                    retired => {
                        drop(retired);
                        #[cfg(ime_companion)]
                        crate::check_alive().ok()?;
                        Worker::start(self.info.clone(), self.ui_less, self.wine_compat)
                            .map_err(|e| tracing::error!("TSF session: {e}"))
                            .ok()?
                    }
                }
            }
        };
        if self.show_window {
            let shown = worker
                .call(|session| {
                    session.text.show_and_focus();
                    session.capture_editor = true;
                })
                .await;
            // A peer may be unwinding on the desktop. Keep the unpublished
            // worker with its owner until process exit on terminal failure.
            #[cfg(ime_companion)]
            if shown.is_none() {
                self.first = Some(worker);
                return None;
            }
            shown?;
        }
        self.next_id = id;
        self.sessions.insert(id, worker);
        tsf_step(format!("[tsf] open_session: done session_id={id}"));
        Some(id)
    }

    pub(crate) async fn close_async(&mut self, id: usize) {
        // Never transfer a live document or its delivery slot to the idle pool.
        let _permit = DESKTOP.lock().await;
        #[cfg(ime_companion)]
        if crate::check_alive().is_err() {
            return;
        }
        let Some(worker) = self.sessions.remove(&id) else {
            return;
        };
        if !self.show_window
            && super::tip_policy::reusable_sta(self.info.clsid, self.ui_less, self.wine_compat)
        {
            if let Some(idle) = worker.retire() {
                self.idle.push(idle);
            }
        }
    }

    pub(crate) async fn key_async(&mut self, id: usize, key: &KeyEvent) -> bool {
        let Some(worker) = self.sessions.get(&id) else {
            return false;
        };
        tsf_step(format!(
            "[tsf] process_key: session_id={id} keycode={} modifier=0x{:X}",
            key.keycode, key.modifier
        ));
        let key = key.to_owned();
        worker
            .call(move |s| s.process_key(&key))
            .await
            .unwrap_or(false)
    }

    pub(crate) async fn context_async(&mut self, id: usize) -> Context {
        let Some(worker) = self.sessions.get(&id) else {
            return Context::default();
        };
        worker
            .call(TsfSession::get_context)
            .await
            .unwrap_or_default()
    }

    pub(crate) async fn take_commit_async(&mut self, id: usize) -> Option<String> {
        self.sessions
            .get(&id)?
            .call(|s| {
                s.collect_commit(None);
                s.pending_commit.take()
            })
            .await?
    }

    pub(crate) async fn select_async(&mut self, id: usize, index: usize) -> bool {
        let Some(worker) = self.sessions.get(&id) else {
            return false;
        };
        worker
            .call(move |s| s.select_candidate(index))
            .await
            .unwrap_or(false)
    }
}

#[cfg(ime_companion)]
impl crate::Companion for TsfRimeAdapter {
    fn delivery(&mut self, id: usize) -> Option<&mut Option<String>> {
        self.sessions.get_mut(&id).map(|w| &mut w.delivery)
    }

    fn shutdown(&mut self) -> Result<(), i32> {
        // A panicking STA may still be pumping in its destructors. Never start
        // another teardown after it signals terminal failure.
        let _permit = futures_executor::block_on(DESKTOP.lock());
        crate::check_alive()?;
        self.first.take();
        while !self.idle.is_empty() {
            crate::check_alive()?;
            self.idle.pop();
        }
        while let Some(id) = self.sessions.keys().next().copied() {
            crate::check_alive()?;
            self.sessions.remove(&id);
        }
        crate::check_alive()
    }
}

#[cfg(all(test, ime_companion))]
#[test]
#[ignore = "sets the process-wide terminal state; run alone"]
fn disconnected_sta_is_terminal() {
    let (sender, jobs) = mpsc::channel();
    drop(jobs);
    let worker = Worker {
        sender: Some(sender),
        thread: None,
        delivery: None,
    };
    assert_eq!(futures_executor::block_on(worker.call(|_| false)), None);
    assert_eq!(crate::check_alive(), Err(ime_companion_abi::TERMINAL));
    assert!(DESKTOP.try_lock().is_some());
}

#[cfg(all(test, ime_companion))]
#[test]
#[ignore = "sets the process-wide terminal state; run alone"]
fn idle_panic_blocks_waiting_job() {
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    let (sender, jobs) = mpsc::channel();
    let worker = Worker {
        sender: Some(sender),
        thread: None,
        delivery: None,
    };
    let mut job = std::pin::pin!(worker.call(|_| ()));
    let mut cx = Context::from_waker(Waker::noop());
    // Keep the outer thread guard alive: the waiting owner can reacquire the
    // desktop before the failing STA has finished unwinding its session.
    let _thread = crate::StaGuard;
    let mut queued = false;
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Worker::try_pump_idle(|| {
            queued = job.as_mut().poll(&mut cx).is_pending();
            panic!("simulated idle pump failure");
        });
    }));
    assert!(queued && failure.is_err());
    assert_eq!(job.as_mut().poll(&mut cx), Poll::Ready(None));
    assert!(matches!(jobs.try_recv(), Err(mpsc::TryRecvError::Empty)));
    assert_eq!(crate::check_alive(), Err(ime_companion_abi::TERMINAL));
    assert!(DESKTOP.try_lock().is_some());

    // Simulate close and stop already past the export's entry check. Neither
    // may destroy a peer when it acquires the desktop after that same failure.
    let (peer, inbox) = mpsc::channel();
    let session = Worker {
        sender: Some(peer),
        thread: None,
        delivery: None,
    };
    let mut adapter = TsfRimeAdapter {
        info: TipInfo {
            clsid: Default::default(),
            description: String::new(),
            dll_path: String::new(),
            lang_id: 0,
            profile_guid: Default::default(),
        },
        ui_less: true,
        wine_compat: false,
        show_window: false,
        first: None,
        idle: Vec::new(),
        sessions: HashMap::from([(1, session)]),
        next_id: 1,
    };
    futures_executor::block_on(adapter.close_async(1));
    assert!(adapter.sessions.contains_key(&1));
    let mut state = crate::State::Live {
        owner: unsafe { crate::GetCurrentThreadId() },
        backend: Box::new(adapter),
    };
    assert_eq!(
        crate::dispatch(
            &mut state,
            ime_companion_abi::STOP,
            0,
            0,
            0,
            None,
            std::ptr::null_mut()
        ),
        Err(ime_companion_abi::TERMINAL)
    );
    assert!(matches!(inbox.try_recv(), Err(mpsc::TryRecvError::Empty)));
}

#[cfg(all(test, not(ime_companion)))]
mod tests {
    use super::*;
    use crate::backend::RimeBackend;
    use crate::proto::rime_service_v2::KeyEvent;

    #[tokio::test]
    async fn cancelled_waiter_does_not_release_the_desktop_before_its_job() {
        // Hold A's job in the queue, then cancel the RPC that submitted it.
        let (tx_a, rx_a) = mpsc::channel();
        let (tx_b, rx_b) = mpsc::channel();
        let a = Worker {
            sender: Some(tx_a),
            thread: None,
        };
        let b = Worker {
            sender: Some(tx_b),
            thread: None,
        };
        tokio::select! {
            biased;
            _ = a.call(|_| ()) => panic!("job completed without an STA"),
            _ = std::future::ready(()) => {}
        }
        let job = rx_a.try_recv().unwrap();
        assert!(DESKTOP.try_lock().is_none(), "idle pump must defer");
        let mut next = Box::pin(b.call(|_| ()));
        tokio::select! {
            biased;
            _ = &mut next => panic!("job completed without an STA"),
            _ = std::future::ready(()) => {}
        }
        assert!(matches!(rx_b.try_recv(), Err(mpsc::TryRecvError::Empty)));
        drop(job);
        assert!(
            DESKTOP.try_lock().is_none(),
            "an idle pump must not overtake the queued waiter"
        );
        tokio::select! {
            biased;
            _ = &mut next => panic!("job completed without an STA"),
            _ = std::future::ready(()) => {}
        }
        drop(rx_b.try_recv().unwrap());
        assert_eq!(next.await, None);
    }

    fn sogou() -> TsfRimeAdapter {
        unsafe {
            TsfRimeAdapter::from_options_with_ui_mode(
                Some("{E7EA138E-69F8-11D7-A6EA-00065B844310}"),
                None,
                Some(r"C:\windows\system32\SogouTSF.ime"),
                true,
            )
        }
        .unwrap()
    }

    #[tokio::test]
    #[ignore = "requires Sogou 16.11 in an isolated headless x64 Wine prefix"]
    async fn document_pumps_wait_for_the_active_job() {
        let mut adapter = sogou();
        let id = adapter.open_session().await.unwrap();
        // Simulate a job that outlived its RPC. Both opening a new document
        // and dropping the existing one pump queued messages on their STA.
        let permit = DESKTOP.lock().await;
        let opened = tokio::select! {
            biased;
            _ = adapter.open_session() => true,
            _ = std::future::ready(()) => false,
        };
        let closed = tokio::select! {
            biased;
            _ = adapter.destroy_session(id) => true,
            _ = std::future::ready(()) => false,
        };
        drop(permit);
        assert!(!opened && !closed, "opened={opened}, closed={closed}");
        adapter.destroy_session(id).await;
        assert!(adapter.open_session().await.is_some());
    }

    #[tokio::test]
    #[ignore = "requires Sogou 16.11 in an isolated headless x64 Wine prefix"]
    async fn only_a_dispatched_release_allows_recycling() {
        use xkeysym::key;
        let mut adapter = sogou();
        for ctrl in [true, false] {
            let id = adapter.open_session().await.unwrap();
            for keycode in [key::n, key::BackSpace] {
                assert!(
                    adapter
                        .process_key(
                            id,
                            &KeyEvent {
                                keycode,
                                modifier: 0
                            }
                        )
                        .await
                );
            }
            let up = KeyEvent {
                keycode: key::BackSpace,
                modifier: (1 << 30) | if ctrl { 4 } else { 0 },
            };
            adapter.process_key(id, &up).await;
            adapter.destroy_session(id).await;
            assert_eq!(adapter.idle.len(), usize::from(!ctrl));
        }
    }

    #[tokio::test]
    #[ignore = "requires Sogou 16.11 in an isolated headless x64 Wine prefix"]
    async fn unavailable_editor_preserves_composition() {
        use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
        use xkeysym::key;
        let mut adapter = sogou();
        let a = adapter.open_session().await.unwrap();
        let b = adapter.open_session().await.unwrap();
        let down = |keycode| KeyEvent {
            keycode,
            modifier: 0,
        };
        for id in [a, b] {
            for k in [key::n, key::i] {
                assert!(adapter.process_key(id, &down(k)).await);
            }
        }
        let before = adapter.get_context(a).await;
        let enable = |session: &mut TsfSession, enabled| unsafe {
            assert!(session.capture_editor);
            let _ = EnableWindow(session.text.hwnd(), enabled);
        };
        adapter.sessions[&a]
            .call(move |s| enable(s, false))
            .await
            .unwrap();
        assert!(!adapter.process_key(a, &down(key::space)).await);
        assert_eq!(adapter.get_context(a).await, before);
        assert!(adapter.get_commit(a).await.is_none());
        assert!(adapter.get_commit(b).await.is_none());
        adapter.sessions[&a]
            .call(move |s| enable(s, true))
            .await
            .unwrap();
        assert!(adapter.process_key(a, &down(key::space)).await);
        assert_eq!(adapter.get_commit(a).await.as_deref(), Some("你"));
    }
}
