//! Each session owns a Wine-created thread. Only owned models cross it.
//! The reactor, transport, queue and worker pool are ABI-neutral; a zero-sized
//! [`BackendOps`] selects the compiled ABI side without duplicating them.
use crate::{
    queue::{Command, Error, Outcome, Reply},
    registry_core::ResolvedTip,
    win_model::{Context, KeyEvent},
};
use std::{
    collections::HashMap,
    sync::{
        mpsc::{self, RecvTimeoutError, SyncSender},
        Mutex,
    },
    time::Duration,
};

// The FIFO owner holds this permit through each job, including open and
// teardown. An idle STA can service sent messages but must not dispatch
// clipboard timers during another session's paste.
static DESKTOP: Mutex<()> = Mutex::new(());

#[derive(Clone)]
pub enum Config {
    Imm {
        path: String,
        show_window: bool,
    },
    Tsf {
        clsid: u128,
        ui_less: bool,
        wine_compat: bool,
        show_window: bool,
        dll: Option<String>,
    },
}

/// Operations shared by the IMM and TSF sessions. Sessions are created and
/// dropped on their own Wine STA thread, so they are intentionally not `Send`.
pub(crate) trait ImmSession {
    fn key(&mut self, key: KeyEvent) -> Result<bool, String>;
    fn select(&mut self, index: u32) -> Result<bool, String>;
    fn context(&mut self) -> Result<Context, String>;
    fn take_commit(&mut self) -> Result<Option<String>, String>;
}
pub(crate) trait TsfSession {
    fn key(&mut self, key: KeyEvent) -> Result<bool, String>;
    fn select(&mut self, index: u32) -> Result<bool, String>;
    fn context(&mut self) -> Result<Context, String>;
    fn take_commit(&mut self) -> Option<String>;
    fn pump_edits(&self);
    fn park(&mut self) -> bool;
    fn reopen(&mut self) -> bool;
}

/// Zero-sized selector for one compiled Windows ABI side. Sessions never leave
/// their Wine thread; only this marker and plain data cross thread boundaries.
pub(crate) trait BackendOps: Copy + Send + Sync + 'static {
    type Imm: ImmSession + 'static;
    type Tsf: TsfSession + 'static;

    fn open_imm(path: &str, show_window: bool) -> Result<Self::Imm, String>;
    fn open_tsf(
        clsid: u128,
        ui_less: bool,
        dll: Option<&str>,
        wine_compat: bool,
        show_window: bool,
    ) -> Result<Self::Tsf, String>;
    fn resolve_tip(
        clsid: Option<&str>,
        name: Option<&str>,
        dll: Option<&str>,
    ) -> Result<ResolvedTip, String>;
    /// Windows thread ID of the caller through the active ABI side.
    fn current_thread_id() -> u32;
    /// Service pending sent messages without removing queued keyboard input.
    fn peek_send_message();
    #[cfg(tsf_controls)]
    fn run_tsf_controls() -> Result<(), String>;
}

enum Session<B: BackendOps> {
    Imm(Box<B::Imm>),
    Tsf(Box<B::Tsf>),
}
impl<B: BackendOps> Session<B> {
    fn open(config: Config) -> Result<Self, String> {
        match config {
            Config::Imm { path, show_window } => {
                B::open_imm(&path, show_window).map(Box::new).map(Self::Imm)
            }
            Config::Tsf {
                clsid,
                ui_less,
                wine_compat,
                show_window,
                dll,
            } => B::open_tsf(clsid, ui_less, dll.as_deref(), wine_compat, show_window)
                .map(Box::new)
                .map(Self::Tsf),
        }
    }
    fn execute(&mut self, command: Command) -> Result<Reply, String> {
        macro_rules! call {
            ($method:ident($($arg:expr),*))=>{match self {Self::Imm(s)=>s.$method($($arg),*),Self::Tsf(s)=>s.$method($($arg),*)}};
        }
        Ok(match command {
            Command::Key(_, key) => {
                let accepted = call!(key(key))?;
                let request_release = accepted
                    && matches!(self, Self::Tsf(_))
                    && key.keycode == xkeysym::key::BackSpace
                    && key.modifier == 0;
                Reply::Key {
                    accepted,
                    request_release,
                }
            }
            Command::Select(_, index) => Reply::Flag(call!(select(index))?),
            Command::Context(_) => Reply::Context(call!(context())?),
            Command::Commit(_) => Reply::Commit(match self {
                Self::Imm(session) => session.take_commit()?,
                Self::Tsf(session) => session.take_commit(),
            }),
            Command::Close(_) => Reply::Flag(match self {
                Self::Tsf(session) => session.park(),
                _ => false,
            }),
            Command::Open => Reply::Flag(match self {
                Self::Tsf(session) => session.reopen(),
                _ => false,
            }),
        })
    }
}

