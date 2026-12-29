//! Wine entry-thread startup, synchronous dispatch and final teardown.
use crate::loader::Companion;
use crate::queue::{self, Command, Outcome, Queue, Reply};
use crate::receive::{self, Receiver};
use crate::transport::Endpoint;
use clap::{Parser, ValueEnum};
use ime_companion_abi as abi;
use std::{ptr, thread};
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
    // All text is borrowed from self until ime_start_v1 has copied it.
    fn start(&self, engine: &Companion) -> Result<(), String> {
        let text = |s: &Option<String>| s.as_deref().map(abi::Text::borrowed).unwrap_or_default();
        let mut options = abi::Options::default();
        match self.ime_type {
            Backend::Imm => {
                options.backend = abi::IMM;
                options.ime_path = abi::Text::borrowed(&self.ime_path);
            }
            Backend::Tsf => {
                options.backend = abi::TSF;
                options.tip_clsid = text(&self.tip_clsid);
                options.tip_name = text(&self.tip_name);
                options.tip_dll = text(&self.tip_dll);
                if self.tsf_ui_less {
                    options.flags |= abi::UI_LESS;
                }
                if self.tsf_wine_compat {
                    options.flags |= abi::WINE_COMPAT;
                }
            }
        }
        if self.show_window {
            options.flags |= abi::VISIBLE;
        }
        match unsafe { engine.start(&options) } {
            1 => Ok(()),
            status => Err(format!("companion startup failed: {status}")),
        }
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
            let mut slot = Receiver {
                op,
                accept,
                value: None,
            };
            let result = unsafe {
                engine.read(
                    op,
                    id as u64,
                    receive::observe,
                    ptr::from_mut(&mut slot).cast(),
                )
            };
            if result == 1 {
                return slot.value.map(Reply::Snapshot).ok_or(abi::TERMINAL);
            }
            result
        }
    };
    match (command, status) {
        (_, n) if n < 0 => Err(i32::try_from(n).unwrap_or(abi::TERMINAL)),
        (Command::Open, n) if n > 0 => usize::try_from(n)
            .map(Reply::Opened)
            .map_err(|_| abi::TERMINAL),
        (Command::Key(..), 0 | 1 | abi::ACCEPTED_WITH_RELEASE) => Ok(Reply::Key {
            accepted: status != 0,
            request_release: status == abi::ACCEPTED_WITH_RELEASE,
        }),
        (Command::Select(..), 0 | 1) => Ok(Reply::Flag(status == 1)),
        (Command::Close(_), 1) => Ok(Reply::Flag(true)),
        _ => Err(abi::TERMINAL),
    }
}

fn stop(engine: &Companion) -> Result<(), String> {
    match engine.scalar(abi::STOP, 0, 0, 0) {
        1 => Ok(()),
        status => Err(format!("companion stop failed: {status}")),
    }
}

pub fn run(argv: &[&str]) -> Result<(), String> {
    let args =
        match Args::try_parse_from(std::iter::once("ime_winelib").chain(argv.iter().copied())) {
            Ok(args) => args,
            Err(e) if e.use_stderr() => return Err(e.to_string()),
            Err(e) => {
                print!("{e}");
                return Ok(());
            }
        };
    let engine = unsafe { Companion::load(&args.serve)? };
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
        .prepare(engine.prepare_heap)
        .and_then(|()| args.start(&engine))
    {
        drop(bind);
        let _ = reactor.join();
        return Err(e);
    }
    // If TERM arrived during startup the reactor already dropped its sender;
    // drive then sees a disconnected FIFO and proceeds directly to STOP.
    let _ = bind.send(());
    let result = queue::drive(jobs, |cmd, accept| execute(&engine, cmd, accept));
    let _ = done.send(());
    let transport = reactor.join();
    // A terminal companion must never be reentered, even to stop it.
    result.map_err(|code| format!("companion dispatch terminated: {code}"))?;
    if let Some(stats) = engine.heap_stats {
        let counters = unsafe { stats() };
        if counters != 0 {
            eprintln!(
                "ime-heap: routed={} allocation-fallbacks={}",
                counters >> 32,
                counters as u32
            );
        }
    }
    stop(&engine)?;
    transport.map_err(|_| "RPC reactor panicked".to_string())?
}
