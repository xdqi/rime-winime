#[cfg(not(target_os = "linux"))]
compile_error!("ime-vsock-proxy requires Linux AF_VSOCK");

mod listener;
mod relay;

use socket2::Socket;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const BACKEND_PORT: u16 = 50056;
const MAX_CONNECTIONS: usize = 32;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

fn connect_backend(port: u16) -> io::Result<TcpStream> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)?;
    // Never let Nagle hold small HTTP/2 writes while waiting for a delayed ACK.
    stream.set_nodelay(true)?;
    Ok(stream)
}

fn forward(client: Socket, port: u16) -> io::Result<()> {
    // Never reconnect within a stream: even a partial request may have taken effect.
    let backend = connect_backend(port)?;
    relay::run(&client, &backend.into(), IDLE_TIMEOUT, STALL_TIMEOUT)
}

#[derive(Default)]
struct Workers(Vec<JoinHandle<()>>);

impl Workers {
    fn start(&mut self, client: Socket, port: u16) -> io::Result<()> {
        self.0.retain(|worker| !worker.is_finished());
        if self.0.len() >= MAX_CONNECTIONS {
            // Drop excess clients rather than queuing their keystrokes in userspace.
            return Ok(());
        }
        let worker = thread::Builder::new().spawn(move || {
            if let Err(err) = forward(client, port) {
                eprintln!("connection closed: {err}");
            }
        })?;
        self.0.push(worker);
        Ok(())
    }
}

fn main() -> io::Result<()> {
    let Some(listener) = listener::open()? else {
        return Ok(());
    };
    let mut workers = Workers::default();
    loop {
        match listener.accept() {
            Ok((client, _)) => {
                if let Err(err) = workers.start(client, BACKEND_PORT) {
                    eprintln!("cannot start worker: {err}");
                    thread::sleep(Duration::from_millis(100));
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::Interrupted | ErrorKind::ConnectionAborted
                ) =>
            {
                continue
            }
            Err(err)
                if matches!(
                    err.raw_os_error(),
                    Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS | libc::ENOMEM)
                ) =>
            {
                eprintln!("accept temporarily unavailable: {err}");
                thread::sleep(Duration::from_secs(1));
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests;
