use socket2::{Domain, SockAddr, Socket, Type};
use std::env;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::os::fd::{FromRawFd, OwnedFd};

const DEFAULT_PORT: u32 = 50056;
const USAGE: &str = "Usage: ime-vsock-proxy [--port PORT | --systemd]\n\
    Listen on VSOCK CID ANY (default port 50056) or use systemd fd 3.\n\
    The backend is always 127.0.0.1:50056.";

#[derive(Debug, PartialEq)]
enum Mode {
    Bind(u32),
    Activated,
    Help,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message)
}

fn mode(args: &[OsString], pid: Option<OsString>, fds: Option<OsString>) -> io::Result<Mode> {
    if matches!(args, [arg] if arg == "--help" || arg == "-h") {
        return Ok(Mode::Help);
    }
    if pid.is_some() || fds.is_some() || matches!(args, [arg] if arg == "--systemd") {
        if !args.is_empty() && !matches!(args, [arg] if arg == "--systemd") {
            return Err(invalid(
                "socket activation does not accept listener options",
            ));
        }
        if pid != Some(std::process::id().to_string().into()) || fds != Some("1".into()) {
            return Err(invalid(
                "expected LISTEN_PID for this process and LISTEN_FDS=1",
            ));
        }
        return Ok(Mode::Activated);
    }
    match args {
        [] => Ok(Mode::Bind(DEFAULT_PORT)),
        [flag, port] if flag == "--port" => port
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&n| n != 0 && n != libc::VMADDR_PORT_ANY)
            .map(Mode::Bind)
            .ok_or_else(|| invalid("invalid VSOCK port")),
        _ => Err(invalid(USAGE)),
    }
}

fn inherited() -> io::Result<Socket> {
    const FD: libc::c_int = 3;
    // SAFETY: fcntl checks that the descriptor exists before we take ownership.
    if unsafe { libc::fcntl(FD, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: startup is single-threaded; the validated activation contract
    // transfers fd 3 to us, and no other object in this process owns it.
    let fd = unsafe { OwnedFd::from_raw_fd(FD) };
    Ok(Socket::from(fd))
}

fn validate(listener: &Socket) -> io::Result<u32> {
    if listener.domain()? != Domain::VSOCK
        || listener.r#type()? != Type::STREAM
        || !listener.is_listener()?
    {
        return Err(invalid("expected a listening AF_VSOCK SOCK_STREAM socket"));
    }
    match listener.local_addr()?.as_vsock_address() {
        Some((libc::VMADDR_CID_ANY, port)) => Ok(port),
        _ => Err(invalid("expected a VSOCK listener bound to CID ANY")),
    }
}

pub fn open() -> io::Result<Option<Socket>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let socket = match mode(&args, env::var_os("LISTEN_PID"), env::var_os("LISTEN_FDS"))? {
        Mode::Help => {
            println!("{USAGE}");
            return Ok(None);
        }
        Mode::Activated => inherited()?,
        Mode::Bind(port) => {
            let socket = Socket::new(Domain::VSOCK, Type::STREAM, None)?;
            socket.bind(&SockAddr::vsock(libc::VMADDR_CID_ANY, port))?;
            socket.listen(super::MAX_CONNECTIONS as i32)?;
            socket
        }
    };
    let port = validate(&socket)?;
    socket.set_nonblocking(false)?;
    eprintln!(
        "listening on vsock::{port} -> 127.0.0.1:{}",
        super::BACKEND_PORT
    );
    Ok(Some(socket))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_ports() {
        assert_eq!(mode(&[], None, None).unwrap(), Mode::Bind(50056));
        let parse = |port: &str| mode(&["--port".into(), port.into()], None, None);
        assert_eq!(parse("50058").unwrap(), Mode::Bind(50058));
        assert_eq!(parse("70000").unwrap(), Mode::Bind(70000));
        for port in ["0", "4294967295", "4294967296", "invalid"] {
            assert!(parse(port).is_err());
        }
    }
}
