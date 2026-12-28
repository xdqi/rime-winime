//! Native Linux listeners. Each accepted stream is a direct HTTP/2 connection.
use futures_util::{stream, StreamExt};
use socket2::{Domain, SockAddr, Socket, Type};
use std::{
    fmt,
    future::Future,
    io::{self, Read},
    net::{Shutdown, SocketAddr},
    pin::Pin,
    str::FromStr,
    sync::Arc,
    task::{ready, Context, Poll},
};
use tokio::{
    io::{unix::AsyncFd, AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{self, Duration, Instant, Sleep},
};
use tonic::transport::server::{Connected, TcpIncoming};

const VSOCK_LIMIT: usize = 32;
const IDLE: Duration = Duration::from_secs(30 * 60);
const STALL: Duration = Duration::from_secs(30);

// Bound the lifetime of an idle VSOCK connection, not of an IME session.
// Reverse traffic must not keep a blocked response alive indefinitely.
pub(super) struct Deadlines {
    idle: Pin<Box<Sleep>>,
    write: Option<Pin<Box<Sleep>>>,
    half_closed: bool,
}

impl Deadlines {
    fn new() -> Self {
        Self {
            idle: Box::pin(time::sleep(IDLE)),
            write: None,
            half_closed: false,
        }
    }

    fn progress(&mut self) {
        let timeout = if self.half_closed { STALL } else { IDLE };
        self.idle.as_mut().reset(Instant::now() + timeout);
    }

    fn half_close(&mut self) {
        if !self.half_closed {
            self.half_closed = true;
            self.progress();
        }
    }

    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if self.idle.as_mut().poll(cx).is_ready()
            || self
                .write
                .as_mut()
                .is_some_and(|s| s.as_mut().poll(cx).is_ready())
        {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endpoint {
    Tcp(SocketAddr),
    Vsock { cid: u32, port: u32 },
}

impl FromStr for Endpoint {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let Some(addr) = value.strip_prefix("vsock:") else {
            return value
                .parse()
                .map(Self::Tcp)
                .map_err(|_| "expected IP:PORT or vsock:[CID]:PORT");
        };
        let (cid, port) = addr.split_once(':').ok_or("expected vsock:[CID]:PORT")?;
        let cid = match cid {
            "" => libc::VMADDR_CID_ANY,
            "1" => libc::VMADDR_CID_LOCAL,
            _ => return Err("use vsock::PORT for CID ANY or vsock:1:PORT for local only"),
        };
        let port = port
            .parse::<u32>()
            .ok()
            .filter(|n| *n != 0 && *n != libc::VMADDR_PORT_ANY)
            .ok_or("invalid VSOCK port")?;
        Ok(Self::Vsock { cid, port })
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(addr) => addr.fmt(f),
            Self::Vsock {
                cid: libc::VMADDR_CID_ANY,
                port,
            } => write!(f, "vsock::{port}"),
            Self::Vsock { cid, port } => write!(f, "vsock:{cid}:{port}"),
        }
    }
}

type Incoming = stream::SelectAll<stream::BoxStream<'static, io::Result<Connection>>>;

pub(super) async fn bind(endpoints: Vec<Endpoint>) -> Result<Incoming, String> {
    let mut incoming = Incoming::new();
    let mut bound = Vec::new();
    let slots = Arc::new(Semaphore::new(VSOCK_LIMIT));
    for endpoint in endpoints {
        let error = |e| format!("cannot bind {endpoint}: {e}");
        match endpoint {
            Endpoint::Tcp(addr) => {
                let socket = TcpListener::bind(addr).await.map_err(error)?;
                bound.push(Endpoint::Tcp(socket.local_addr().map_err(error)?));
                let listener =
                    TcpIncoming::from_listener(socket, true, None).map_err(|e| e.to_string())?;
                incoming.push(listener.map(|item| item.map(Connection::Tcp)).boxed());
            }
            Endpoint::Vsock { cid, port } => {
                let listener = vsock_listener(cid, port).map_err(error)?;
                let slots = slots.clone();
                incoming.push(
                    stream::unfold((listener, slots), |(listener, slots)| async move {
                        let stream = accept_vsock(&listener, &slots).await;
                        Some((stream, (listener, slots)))
                    })
                    .boxed(),
                );
                bound.push(endpoint);
            }
        }
    }
    // No listener is polled or announced until every requested bind succeeds.
    for endpoint in bound {
        eprintln!(
            "Winelib RPC pid={} listening on {endpoint}",
            std::process::id()
        );
    }
    Ok(incoming)
}

fn vsock_listener(cid: u32, port: u32) -> io::Result<AsyncFd<Socket>> {
    let socket = Socket::new(Domain::VSOCK, Type::STREAM, None)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SockAddr::vsock(cid, port))?;
    socket.listen(VSOCK_LIMIT as i32)?;
    AsyncFd::new(socket)
}