type Job = (Command, SyncSender<Outcome>);
struct Worker {
    jobs: SyncSender<Job>,
    handle: winelib::thread::JoinHandle<()>,
}
impl Worker {
    fn start<B: BackendOps>(config: Config) -> Result<Self, String> {
        let (jobs, rx) = mpsc::sync_channel::<Job>(1);
        let (ready, opened) = mpsc::sync_channel(1);
        let handle = winelib::thread::try_spawn(move || {
            let mut session = match Session::<B>::open(config) {
                Ok(s) => s,
                Err(e) => {
                    let _ = ready.send(Err(e));
                    return;
                }
            };
            if ready.send(Ok(())).is_err() {
                return;
            }
            loop {
                let (command, tx) = match rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(job) => job,
                    Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {
                        if let Ok(_idle) = DESKTOP.try_lock() {
                            if let Session::Tsf(ref sta) = session {
                                sta.pump_edits();
                                continue;
                            }
                        }
                        // SendMessage may block another worker even while the
                        // foreground permit is held. Leave queued input alone.
                        B::peek_send_message();
                        continue;
                    }
                };
                let result = session.execute(command).map_err(|e| {
                    tracing::warn!("IME operation failed: {e}");
                    Error::Rejected
                });
                if tx.send(result).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
        let worker = Self { jobs, handle };
        match opened
            .recv()
            .unwrap_or_else(|_| Err("Wine session stopped during startup".into()))
        {
            Ok(()) => Ok(worker),
            Err(e) => {
                let _ = worker.stop();
                Err(e)
            }
        }
    }
    fn call(&self, command: Command) -> Outcome {
        let (tx, rx) = mpsc::sync_channel(1);
        self.jobs.send((command, tx)).map_err(|_| Error::Terminal)?;
        rx.recv().map_err(|_| Error::Terminal)?
    }
    fn stop(self) -> Result<(), Error> {
        drop(self.jobs);
        self.handle.join().map_err(|_| Error::Terminal)
    }
}

pub struct Engine<B: BackendOps> {
    config: Config,
    initial: Option<Worker>,
    idle: Vec<Worker>,
    sessions: HashMap<usize, Worker>,
    next: usize,
    _backend: std::marker::PhantomData<fn() -> B>,
}
impl<B: BackendOps> Engine<B> {
    pub fn start(config: Config) -> Result<Self, String> {
        // Validate actual IME initialization before allowing the reactor to bind.
        let first = {
            let _desktop = DESKTOP.lock().unwrap();
            Worker::start::<B>(config.clone())?
        };
        if matches!(
            &config,
            Config::Tsf {
                clsid: crate::registry_core::WETYPE,
                wine_compat: true,
                ..
            }
        ) {
            // Let the first STA pump while WeType's external engine starts.
            // This grace is not a readiness signal or a per-session wait.
            std::thread::sleep(Duration::from_secs(2));
        }
        Ok(Self {
            config,
            initial: Some(first),
            idle: Vec::new(),
            sessions: HashMap::new(),
            next: 1,
            _backend: std::marker::PhantomData,
        })
    }
    fn acquire(&mut self) -> Result<Worker, Error> {
        if let Some(first) = self.initial.take() {
            return Ok(first);
        }
        while let Some(worker) = self.idle.pop() {
            match worker.call(Command::Open) {
                Ok(Reply::Flag(true)) => return Ok(worker),
                Err(Error::Terminal) => {
                    let _ = worker.stop();
                    return Err(Error::Terminal);
                }
                _ => worker.stop()?,
            }
        }
        Worker::start::<B>(self.config.clone()).map_err(|e| {
            tracing::error!("IME session startup failed: {e}");
            Error::Failed
        })
    }
    pub fn execute(&mut self, command: Command) -> Outcome {
        let _desktop = DESKTOP.lock().unwrap();
        match command {
            Command::Open => {
                if self.sessions.len() >= 32 {
                    tracing::warn!("IME session limit reached");
                    return Err(Error::Failed);
                }
                let id = self.next;
                self.next = id.checked_add(1).ok_or(Error::Terminal)?;
                let worker = self.acquire()?;
                self.sessions.insert(id, worker);
                tracing::debug!(
                    session_id = id,
                    active = self.sessions.len(),
                    "opened IME session"
                );
                Ok(Reply::Opened(id))
            }
            Command::Close(id) => {
                if let Some(worker) = self.sessions.remove(&id) {
                    match worker.call(command) {
                        Ok(Reply::Flag(true)) => {
                            self.idle.push(worker);
                            tracing::debug!(
                                session_id = id,
                                idle = self.idle.len(),
                                "parked IME session"
                            );
                        }
                        Err(Error::Terminal) => {
                            let _ = worker.stop();
                            return Err(Error::Terminal);
                        }
                        _ => {
                            worker.stop()?;
                            tracing::debug!(session_id = id, "closed IME session");
                        }
                    }
                }
                Ok(Reply::Flag(true))
            }
            Command::Key(id, _)
            | Command::Select(id, _)
            | Command::Context(id)
            | Command::Commit(id) => self
                .sessions
                .get(&id)
                .ok_or(Error::UnknownSession)?
                .call(command),
        }
    }
    pub fn stop(self) -> Result<(), String> {
        let _desktop = DESKTOP.lock().unwrap();
        let mut result = Ok(());
        for worker in self
            .initial
            .into_iter()
            .chain(self.idle)
            .chain(self.sessions.into_values())
        {
            if worker.stop().is_err() {
                result = Err("Wine session failed at shutdown".into());
            }
        }
        result
    }
}
