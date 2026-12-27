//! A TIP can keep a single composition per thread even after a successful
//! SetFocus on another document. Own one STA, TIP and document per session.
//! Only owned requests and results cross the channel, never COM interfaces.
use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::oneshot;

use super::{diag::tsf_step, registry::TipInfo, Apartment, TsfSession};
use crate::backend::RimeBackend;
use crate::proto::rime_service_v2::{KeyEvent, RimeContextProto};

// Each live session owns native resources. Bound the cost of abandoned RPC sessions.
const MAX_SESSIONS: usize = 32;
type Job = Box<dyn FnOnce(&mut TsfSession) + Send>;

struct Worker {
    sender: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn start(info: TipInfo, ui_less: bool, wine_compat: bool) -> Result<Self, String> {
        let (sender, jobs) = mpsc::channel::<Job>();
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("tsf-session".into())
            .spawn(move || {
                let result =
                    unsafe { Apartment::new(info, ui_less, wine_compat) }.and_then(|sta| {
                        sta.open_document()
                            .ok_or_else(|| "TSF document creation failed".into())
                    });
                let mut session = match result {
                    Ok(session) => session,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                loop {
                    match jobs.recv_timeout(Duration::from_millis(20)) {
                        Ok(job) => job(&mut session),
                        Err(RecvTimeoutError::Timeout) => session.sta.pump_thread_messages("idle"),
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(|e| format!("TSF thread: {e}"))?;
        let worker = Self {
            sender: Some(sender),
            thread: Some(thread),
        };
        started
            .recv()
            .map_err(|_| "TSF worker exited during startup")??;
        Ok(worker)
    }

    async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut TsfSession) -> T + Send + 'static,
    ) -> Option<T> {
        let (reply, result) = oneshot::channel();
        self.sender
            .as_ref()?
            .send(Box::new(move |session| {
                let _ = reply.send(f(session));
            }))
            .ok()?;
        result.await.ok()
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
        if wine_compat && info.clsid == super::registry::WETYPE {
            // ActivateEx returns before WeType's external engine is ready. It can
            // acknowledge then drop early keys. Give it a startup grace period
            // while the first STA pumps messages, before binding the RPC port.
            // Do not send synthetic keys or delay each additional OpenSession.
            thread::sleep(Duration::from_secs(2));
        }
        Ok(Self {
            info,
            ui_less,
            wine_compat,
            show_window: false,
            first,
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

#[tonic::async_trait]
impl RimeBackend for TsfRimeAdapter {
    async fn open_session(&mut self) -> Option<usize> {
        if self.sessions.len() >= MAX_SESSIONS {
            tracing::warn!("TSF session limit reached");
            return None;
        }
        let id = self.next_id.checked_add(1)?;
        let worker = match self.first.take() {
            Some(first) => first,
            None => Worker::start(self.info.clone(), self.ui_less, self.wine_compat)
                .map_err(|e| tracing::error!("TSF session: {e}"))
                .ok()?,
        };
        if self.show_window {
            worker
                .call(|session| {
                    session.show_window = true;
                    session.text.show_and_focus();
                })
                .await?;
        }
        self.next_id = id;
        self.sessions.insert(id, worker);
        tsf_step(format!("[tsf] open_session: done session_id={id}"));
        Some(id)
    }

    async fn destroy_session(&mut self, id: usize) {
        self.sessions.remove(&id);
    }

    async fn process_key(&mut self, id: usize, key: &KeyEvent) -> bool {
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

    async fn get_context(&mut self, id: usize) -> RimeContextProto {
        let Some(worker) = self.sessions.get(&id) else {
            return RimeContextProto::default();
        };
        worker
            .call(TsfSession::get_context)
            .await
            .unwrap_or_default()
    }

    async fn get_commit(&mut self, id: usize) -> Option<String> {
        self.sessions
            .get(&id)?
            .call(|s| {
                s.collect_commit(None);
                s.pending_commit.take()
            })
            .await?
    }

    async fn select_candidate(&mut self, id: usize, index: usize) -> bool {
        let Some(worker) = self.sessions.get(&id) else {
            return false;
        };
        worker
            .call(move |s| s.select_candidate(index))
            .await
            .unwrap_or(false)
    }
}
