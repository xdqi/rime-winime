use socket2::Socket;
use std::io::{self, ErrorKind, Read};
use std::net::Shutdown;
use std::ops::Range;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

// A direction either waits for input or drains a bounded chunk to its
// destination. Backpressure on one direction never blocks the other.
struct Direction<'a> {
    src: &'a Socket,
    dst: &'a Socket,
    bytes: [u8; 16 * 1024],
    pending: Range<usize>,
    stalled_since: Option<Instant>,
    eof: bool,
}

impl<'a> Direction<'a> {
    fn new(src: &'a Socket, dst: &'a Socket) -> Self {
        Self {
            src,
            dst,
            bytes: [0; 16 * 1024],
            pending: 0..0,
            stalled_since: None,
            eof: false,
        }
    }

    fn interest(&self) -> libc::pollfd {
        let (fd, events) = if self.eof {
            (-1, 0) // poll ignores negative descriptors, including on hangup.
        } else if self.pending.is_empty() {
            (self.src.as_raw_fd(), libc::POLLIN)
        } else {
            (self.dst.as_raw_fd(), libc::POLLOUT)
        };
        libc::pollfd {
            fd,
            events,
            revents: 0,
        }
    }

    fn advance(&mut self) -> io::Result<bool> {
        let reading = self.pending.is_empty();
        if reading {
            let count = match self.src.read(&mut self.bytes) {
                Err(err) if err.kind() == ErrorKind::WouldBlock => return Ok(false),
                result => result?,
            };
            if count == 0 {
                // All prior bytes were sent. Keep the reverse path alive.
                self.eof = true;
                match self.dst.shutdown(Shutdown::Write) {
                    Err(err) if err.kind() != ErrorKind::NotConnected => return Err(err),
                    _ => return Ok(true),
                }
            }
            self.pending = 0..count;
            self.stalled_since = Some(Instant::now());
        }

        // Try sending immediately on a read, without an extra poll round trip.
        match self
            .dst
            .send_with_flags(&self.bytes[self.pending.clone()], libc::MSG_NOSIGNAL)
        {
            Ok(0) => Err(ErrorKind::WriteZero.into()),
            Ok(n) => {
                self.pending.start += n;
                self.stalled_since = (!self.pending.is_empty()).then(Instant::now);
                Ok(true)
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => Ok(reading),
            Err(err) => Err(err),
        }
    }
}

pub fn run(a: &Socket, b: &Socket, idle: Duration, stall: Duration) -> io::Result<()> {
    a.set_nonblocking(true)?;
    b.set_nonblocking(true)?;
    let mut paths = [Direction::new(a, b), Direction::new(b, a)];
    let mut last_progress = Instant::now();

    while !paths.iter().all(|path| path.eof) {
        // Apply idle time to the pair, not to each read: an active one-way
        // stream is healthy. Bound stalled writes even with reverse traffic.
        let idle_limit = if paths.iter().any(|path| path.eof) {
            stall
        } else {
            idle
        };
        let mut deadline = last_progress + idle_limit;
        for since in paths.iter().filter_map(|path| path.stalled_since) {
            deadline = deadline.min(since + stall);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        let mut fds = paths.each_ref().map(Direction::interest);
        let millis = left.as_millis().max(1) as libc::c_int;
        // SAFETY: fds is a writable array, and the borrowed sockets stay open.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        for (fd, path) in fds.iter().zip(&mut paths) {
            if fd.revents == 0 {
                continue;
            }
            // Read buffered data before interpreting a hangup as EOF.
            match path.advance() {
                Ok(true) => last_progress = Instant::now(),
                Ok(false) if fd.revents & (libc::POLLERR | libc::POLLHUP) != 0 => {
                    return Err(ErrorKind::BrokenPipe.into());
                }
                Ok(false) => (),
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
    }
    Ok(())
}
