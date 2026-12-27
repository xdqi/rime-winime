use super::*;
use socket2::{Domain, Type};
use std::io::{Read, Write};
use std::net::Shutdown;
use std::time::Instant;

const TIMEOUT: Duration = Duration::from_secs(5);

fn bounded(socket: &Socket) {
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    socket.set_write_timeout(Some(TIMEOUT)).unwrap();
}

// Use an AF_UNIX socket pair only in place of the accepted VSOCK stream.
fn pair() -> (Socket, Socket) {
    let (a, b) = Socket::pair(Domain::UNIX, Type::STREAM, None).unwrap();
    bounded(&a);
    bounded(&b);
    (a, b)
}

// Keep the ephemeral port reserved even when testing a refused connection.
fn backend_socket() -> (Socket, u16) {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
    socket
        .bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())
        .unwrap();
    bounded(&socket);
    let port = socket.local_addr().unwrap().as_socket().unwrap().port();
    (socket, port)
}

fn start(listener: &Socket, port: u16) -> (Socket, Socket, JoinHandle<io::Result<()>>) {
    let (client, front) = pair();
    // Force partial sends from the proxy for large replies.
    front.set_send_buffer_size(4096).unwrap();
    let worker = thread::spawn(move || forward(front, port));
    let server = listener.accept().unwrap().0;
    bounded(&server);
    (client, server, worker)
}

fn finish(mut socket: &Socket, data: &[u8]) {
    socket.write_all(data).unwrap();
    socket.shutdown(Shutdown::Write).unwrap();
}

fn receive(mut socket: &Socket) -> Vec<u8> {
    let mut data = Vec::new();
    socket.read_to_end(&mut data).unwrap();
    data
}

#[test]
fn backend_is_loopback_with_nodelay() {
    let (listener, port) = backend_socket();
    listener.listen(1).unwrap();
    let stream = connect_backend(port).unwrap();
    assert!(stream.nodelay().unwrap());
    assert_eq!(
        stream.peer_addr().unwrap(),
        SocketAddr::from((Ipv4Addr::LOCALHOST, port))
    );
}

#[test]
fn streams_before_eof_and_preserves_backend_half_close() {
    let (listener, port) = backend_socket();
    listener.listen(1).unwrap();
    let (mut client, mut server, worker) = start(&listener, port);
    let preface = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
    client.write_all(preface).unwrap();
    let mut buf = [0; 24];
    server.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, preface);
    finish(&server, b"\0\xff\x80");
    assert_eq!(receive(&client), b"\0\xff\x80");
    finish(&client, b"still writable");
    assert_eq!(receive(&server), b"still writable");
    worker.join().unwrap().unwrap();
}

#[test]
fn backend_recovery_requires_a_new_client_and_never_replays() {
    let (listener, port) = backend_socket();
    let (mut lost, front) = pair();
    lost.write_all(b"old request").unwrap();
    assert_eq!(
        forward(front, port).unwrap_err().kind(),
        ErrorKind::ConnectionRefused
    );
    drop(lost);

    listener.listen(1).unwrap();
    let (client, server, worker) = start(&listener, port);
    finish(&client, b"new request");
    assert_eq!(receive(&server), b"new request");
    finish(&server, b"reply after client EOF");
    assert_eq!(receive(&client), b"reply after client EOF");
    worker.join().unwrap().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn simultaneous_large_transfers_survive_backpressure() {
    let (listener, port) = backend_socket();
    listener.listen(1).unwrap();
    let (client, server, worker) = start(&listener, port);
    let request: Vec<u8> = (0..4 * 1024 * 1024 + 113)
        .map(|i| (i % 251) as u8)
        .collect();
    let reply: Vec<u8> = (0..4 * 1024 * 1024 + 997)
        .map(|i| (255 - i % 239) as u8)
        .collect();
    thread::scope(|scope| {
        scope.spawn(|| finish(&client, &request));
        scope.spawn(|| finish(&server, &reply));
        let incoming = scope.spawn(|| receive(&client));
        assert!(receive(&server) == request);
        assert!(incoming.join().unwrap() == reply);
    });
    worker.join().unwrap().unwrap();
}

#[test]
fn concurrent_clients_are_isolated_and_capacity_is_reused() {
    let (listener, port) = backend_socket();
    listener.listen(2).unwrap();
    let mut workers = Workers::default();
    let mut sessions = Vec::new();
    for id in 0..MAX_CONNECTIONS as u8 {
        let (mut client, front) = pair();
        workers.start(front, port).unwrap();
        let server = listener.accept().unwrap().0;
        bounded(&server);
        client.write_all(&[id]).unwrap();
        sessions.push((client, server));
    }
    let (rejected, front) = pair();
    workers.start(front, port).unwrap();
    assert!(receive(&rejected).is_empty());
    for (id, (client, server)) in sessions.into_iter().enumerate().rev() {
        finish(&client, &[]);
        assert_eq!(receive(&server), [id as u8]);
        finish(&server, &[!id as u8]);
        assert_eq!(receive(&client), [!id as u8]);
    }
    let deadline = Instant::now() + TIMEOUT;
    while workers.0.iter().any(|worker| !worker.is_finished()) {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    let (client, front) = pair();
    workers.start(front, port).unwrap();
    assert_eq!(workers.0.len(), 1);
    let server = listener.accept().unwrap().0;
    finish(&server, b"available again");
    assert_eq!(receive(&client), b"available again");
    finish(&client, &[]);
    workers.0.pop().unwrap().join().unwrap();
}

#[test]
fn idle_pair_times_out() {
    let (_client, a) = pair();
    let (b, _server) = pair();
    let idle = Duration::from_millis(40);
    let now = Instant::now();
    let err = relay::run(&a, &b, idle, TIMEOUT).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::TimedOut);
    assert!(now.elapsed() >= idle);
}

#[test]
fn stalled_write_allows_reverse_traffic_but_expires_before_idle() {
    let (mut client, a) = pair();
    let (b, mut server) = pair();
    b.set_send_buffer_size(4096).unwrap();
    client.write_all(&[1; 64 * 1024]).unwrap();
    server.write_all(b"ok").unwrap();
    let now = Instant::now();
    let err = relay::run(&a, &b, TIMEOUT, Duration::from_millis(80)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::TimedOut);
    assert!(now.elapsed() < TIMEOUT);
    let mut reply = [0; 2];
    client.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"ok");
}
