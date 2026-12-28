//! Real loopback HTTP/2, no Wine, process signals or fixed ports.
use super::*;
use crate::proto::rime_service_v2::{GetCommitRequest, GetCommitResponse, OpenSessionResponse};
use crate::queue::{self, Command, Reply};
use crate::receive::Owned;
use futures_util::stream;
use prost::Message;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

// A normal async client would acknowledge the shutdown PING for us. Use
// literal HPACK headers to drive unary calls without servicing that PING.
async fn headers(peer: &mut TcpStream, id: u8, method: &str) {
    let path = format!("/rime.service.v2.RimeService/{method}");
    assert!(path.len() < 127);
    let mut headers = vec![0x83, 0x86, 1, 1, b'a', 4, path.len() as u8];
    headers.extend(path.bytes());
    headers.extend([15, 16, 16]); // content-type
    headers.extend(b"application/grpc");
    let mut bytes = vec![0, 0, headers.len() as u8, 1, 4, 0, 0, 0, id];
    bytes.extend(headers);
    peer.write_all(&bytes).await.unwrap();
}

async fn request(peer: &mut TcpStream, id: u8, method: &str, body: &[u8]) {
    headers(peer, id, method).await;
    assert!(body.len() < 251);
    let mut bytes = Vec::new();
    // DATA with END_STREAM and a gRPC message.
    bytes.extend([0, 0, (5 + body.len()) as u8, 0, 1, 0, 0, 0, id, 0]);
    bytes.extend((body.len() as u32).to_be_bytes());
    bytes.extend(body);
    peer.write_all(&bytes).await.unwrap();
}

async fn frame(peer: &mut TcpStream, kind: u8) -> (u8, Vec<u8>) {
    loop {
        let mut header = [0; 9];
        peer.read_exact(&mut header).await.unwrap();
        let len = u32::from_be_bytes([0, header[0], header[1], header[2]]);
        let mut data = vec![0; len as usize];
        peer.read_exact(&mut data).await.unwrap();
        if header[3] == kind {
            return (header[4], data);
        }
    }
}

async fn response<M: Message + Default>(peer: &mut TcpStream) -> M {
    let mut bytes = Vec::new();
    while bytes.len() < 5
        || bytes.len() < 5 + u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize
    {
        bytes.extend(frame(peer, 0).await.1);
    }
    assert_eq!(frame(peer, 1).await.0 & 1, 1, "missing final trailers");
    M::decode(&bytes[5..]).unwrap()
}

// HTTP/2 SETTINGS_INITIAL_WINDOW_SIZE and WINDOW_UPDATE (+2 MiB).
async fn stream_windows(peer: &mut TcpStream, size: u32) {
    let mut bytes = vec![0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4];
    bytes.extend(size.to_be_bytes());
    peer.write_all(&bytes).await.unwrap();
}

async fn grant(peer: &mut TcpStream, id: u8) {
    peer.write_all(&[0, 0, 4, 8, 0, 0, 0, 0, id, 0, 32, 0, 0])
        .await
        .unwrap();
}

enum Case {
    Idle,
    Incomplete,
    Resume,
    Multiplex,
    Stall,
}

