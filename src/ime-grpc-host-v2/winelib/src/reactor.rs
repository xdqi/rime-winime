//! Only the Linux pthread owns an async runtime and binds the socket.
use crate::proto::rime_service_v2::rime_service_server::RimeServiceServer;
use crate::transport::Connection;
#[cfg(not(test))]
use crate::transport::{self, Endpoint};
use crate::{queue::Queue, service::Service};
use futures_util::{Stream, StreamExt};
use http_body_util::{BodyExt, BodyStream, StreamBody};
use std::{
    convert::Infallible,
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, Mutex, OnceLock},
    task::{ready, Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
#[cfg(not(test))]
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::{oneshot, watch};
use tonic::body::BoxBody;
use tonic::codegen::{http, BoxFuture, Bytes, Service as HttpService};
use tonic::server::NamedService;
use tonic::transport::server::Connected;

// tonic 0.12 waits for every HTTP/2 connection to close. h2's graceful
// GOAWAY requires a PING ACK that an idle gRPC++ peer may never service.
// Count local work instead: a receiver per RPC through its response body,
// and one per connection until h2 flushes its queued headers/data/trailers.
#[derive(Clone)]
struct Rpc(RimeServiceServer<Service>);

impl NamedService for Rpc {
    const NAME: &'static str = RimeServiceServer::<Service>::NAME;
}

impl HttpService<http::Request<BoxBody>> for Rpc {
    type Response = http::Response<BoxBody>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        HttpService::<http::Request<BoxBody>>::poll_ready(&mut self.0, cx)
    }

    fn call(&mut self, request: http::Request<BoxBody>) -> Self::Future {
        let writes = request
            .extensions()
            .get::<Writes>()
            .expect("missing socket state")
            .clone();
        // tonic unary methods consume the body and trailers before dispatch.
        // Headers alone (or a partial upload) must not hold shutdown open.
        let active = Arc::new(OnceLock::new());
        let request = request.map(|body| {
            let mut body = BodyStream::new(body);
            let active = active.clone();
            let drain = writes.drain.clone();
            StreamBody::new(futures_util::stream::poll_fn(move |cx| {
                let item = ready!(body.poll_next_unpin(cx));
                if item.is_none() || matches!(&item, Some(Ok(frame)) if frame.is_trailers()) {
                    active.get_or_init(|| drain.subscribe());
                }
                Poll::Ready(item)
            }))
        });
        let reply = self.0.call(request);
        Box::pin(async move {
            let response = reply.await?;
            // The service future finishes before h2 polls the body. Retain its
            // guard across flow-control waits; even an empty error response
            // still has headers to flush.
            let pending = active.get_or_init(|| writes.drain.subscribe()).clone();
            writes.queued(&pending);
            Ok(response.map(|body| {
                tonic::body::boxed(body.map_frame(move |frame| {
                    writes.queued(&pending);
                    frame.map_data(|data| {
                        Bytes::from_owner(PendingData {
                            data,
                            _pending: pending.clone(),
                        })
                    })
                }))
            }))
        })
    }
}

// h2 can retain DATA after polling the last body frame: a peer can shrink
// the stream window while a different stream is blocking the same socket.
// Keep each payload counted even across flushes of unrelated streams.
struct PendingData {
    data: Bytes,
    _pending: watch::Receiver<()>,
}

impl AsRef<[u8]> for PendingData {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

#[derive(Clone)]
struct Writes {
    drain: watch::Sender<()>,
    pending: Arc<Mutex<Option<watch::Receiver<()>>>>,
}

impl Writes {
    fn queued(&self, pending: &watch::Receiver<()>) {
        self.pending
            .lock()
            .unwrap()
            .get_or_insert_with(|| pending.clone());
    }
}

struct Socket(Connection, Writes);

impl Connected for Socket {
    type ConnectInfo = Writes;

