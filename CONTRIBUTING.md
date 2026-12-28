# Contributing

## Development Setup

See [docs/SETUP_AND_USAGE.md](docs/SETUP_AND_USAGE.md) for prerequisites and build instructions.

## Project Layout

- `src/rime-remote/` — C++ librime plugin (v3, production). Modify this for plugin-side changes.
- `src/ime-grpc-host-v2/` — Rust gRPC server. Modify this for host-side changes.
- `src/grpc-contract-v2/` — Protobuf definitions. Changes here require rebuilding both sides.
- `src/rime-grpc-proxy-v2/` — Predecessor v2 plugin. The plugin is superseded, but `src/grpc_client.{h,cc}` is still compiled by `rime-remote`.
- `src/ime-vsock-proxy/` — Optional Linux guest transport relay.
- `src/reverse/` — Reverse engineering notes and proof-of-concept scripts.
- `docs/` — Technical documentation (see README for index).

## Code Style

- **Rust**: `cargo fmt` + `cargo clippy`
- **C++**: Follow existing librime style (4-space indent, `snake_case` for functions)
- **Proto**: Follow Google's protobuf style guide

## Testing

From the host crate, build without launching a Windows runner or connecting to a service:

```bash
cd src/ime-grpc-host-v2
cargo check --locked --lib
cargo test --locked --no-run
cargo test-win32 --locked --no-run
cargo test-win64 --locked --no-run
```

Native linking requires librime. With dependencies cached, `--frozen` also prevents Cargo downloads. A build is not an IME regression run. For real tests use the [isolated test instructions](docs/SETUP_AND_USAGE.md#running-tests). Do not run a blanket test command against a production prefix or listener.

## Documentation

When making significant changes, update the relevant docs in `docs/`. The [LLM_CONTEXT.md](docs/LLM_CONTEXT.md) should always reflect the current production state.
