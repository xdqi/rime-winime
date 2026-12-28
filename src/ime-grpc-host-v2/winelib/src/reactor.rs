//! Only the Linux pthread owns an async runtime and binds the socket.
use crate::proto::rime_service_v2::rime_service_server::RimeServiceServer;
use crate::{queue::Queue, service::Service};
use futures_util::StreamExt;
use std::{net::SocketAddr, time::Duration};
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::oneshot;

// Signal handling is ready before the owner enters native initialization.
// Only successful initialization authorizes the reactor to bind.
pub type Ready = oneshot::Sender<oneshot::Sender<()>>;

pub fn run(
    addr: SocketAddr,
    queue: Queue,
    ready: Ready,
    drained: oneshot::Receiver<()>,
) -> Result<(), String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(serve(addr, queue, ready, drained))
}

async fn serve(
    addr: SocketAddr,
    queue: Queue,
    ready: Ready,
    mut drained: oneshot::Receiver<()>,
) -> Result<(), String> {
    let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let (bind, initialized) = oneshot::channel();
    ready
        .send(bind)
        .map_err(|_| "owner stopped during startup")?;
    tokio::select! {
        biased;
        _ = term.recv() => return Ok(()),
        ok = initialized => if ok.is_err() { return Ok(()); },
    }
    let socket = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("cannot bind {addr}: {e}"))?;
    let local = socket.local_addr().map_err(|e| e.to_string())?;
    let listener = tonic::transport::server::TcpIncoming::from_listener(socket, true, None)
        .map_err(|e| e.to_string())?;
    eprintln!(
        "Winelib RPC pid={} listening on {local}",
        std::process::id()
    );
    let (stop, stopping) = oneshot::channel();
    let (fault, failed) = oneshot::channel();
    // tonic 0.12 keeps its incoming stream until the last HTTP/2 connection
    // exits. End the stream itself so the socket closes before native drain.
    // Surface fatal accept errors here: tonic can otherwise turn them into EOF.
    let incoming = futures_util::stream::unfold(
        (listener, stopping, fault),
        |(mut listener, mut stopping, fault)| async move {
            use std::io::ErrorKind::*;
            loop {
                let item = tokio::select! {
                    biased;
                    _ = &mut stopping => return None,
                    item = listener.next() => item,
                };
                match item {
                    Some(Err(e))
                        if matches!(
                            e.kind(),
                            ConnectionAborted
                                | ConnectionReset
                                | BrokenPipe
                                | Interrupted
                                | WouldBlock
                        ) =>
                    {
                        continue
                    }
                    Some(Err(e)) => {
                        let _ = fault.send(e);
                        return None;
                    }
                    other => return other.map(|io| (io, (listener, stopping, fault))),
                }
            }
        },
    );
    let server = tonic::transport::Server::builder()
        .add_service(RimeServiceServer::new(Service(queue.clone())))
        .serve_with_incoming_shutdown(incoming, std::future::pending());
    tokio::pin!(server);
    let mut failure = None;
    let wait_for_owner = tokio::select! {
        result = &mut server => return Err(format!("RPC listener stopped unexpectedly: {result:?}")),
        error = failed => { failure = Some(format!("RPC accept failed: {error:?}")); true },
        _ = term.recv() => true,
        _ = &mut drained => false,
    };
    queue.close();
    let _ = stop.send(());
    if wait_for_owner {
        // Keep polling tonic while the owner finishes its FIFO. No time limit
        // on native work; the timeout below applies only to transport cleanup.
        tokio::select! {
            result = &mut server => {
                result.map_err(|e| e.to_string())?;
                return failure.map_or(Ok(()), Err);
            },
            _ = drained => (),
        }
    }
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .map_err(|_| "gRPC shutdown timed out after native drain".to_string())?
        .map_err(|e| e.to_string())?;
    failure.map_or(Ok(()), Err)
}