async fn accept_vsock(
    listener: &AsyncFd<Socket>,
    slots: &Arc<Semaphore>,
) -> io::Result<Connection> {
    loop {
        let accepted = listener
            .async_io(tokio::io::Interest::READABLE, |s| {
                s.accept4(libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC)
            })
            .await;
        let (socket, _) = match accepted {
            // Local buffer pressure is transient. Back off this stream only;
            // TCP and already accepted HTTP/2 connections can still progress.
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOBUFS | libc::ENOMEM)) => {
                time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            result => result?,
        };
        if let Ok(permit) = slots.clone().try_acquire_owned() {
            return Ok(Connection::Vsock {
                socket: AsyncFd::new(socket)?,
                _permit: permit,
                deadlines: Deadlines::new(),
            });
        }
        // Don't retain excess clients or monopolize the reactor on a full listener.
        drop(socket);
        tokio::task::yield_now().await;
    }
}

pub(super) enum Connection {
    Tcp(TcpStream),
    Vsock {
        socket: AsyncFd<Socket>,
        _permit: OwnedSemaphorePermit,
        deadlines: Deadlines,
    },
}

impl Connected for Connection {
    type ConnectInfo = ();
    fn connect_info(&self) {}
}

impl AsyncRead for Connection {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_read(cx, buf),
            Self::Vsock {
                socket, deadlines, ..
            } => loop {
                if buf.remaining() == 0 {
                    return Poll::Ready(Ok(()));
                }
                deadlines.check(cx)?;
                let mut guard = ready!(socket.poll_read_ready(cx))?;
                if let Ok(result) = guard.try_io(|s| s.get_ref().read(buf.initialize_unfilled())) {
                    match result {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Ok(0) => deadlines.half_close(),
                        Ok(n) => {
                            deadlines.progress();
                            buf.advance(n);
                        }
                        Err(e) => return Poll::Ready(Err(e)),
                    }
                    return Poll::Ready(Ok(()));
                }
            },
        }
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_write(cx, buf),
            Self::Vsock {
                socket, deadlines, ..
            } => loop {
                if buf.is_empty() {
                    return Poll::Ready(Ok(0));
                }
                deadlines.check(cx)?;
                let mut guard = match socket.poll_write_ready(cx) {
                    Poll::Pending => {
                        deadlines
                            .write
                            .get_or_insert_with(|| Box::pin(time::sleep(STALL)));
                        deadlines.check(cx)?;
                        return Poll::Pending;
                    }
                    Poll::Ready(result) => result?,
                };
                if let Ok(result) =
                    guard.try_io(|s| s.get_ref().send_with_flags(buf, libc::MSG_NOSIGNAL))
                {
                    match result {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Ok(0) => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                        Ok(n) => {
                            deadlines.write = None;
                            deadlines.progress();
                            return Poll::Ready(Ok(n));
                        }
                        Err(e) => return Poll::Ready(Err(e)),
                    }
                }
            },
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_flush(cx),
            Self::Vsock { .. } => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_shutdown(cx),
            Self::Vsock {
                socket, deadlines, ..
            } => {
                socket.get_ref().shutdown(Shutdown::Write)?;
                deadlines.half_close();
                Poll::Ready(Ok(()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn parses_tcp_and_vsock_without_truncating_ports() {
        for text in [
            "127.0.0.1:50051",
            "[::1]:50056",
            "vsock::50056",
            "vsock:1:70000",
            "vsock::4294967294",
        ] {
            assert_eq!(text.parse::<Endpoint>().unwrap().to_string(), text);
        }
        for text in [
            "vsock:",
            "vsock::",
            "vsock::0",
            "vsock:1:-1",
            "vsock::4294967295",
            "vsock::4294967296",
            "vsock:2:50056",
            "vsock:1:1:2",
            "localhost:50051",
        ] {
            assert!(text.parse::<Endpoint>().is_err(), "{text}");
        }
    }

    // The same nonblocking fd adapter, independent of hypervisor support.
    fn pair() -> (Connection, Socket) {
        let (front, peer) = Socket::pair(Domain::UNIX, Type::STREAM, None).unwrap();
        front.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let slots = Arc::new(Semaphore::new(1));
        (
            Connection::Vsock {
                socket: AsyncFd::new(front).unwrap(),
                _permit: slots.try_acquire_owned().unwrap(),
                deadlines: Deadlines::new(),
            },
            peer,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn idle_timeout_does_not_require_an_ime() {
        let (mut stream, _peer) = pair();
        let start = Instant::now();
        assert_eq!(
            stream.read_u8().await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(start.elapsed(), IDLE);
    }

    #[tokio::test(start_paused = true)]
    async fn half_close_shortens_read_inactivity_limit() {
        let (mut stream, _peer) = pair();
        stream.shutdown().await.unwrap();
        let start = Instant::now();
        time::advance(Duration::from_secs(10)).await;
        // Repeated shutdown without any traffic must not extend the deadline.
        stream.shutdown().await.unwrap();
        assert_eq!(
            stream.read_u8().await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(start.elapsed(), STALL);
    }

    #[tokio::test(start_paused = true)]
    async fn blocked_response_expires_before_idle() {
        let (mut stream, _peer) = pair();
        // Fill the buffer before starting the clock. With paused Tokio time,
        // the first readiness event can arrive after a virtual clock jump.
        let Connection::Vsock { socket, .. } = &stream else {
            unreachable!()
        };
        loop {
            match socket.get_ref().send(&[1; 4096]) {
                Ok(n) => assert_ne!(n, 0),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("could not fill socket: {e}"),
            }
        }
        let start = Instant::now();
        assert_eq!(
            stream.write_u8(1).await.unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(start.elapsed(), STALL);
    }

    #[tokio::test]
    #[ignore = "requires kernel AF_VSOCK loopback; no external peers"]
    async fn kernel_loopback_preserves_reply_after_half_close() {
        let listener = vsock_listener(libc::VMADDR_CID_LOCAL, libc::VMADDR_PORT_ANY).unwrap();
        let addr = listener.get_ref().local_addr().unwrap();
        let slots = Arc::new(Semaphore::new(1));
        let client = tokio::task::spawn_blocking(move || {
            use std::io::Write;
            let mut peer = Socket::new(Domain::VSOCK, Type::STREAM, None).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            peer.connect(&addr).unwrap();
            peer.write_all(b"request").unwrap();
            peer.shutdown(Shutdown::Write).unwrap();
            let mut buf = Vec::new();
            peer.read_to_end(&mut buf).unwrap();
            assert!(buf == vec![42; 1024 * 1024 + 19]);
        });
        let mut conn = time::timeout(Duration::from_secs(5), accept_vsock(&listener, &slots))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(slots.available_permits(), 0);
        let mut request = Vec::new();
        conn.read_to_end(&mut request).await.unwrap();
        assert_eq!(request, b"request");
        conn.write_all(&vec![42; 1024 * 1024 + 19]).await.unwrap();
        conn.shutdown().await.unwrap();
        client.await.unwrap();
        drop(conn);
        assert_eq!(slots.available_permits(), 1);
    }

    #[tokio::test]
    async fn failed_second_bind_releases_the_first() {
        let held = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let a = held.local_addr().unwrap();
        drop(held);
        assert!(bind(vec![Endpoint::Tcp(a), Endpoint::Tcp(a)])
            .await
            .is_err());
        let _rebound = TcpListener::bind(a).await.unwrap();
    }
}
