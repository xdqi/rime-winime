# IME VSOCK proxy (Linux guest)

A Windows client opens a Hyper-V socket to the guest. This process accepts
`AF_VSOCK/SOCK_STREAM` on CID ANY, port **50056** by default. For each admitted
stream it opens one IPv4 TCP connection to **127.0.0.1:50056**, sets
`TCP_NODELAY` before forwarding, and copies bytes in both directions. There is
no extra header, HTTP/2 termination, payload logging, retry or replay. It
neither starts nor changes Wine or `ime64.service`. No VM NIC, DNS or LAN is
needed. The guest must have a working VSOCK transport for the host.

Only use this on a trusted host/guest boundary. CID ANY is a bind address,
not peer authentication. Any peer able to connect to this VSOCK port can
reach the backend. This does not change the backend's own exposure.

## Build and test

From the repository root on Debian 13 amd64, with Rust and the locked crates
cached locally (`--frozen` disallows downloads and lockfile changes):

```sh
export CARGO_TARGET_DIR="$PWD/.cache/ime-vsock-proxy"
manifest=src/ime-vsock-proxy/Cargo.toml
cargo build --manifest-path "$manifest" --release --frozen
cargo test --manifest-path "$manifest" --release --frozen
bin="$CARGO_TARGET_DIR/release/ime-vsock-proxy"
sha256sum "$bin"
```

The automated tests use Unix stream pairs and test-owned ephemeral TCP ports.
They need neither a hypervisor nor an IME. They cover exact duplex bytes,
partial writes, half-closes, timeouts, concurrent clients, admission limits,
backend failure/recovery, TCP_NODELAY and invalid activation descriptors.

## Temporary trial on the guest

Copy the executable to the guest and set `bin` to its executable path. With
the existing backend listening on TCP 50056, run **one** foreground command:

```sh
"$bin" --port 50058
# Or, to test the same fd-passing path used by the units, without installing:
systemd-socket-activate --listen=vsock::50058 -- "$bin" --systemd
```

Use VSOCK port 50058 on the host for this trial. Omit `--port` in standalone
mode for 50056. The TCP destination never changes. The activation utility
waits for the first client. Stop the foreground trial with Ctrl-C.

`--systemd` requires `LISTEN_PID` to match this process, `LISTEN_FDS=1`, and
fd 3 to be a listening VSOCK stream on CID ANY. With no arguments the same
checks apply if either activation variable exists. Do not pass `--port` with
activation: the socket owns the port. Missing or invalid activation data in
`--systemd` mode is an error, not a fallback to standalone binding.

## Optional system installation

For a fresh install only, from the repository root on the guest with `bin`
set as above. Check that the following binary and unit names are unused;
do not overwrite another installation. Stop any foreground trial first.

```sh
sudo install -m 0755 "$bin" /usr/local/bin/ime-vsock-proxy
sudo install -m 0644 src/ime-vsock-proxy/systemd/ime-vsock-proxy.socket /etc/systemd/system/
sudo install -m 0644 src/ime-vsock-proxy/systemd/ime-vsock-proxy.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now ime-vsock-proxy.socket
```

Enable only the socket. The matching service runs as a dynamic user on the
first connection. Keep it in the host network namespace to reach Wine's
loopback socket. To change the port, change `ListenStream=vsock::50056` in
the installed socket before enabling it. For an existing installation, stop
both proxy units first, change the socket, reload systemd, then start the
socket again. Changing the listener disconnects existing clients.

## Limits and rollback

- 32 active workers, one per connection; excess accepted clients are closed.
  The listener backlog is 32. Each worker has two 16 KiB transfer buffers.
- Connect timeout: 2 seconds. Pair idle timeout: 30 minutes. A blocked write
  or inactivity after a half-close times out after 30 seconds. EOF propagates
  only to the opposite write half, allowing the reply to drain.
- A failed backend connection closes that client. A new client gets a fresh
  attempt; the proxy never resubmits old requests. Stopping the process
  disconnects clients.

To remove only the files installed by the fresh-install commands above:

```sh
sudo systemctl disable --now ime-vsock-proxy.socket
sudo systemctl stop ime-vsock-proxy.service
sudo rm /etc/systemd/system/ime-vsock-proxy.socket /etc/systemd/system/ime-vsock-proxy.service
sudo rm /usr/local/bin/ime-vsock-proxy
sudo systemctl daemon-reload
```

The Wine TCP service is independent and requires no rollback.
