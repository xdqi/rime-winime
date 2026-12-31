# Contributing

## Development Setup

See [docs/SETUP_AND_USAGE.md](docs/SETUP_AND_USAGE.md) for prerequisites and build instructions.

## Project Layout

- `src/rime-remote/` — Production C++ librime plugin, including its gRPC client in `src/client/`.
- `src/ime-grpc-host-v2/` — Rust gRPC server. Modify this for host-side changes.
- `src/grpc-contract-v2/` — Protobuf definitions. Changes here require rebuilding both sides.
- `src/ime-grpc-host-v2/winelib/` — Default Linux RPC host, including direct TCP and VSOCK listeners.
- `src/reverse/` — Reverse engineering notes and proof-of-concept scripts.
- `docs/` — Technical documentation (see README for index).

## Code Style

- **Rust**: `cargo fmt` + `cargo clippy`
- **C++**: Follow existing librime style (4-space indent, `snake_case` for functions)
- **Proto**: Follow Google's protobuf style guide

## Testing

For plugin changes, use the [standalone build with offline checks](docs/SETUP_AND_USAGE.md#2-build-rime-remote-c-librime-plugin). These cover configuration and snapshot conversion, not live RPCs or IME behavior.

From the host crate, build without launching a Windows runner or connecting to a service:

```bash
cd src/ime-grpc-host-v2
cargo check --locked --lib
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --no-run
cargo test-win32 --locked --no-run
cargo test-win64 --locked --no-run
```

With the Rust dependencies cached, run `make lint-windows` and `make lint-windows BITS=32` from the same directory. These treat warnings as errors in the Windows host, tests, TSF-only library and companion workspace. They do not run Wine. For the [real lifecycle tests](docs/SETUP_AND_USAGE.md#isolated-lifecycle-regressions), use a separate test prefix, never the running service.

For the Linux bundle, follow the [Winelib build](docs/SETUP_AND_USAGE.md#1-build-the-linux-host) and run `make prepare` before any direct Cargo checks. Run the [direct tests and Clippy](src/ime-grpc-host-v2/winelib/README.md#verification) (`dual`, `x86_64`, `wow64`, plus `IME_TSF_CONTROLS=1`), `python3 -I tests/test_ime_host_scripts.py -v`, and `make` (dual single-ELF default, plus `make BITS=64` / `make BITS=32` when single-architecture bundles are needed). Explicit EXE builds remain available with `make exe` and `make exe BITS=32`.

Native linking requires librime. With dependencies cached, `--frozen` also prevents Cargo downloads. A build is not an IME regression run. For real tests use the [isolated test instructions](docs/SETUP_AND_USAGE.md#running-tests). Do not run a blanket test command against a production prefix or listener.

## Documentation

When making significant changes, update the relevant docs in `docs/`. The [LLM_CONTEXT.md](docs/LLM_CONTEXT.md) should always reflect the current production state.
