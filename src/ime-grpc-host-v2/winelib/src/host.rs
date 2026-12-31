//! Linux transport and session ownership are separate from Wine calls.
use crate::launcher::{Args, Backend};
use crate::{
    engine::{BackendOps, Config, Engine},
    queue::{self, Queue},
};
use std::thread;
use tokio::sync::oneshot;

fn config<B: BackendOps>(args: &Args) -> Result<Config, String> {
    match args.ime_type {
        Backend::Imm if args.tsf_wine_compat => Err("--tsf-wine-compat requires TSF".into()),
        Backend::Imm => {
            if !crate::registry_core::is_absolute_windows_path(&args.ime_path) {
                return Err("expected a trusted absolute Windows path".to_owned());
            }
            Ok(Config::Imm {
                path: args.ime_path.clone(),
                show_window: args.show_window,
            })
        }
        Backend::Tsf => {
            let resolved = B::resolve_tip(
                args.tip_clsid.as_deref(),
                args.tip_name.as_deref(),
                args.tip_dll.as_deref(),
            )?;
            Ok(Config::Tsf {
                clsid: resolved.clsid,
                ui_less: args.tsf_ui_less,
                wine_compat: args.tsf_wine_compat,
                show_window: args.show_window,
                dll: resolved.dll,
            })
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

/// Run the host on the Wine startup thread with already-parsed arguments.
pub(crate) fn run<B: BackendOps>(args: Args) -> Result<(), String> {
    init_logging();
    let config = config::<B>(&args)?;
    match &config {
        Config::Imm { path, show_window } => {
            tracing::info!(backend = "imm", ime_path = %path, show_window, "starting IME host");
        }
        Config::Tsf {
            clsid,
            ui_less,
            wine_compat,
            show_window,
            dll,
        } => {
            tracing::info!(
                backend = "tsf",
                tip_clsid = %crate::registry_core::format_guid(*clsid),
                tip_dll = dll.as_deref().unwrap_or("<com>"),
                ui_less,
                wine_compat,
                show_window,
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
    let mut engine = match Engine::<B>::start(config) {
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