    fn connect_info(&self) -> Writes {
        self.1.clone()
    }
}

impl AsyncRead for Socket {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Socket {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        // h2 can flush several batches in a single poll, then block on the next.
        let result = Pin::new(&mut self.0).poll_write(cx, buf);
        if result.is_pending() {
            self.1.queued(&self.1.drain.subscribe());
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let result = Pin::new(&mut self.0).poll_flush(cx);
        if result.is_ready() {
            self.1.pending.lock().unwrap().take();
        }
        result
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

// Signal handling is ready before the owner enters native initialization.
// Only successful initialization authorizes the reactor to bind.
#[cfg(not(test))]
pub type Ready = oneshot::Sender<oneshot::Sender<()>>;

#[cfg(not(test))]
pub fn run(
    endpoints: Vec<Endpoint>,
    queue: Queue,
    ready: Ready,
    drained: oneshot::Receiver<()>,
) -> Result<(), String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(serve(endpoints, queue, ready, drained))
}

#[cfg(not(test))]
async fn serve(
    endpoints: Vec<Endpoint>,
    queue: Queue,
    ready: Ready,
    drained: oneshot::Receiver<()>,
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
    let listener = transport::bind(endpoints).await?;
    listen(listener, queue, term.recv(), drained).await
}

async fn listen(
    listener: impl Stream<Item = io::Result<Connection>> + Unpin,
    queue: Queue,
    terminate: impl Future,
    mut drained: oneshot::Receiver<()>,
) -> Result<(), String> {
    let (stop, stopping) = oneshot::channel();
    let (fault, failed) = oneshot::channel();
    // End the incoming stream itself so the listener closes before native drain.
    // Keep fatal accept errors separate: tonic can otherwise turn them into EOF.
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
                let error = match item {
                    Some(Ok(io)) => return Some((io, (listener, stopping, fault))),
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
                    Some(Err(e)) => format!("RPC accept failed: {e}"),
                    None => "RPC listener stopped unexpectedly".into(),
                };
                let _ = fault.send(error);
                // Do not let tonic complete before the reactor sees the failure.
                let _ = stopping.await;
                return None;
            }
        },
    );
    let (drain, _) = watch::channel(());
    let incoming = incoming.map(|io| {
        Ok::<_, io::Error>(Socket(
            io,
            Writes {
                drain: drain.clone(),
                pending: Default::default(),
            },
        ))
    });
    let server = tonic::transport::Server::builder()
        .add_service(Rpc(RimeServiceServer::new(Service::new(queue.clone()))))
        .serve_with_incoming_shutdown(incoming, std::future::pending());
    tokio::pin!(server);
    let mut failure = None;
    let wait_for_owner = tokio::select! {
        biased;
        error = failed => {
            failure = Some(error.unwrap_or_else(|_| "RPC listener stopped unexpectedly".into()));
            true
        },
        _ = terminate => true,
        _ = &mut drained => false,
        result = &mut server => return Err(format!("RPC listener stopped unexpectedly: {result:?}")),
    };
    queue.close();
    let _ = stop.send(());
    if wait_for_owner {
        // No native execution deadline. Poll tonic to deliver earlier replies
        // (including Open receipts) and to release the listeners immediately.
        tokio::select! {
            result = &mut server => {
                result.map_err(|e| e.to_string())?;
                return failure.map_or(Ok(()), Err);
            },
            _ = drained => (),
        }
    }
    // Poll tonic first to close the incoming stream and surface transport
    // errors. Once local work is flushed, the reactor runtime can drop any
    // remaining idle sockets without waiting for peer traffic.
    tokio::select! {
        biased;
        result = &mut server => result.map_err(|e| e.to_string())?,
        result = tokio::time::timeout(Duration::from_secs(2), drain.closed()) => {
            result.map_err(|_| "gRPC shutdown timed out after native drain".to_string())?;
        },
    }
    failure.map_or(Ok(()), Err)
}

#[cfg(test)]
#[path = "reactor/tests.rs"]
mod tests;