async fn exercise(case: Case) {
    const SIZE: usize = 1024 * 1024 + 19;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    socket2::SockRef::from(&listener)
        .set_send_buffer_size(8192)
        .unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let (queue, jobs) = Queue::new();
    let (term, stopping) = oneshot::channel();
    let (done, drained) = oneshot::channel();
    // Like production, drop the entire runtime on return. A detached h2 task
    // must not be able to finish the reply after a premature success.
    let server = tokio::task::spawn_blocking(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let listener = TcpListener::from_std(listener).unwrap();
                let incoming =
                    tonic::transport::server::TcpIncoming::from_listener(listener, true, None)
                        .unwrap()
                        .map(|item| item.map(Connection::Tcp));
                listen(incoming, queue, stopping, drained).await
            })
    });
    let (started, dispatched) = oneshot::channel();
    let (release, held) = oneshot::channel();
    let (second, queued) = oneshot::channel();
    let owner = std::thread::spawn(move || {
        let mut second = Some(second);
        let mut barrier = Some((started, held));
        queue::drive(jobs, |command, _| match command {
            Command::Open => Ok(Reply::Opened(7)),
            Command::Commit(7) if barrier.is_none() => {
                second.take().unwrap().send(()).unwrap();
                Ok(Reply::Snapshot(Owned::Commit(Some("y".repeat(128)))))
            }
            Command::Commit(7) => {
                let (started, held) = barrier.take().unwrap();
                started.send(()).unwrap();
                held.blocking_recv().unwrap();
                Ok(Reply::Snapshot(Owned::Commit(Some("x".repeat(SIZE)))))
            }
            _ => panic!("unexpected {command:?}"),
        })
        .unwrap();
        let _ = done.send(());
    });
    let mut peer = TcpStream::connect(addr).await.unwrap();
    peer.set_nodelay(true).unwrap();
    peer.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0")
        .await
        .unwrap();
    let open_id = if matches!(case, Case::Incomplete) {
        // A complete request on the next stream proves the headers were read.
        headers(&mut peer, 1, "GetCommit").await;
        3
    } else {
        1
    };
    request(&mut peer, open_id, "OpenSession", &[]).await;
    let OpenSessionResponse { session_id } = response(&mut peer).await;
    assert!(!session_id.is_empty());
    if matches!(case, Case::Idle | Case::Incomplete) {
        term.send(()).unwrap();
    } else if matches!(case, Case::Multiplex) {
        socket2::SockRef::from(&peer)
            .set_recv_buffer_size(32768)
            .unwrap();
        // Give both streams ample credit. Stop reading after A's headers so
        // the socket blocks, but B can still hand DATA and trailers to h2.
        stream_windows(&mut peer, 2 * 1024 * 1024).await;
        grant(&mut peer, 0).await;
        let req = GetCommitRequest { session_id }.encode_to_vec();
        request(&mut peer, 3, "GetCommit", &req).await;
        dispatched.await.unwrap();
        release.send(()).unwrap();
        frame(&mut peer, 1).await;
        let mut unread = vec![0; 48 * 1024];
        while peer.peek(&mut unread).await.unwrap() < unread.len() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        request(&mut peer, 5, "GetCommit", &req).await;
        queued.await.unwrap();
        // Allow B to queue its DATA before reducing both windows to zero.
        // Replenish only A (stream 3) and allow the socket to drain.
        tokio::time::sleep(Duration::from_millis(40)).await;
        stream_windows(&mut peer, 0).await;
        grant(&mut peer, 3).await;
        term.send(()).unwrap();
        let reply: GetCommitResponse = response(&mut peer).await;
        assert!(reply.has_commit && reply.commit_text == "x".repeat(SIZE));
        // A's flush must not complete B. Only reopen its window after A's EOS.
        grant(&mut peer, 5).await;
        let reply: GetCommitResponse = response(&mut peer).await;
        assert!(reply.has_commit && reply.commit_text == "y".repeat(128));
    } else {
        let req = GetCommitRequest { session_id };
        request(&mut peer, 3, "GetCommit", &req.encode_to_vec()).await;
        dispatched.await.unwrap();
        term.send(()).unwrap();
        frame(&mut peer, 7).await; // GOAWAY during the native call.
        assert!(TcpStream::connect(addr).await.is_err());
        release.send(()).unwrap();
        frame(&mut peer, 1).await; // Response headers; DATA exceeds both windows.
        if matches!(case, Case::Resume) {
            grant(&mut peer, 0).await;
            grant(&mut peer, 3).await;
            let reply: GetCommitResponse = response(&mut peer).await;
            assert!(reply.has_commit && reply.commit_text == "x".repeat(SIZE));
        }
    }
    let result = server.await.unwrap();
    if matches!(case, Case::Stall) {
        assert_eq!(
            result.unwrap_err(),
            "gRPC shutdown timed out after native drain"
        );
    } else {
        result.unwrap();
    }
    owner.join().unwrap();
}

#[tokio::test]
async fn idle_http2_peer_need_not_ack_shutdown_ping() {
    timeout(Duration::from_secs(1), exercise(Case::Idle))
        .await
        .unwrap();
}

#[tokio::test]
async fn headers_without_data_do_not_hold_shutdown() {
    timeout(Duration::from_secs(1), exercise(Case::Incomplete))
        .await
        .unwrap();
}

#[tokio::test]
async fn held_commit_flushes_large_reply_and_trailers_before_shutdown() {
    timeout(Duration::from_secs(2), exercise(Case::Resume))
        .await
        .unwrap();
}

#[tokio::test]
async fn flushing_one_stream_does_not_drop_another_streams_queued_data() {
    timeout(Duration::from_secs(3), exercise(Case::Multiplex))
        .await
        .unwrap();
}

#[tokio::test]
async fn blocked_response_still_fails_bounded_shutdown() {
    timeout(Duration::from_secs(4), exercise(Case::Stall))
        .await
        .unwrap();
}

#[tokio::test]
async fn fatal_accept_error_is_not_clean_eof() {
    let (queue, _jobs) = Queue::new();
    let (_done, drained) = oneshot::channel();
    let incoming = stream::iter([
        Err(io::ErrorKind::Interrupted.into()),
        Err(io::Error::other("test fault")),
    ]);
    let result = listen(incoming, queue, std::future::pending::<()>(), drained).await;
    assert_eq!(result.unwrap_err(), "RPC accept failed: test fault");
}
