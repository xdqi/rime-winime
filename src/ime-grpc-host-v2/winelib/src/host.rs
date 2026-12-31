//! Linux transport and session ownership are separate from Wine calls.
use crate::transport::Endpoint;
use crate::{
    engine::{Config, Engine},
    queue::{self, Queue},
};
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
    /// Enable the native x64 Wine factories for WeType or Google Japanese Input.
    #[arg(long, env = "GRPC_TSF_WINE_COMPAT")]
    tsf_wine_compat: bool,
    #[arg(long, env = "GRPC_SHOW_WINDOW")]
    show_window: bool,
}

impl Args {
    fn config(&self) -> Result<Config, String> {
        if self.show_window || self.tip_name.is_some() {
            return Err("direct host requires explicit paths or a registered CLSID; visible UI and name lookup are not enabled".into());
        }
        let absolute = |s: &str| {
            if s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && s.as_bytes().get(1..3) == Some(b":\\")
                && !s.contains('\0')
            {
                Ok(s.to_string())
            } else {
                Err("expected a trusted absolute Windows path".to_owned())
            }
        };
        match self.ime_type {
            Backend::Imm if self.tsf_wine_compat => Err("--tsf-wine-compat requires TSF".into()),
            Backend::Imm => Ok(Config::Imm(absolute(&self.ime_path)?)),
            Backend::Tsf => {
                let raw = self.tip_clsid.as_deref().ok_or("--tip-clsid is required")?;
                let clsid = uuid::Uuid::parse_str(raw)
                    .map_err(|_| "invalid TIP CLSID")?
                    .as_u128();
                if clsid == 0 {
                    return Err("empty TIP CLSID".into());
                }
                Ok(Config::Tsf {
                    clsid,
                    ui_less: self.tsf_ui_less,
                    wine_compat: self.tsf_wine_compat,
                    dll: self.tip_dll.as_deref().map(absolute).transpose()?,
                })
            }
        }
    }
}

fn init_logging() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("ime_winelib=info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}

pub fn run(argv: Vec<String>) -> Result<(), String> {
    let args = match Args::try_parse_from(argv) {
        Ok(args) => args,
        Err(e) if e.use_stderr() => return Err(e.to_string()),
        Err(e) => {
            print!("{e}");
            return Ok(());
        }
    };
    init_logging();
    let config = args.config()?;
    match &config {
        Config::Imm(path) => {
            tracing::info!(backend = "imm", ime_path = %path, "starting IME host");
        }
        Config::Tsf {
            clsid,
            ui_less,
            wine_compat,
            dll,
        } => {
            let clsid = uuid::Uuid::from_u128(*clsid)
                .braced()
                .to_string()
                .to_ascii_uppercase();
            tracing::info!(
                backend = "tsf",
                tip_clsid = %clsid,
                tip_dll = dll.as_deref().unwrap_or("<com>"),
                ui_less,
                wine_compat,
                "starting IME host"
            );
        }
    }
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
    let mut engine = match Engine::start(config) {
        Ok(engine) => engine,
        Err(e) => {
            drop(bind);
            let _ = reactor.join();
            return Err(e);
        }
    };
    let _ = bind.send(());
    let result = queue::drive(jobs, |cmd, _| engine.execute(cmd));
    let _ = done.send(());
    let transport = reactor.join();
    engine.stop()?;
    result.map_err(|e| format!("IME dispatch stopped: {e:?}"))?;
    transport.map_err(|_| "RPC reactor panicked".to_owned())?
}
