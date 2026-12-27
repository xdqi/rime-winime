use std::net::{Ipv4Addr, TcpListener};
use std::os::fd::OwnedFd;
use std::process::{Command, Stdio};

// A fresh child avoids changing fd 3 or the activation environment of the
// test runner. exec preserves the shell PID as systemd would.
fn reject(script: &str, args: &[&str], expected: &str) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let result = Command::new("/bin/sh")
        .env_clear()
        .stdin(Stdio::from(OwnedFd::from(listener)))
        .args([
            "-c",
            script,
            "activation-test",
            env!("CARGO_BIN_EXE_ime-vsock-proxy"),
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
}

#[test]
fn rejects_tcp_listener_on_fd_three_in_both_activation_modes() {
    for args in [&[][..], &["--systemd"][..]] {
        reject(
            r#"exec 3<&0; LISTEN_PID=$$ LISTEN_FDS=1 exec "$@""#,
            args,
            "expected a listening AF_VSOCK SOCK_STREAM socket",
        );
    }
}

#[test]
fn rejects_missing_or_mismatched_activation_without_falling_back_to_bind() {
    for script in [
        r#"exec "$@""#,
        r#"LISTEN_PID=0 LISTEN_FDS=1 exec "$@""#,
        r#"LISTEN_PID=$$ LISTEN_FDS=2 exec "$@""#,
        r#"LISTEN_PID=$$ exec "$@""#,
    ] {
        reject(script, &["--systemd"], "expected LISTEN_PID");
    }
    reject(
        r#"LISTEN_PID=$$ LISTEN_FDS=1 exec "$@""#,
        &["--port", "50058"],
        "socket activation does not accept listener options",
    );
}
