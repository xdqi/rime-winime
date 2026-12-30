//! Wine entry-thread startup, synchronous dispatch and final teardown.
use crate::loader::Companion;
use crate::queue::{self, Command, Outcome, Queue, Reply};
use crate::startup::Startup;
use crate::transport::Endpoint;
use crate::{abi, queue::Error, receive::Owned};
use clap::{Parser, ValueEnum};
use std::thread;
use tokio::sync::oneshot;

#[derive(Clone, Copy, ValueEnum)]
enum Backend {
    Imm,
    Tsf,
}

#[derive(Parser)]
#[command(
    name = "ime_winelib",
    about = "Serve one Windows IME via Linux gRPC v2. Use a dedicated Wine prefix."
)]
struct Args {
    /// Absolute Windows path to the matching, trusted companion DLL.
    #[arg(long, value_name = "DLL")]
    serve: String,
    /// IP:PORT, vsock::PORT (CID ANY) or vsock:1:PORT (local only). Repeat for both transports.
    #[arg(
        long,
        env = "GRPC_BIND_ADDR",
        value_delimiter = ',',
        default_value = "127.0.0.1:50051"
    )]
    bind: Vec<Endpoint>,
    #[arg(long, env = "GRPC_IME_TYPE", value_enum, default_value = "imm")]
    ime_type: Backend,
    /// Native by default. Explicit byte cutoffs require an experimental routing build.
    #[arg(long, env = "GRPC_IME_HEAP", value_enum, default_value = "auto")]
    ime_heap: crate::heap::Policy,
    #[arg(
        long,
        env = "GRPC_IME_PATH",
        default_value = r"C:\Windows\system32\SogouPY.ime"
    )]
    ime_path: String,
    #[arg(long, env = "GRPC_TIP_CLSID")]
    tip_clsid: Option<String>,
    #[arg(long, env = "GRPC_TIP_NAME")]
    tip_name: Option<String>,
    #[arg(long, env = "GRPC_TIP_DLL")]
    tip_dll: Option<String>,
    #[arg(long, env = "GRPC_TSF_UI_LESS")]
    tsf_ui_less: bool,
    #[arg(long, env = "GRPC_TSF_WINE_COMPAT")]
    tsf_wine_compat: bool,
    #[arg(long, env = "GRPC_SHOW_WINDOW")]
    show_window: bool,
}

impl Args {
    fn start(&self, engine: &Companion) -> Result<(), String> {
        let startup = match self.ime_type {
            Backend::Imm => Startup::Imm(&self.ime_path),
            Backend::Tsf => Startup::Tsf {
                clsid: self.tip_clsid.as_deref(),
                name: self.tip_name.as_deref(),
                dll: self.tip_dll.as_deref(),
                ui_less: self.tsf_ui_less,
                wine_compat: self.tsf_wine_compat,
            },
        };
        // The dedicated prefix and IME configuration are trusted deployment inputs.
        unsafe { startup.start(engine.api, self.show_window) }
    }
}

fn execute(engine: &Companion, command: Command, accept: &dyn Fn() -> bool) -> Outcome {
    let status = match command {
        Command::Open => engine.scalar(abi::OPEN, 0, 0, 0),
        Command::Close(id) => engine.scalar(abi::CLOSE, id as u64, 0, 0),
        Command::Key(id, key) => engine.key(id as u64, key.keycode, key.modifier),
        Command::Select(id, index) => engine.scalar(abi::SELECT, id as u64, index, 0),
        Command::Context(id) | Command::Commit(id) => {
            let op = if matches!(command, Command::Context(_)) {
                abi::CONTEXT
            } else {
                abi::COMMIT
            };
            let (result, value) = engine.read(op, id as u64, accept);
            if result == 1 {
                return value
                    .map(|owned| match owned {
                        Owned::Context(c) => Reply::Context(c),
                        Owned::Commit(c) => Reply::Commit(c),
                    })
                    .ok_or(Error::Terminal);
            }
            result
        }
    };
    match (command, status) {
        (_, n) if n < 0 => Err(match i32::try_from(n).ok() {
            Some(abi::UNKNOWN_SESSION) => Error::UnknownSession,
            Some(abi::FAILED) => Error::Failed,
            Some(abi::UNACKED) => Error::Unacked,
            Some(abi::REJECTED) => Error::Rejected,
            _ => Error::Terminal,
        }),
        (Command::Open, n) if n > 0 => usize::try_from(n)
            .map(Reply::Opened)
            .map_err(|_| Error::Terminal),
        (Command::Key(..), 0 | 1 | abi::ACCEPTED_WITH_RELEASE) => Ok(Reply::Key {
            accepted: status != 0,
            request_release: status == abi::ACCEPTED_WITH_RELEASE,
        }),
        (Command::Select(..), 0 | 1) => Ok(Reply::Flag(status == 1)),
        (Command::Close(_), 1) => Ok(Reply::Flag(true)),
        _ => Err(Error::Terminal),
    }
}

pub fn run(argv: &[&str], engine: &Companion) -> Result<(), String> {
    let args =
        match Args::try_parse_from(std::iter::once("ime_winelib").chain(argv.iter().copied())) {
            Ok(args) => args,
            Err(e) if e.use_stderr() => return Err(e.to_string()),
            Err(e) => {
                print!("{e}");
                return Ok(());
            }
        };

    let (queue, jobs) = Queue::new();
    let (ready, signal_ready) = oneshot::channel();
    let (done, drained) = oneshot::channel();
    let endpoints = args.bind.clone();
    let reactor = thread::Builder::new()
        .name("ime-rpc".into())
        .spawn(move || crate::reactor::run(endpoints, queue, ready, drained))
        .map_err(|e| e.to_string())?;
    let Ok(bind) = signal_ready.blocking_recv() else {
        return reactor.join().map_err(|_| "RPC startup panicked")?;
    };
    if let Err(e) = args
        .ime_heap
        .prepare(|cutoff| unsafe { engine.api.ime_prepare_heap_v1(cutoff) })
        .and_then(|()| args.start(engine))
    {
        drop(bind);
        let _ = reactor.join();
        return Err(e);
    }
    engine.report_heap("started");
    // If TERM arrived during startup the reactor already dropped its sender;
    // drive then sees a disconnected FIFO and proceeds directly to STOP.
    let _ = bind.send(());
    let result = queue::drive(jobs, |cmd, accept| execute(engine, cmd, accept));
    let _ = done.send(());
    let transport = reactor.join();
    // A terminal companion must never be reentered, even to stop it.
    result.map_err(|code| format!("companion dispatch terminated: {code:?}"))?;
    engine.report_heap("drained");
    engine.stop()?;
    transport.map_err(|_| "RPC reactor panicked".to_string())?
}
