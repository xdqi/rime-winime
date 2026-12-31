# rime-winime

Use Windows input methods with Rime frontends on Linux (fcitx5-rime or ibus-rime), macOS (Squirrel) and Windows (Weasel). The Windows IME runs in a separate host under Wine; the frontend does not load the IME DLL.

## How It Works

The Rime plugin forwards keys and visible-page selections over gRPC. The host uses the Windows IMM or TSF interfaces to obtain the composition, candidates and committed text. Candidate labels are for display, not a substitute for committed output.

Run one configured IME per host process. Use a dedicated Wine prefix and endpoint per IME, then set `remote/backend_address` in each Rime schema. One host can serve multiple sessions; simultaneous compositions depend on the engine. See [architecture](docs/ARCHITECTURE.md).

## Components

| Component | Role |
|---|---|
| [rime-remote](src/rime-remote/) | Production C++ librime plugin and [gRPC client](src/rime-remote/src/client/grpc_client.cc). |
| [ime-grpc-host-v2](src/ime-grpc-host-v2/) | Default Linux host: [direct Winelib (native x64 or WoW64)](docs/SETUP_AND_USAGE.md#1-build-the-linux-host). The Windows EXE is an explicit fallback; native librime is a test backend. |
| [grpc-contract-v2](src/grpc-contract-v2/proto/rime_service.proto) | The six RPCs and shared messages for `rime.service.v2`. |
| [Winelib listeners](docs/SETUP_AND_USAGE.md#direct-vsock-listener) | Direct Linux VSOCK, TCP or both on one IME instance. No guest relay. |

### Windows IME examples

Match the package to the IME bitness. Both the [direct host](src/ime-grpc-host-v2/winelib/README.md) and the Windows EXE offer [opt-in x64 Wine compatibility](docs/TSF_WINE_COMPAT.md) for WeType and Google Japanese Input. Check the session and lifetime limits before using either engine. Versions and validation scope differ by engine; the entries below are not a cross-platform test matrix.

| IME | Version | Host | Setup |
|---|---|---|---|
| QQ Pinyin | 6.6.6304.400, 6.7.6800.400 | x86 IMM | [Offline runtime and native settings](docs/IMM_QQPINYIN_SLIM.md) (6.7 uses a local helper copy) |
| Sogou Pinyin 10.5b | 10.5.0.4737 | x86 IMM | [IMM setup](docs/SETUP_AND_USAGE.md#wine-environment-setup) |
| Sogou Pinyin 16.3 | 16.3.0.3318 | x64 IMM | [Deployment example](docs/SETUP_AND_USAGE.md#sogou-163-green-package-installation) |
| Sogou Pinyin 16.11 | 16.11.0.6387 | x64 TSF | [TSF host](docs/TSF_SOGOU_1611.md), [offline runtime](docs/TSF_SOGOU_1611_SLIM.md) |
| WeType | 3.0.5.10 | x64 TSF | [Compatibility mode and session limits](docs/TSF_WINE_COMPAT.md) |
| Google Japanese Input | 3.35.6350.0 | x64 TSF | [Compatibility mode and conversion](docs/TSF_WINE_COMPAT.md) |

## Quick Start

### Prerequisites

- Rust 1.94+, GNU Make and the [pinned winelib-rs sources](docs/SETUP_AND_USAGE.md#1-build-the-linux-host); Windows Rust targets are for the standalone EXE and controls
- CMake ≥ 3.16, C++17 compiler
- gRPC C++ and Protobuf
- librime (≥ 1.9)
- Wine with matching Unix development tools, MinGW-w64 and a matching Windows IME (see the engine-specific guides above)

### Build

```bash
# After exporting WINELIB_RS and preparing the Cargo caches in the setup guide:
cd src/ime-grpc-host-v2
make                 # dual single-ELF (x64 + WoW64): target/host/
# make BITS=64       # x64 single-ELF only: target/host64/
# make BITS=32       # WoW64 single-ELF only: target/host32/ (PE32 IME, new WoW64 prefix)

# Rime plugin
cd ../rime-remote
cmake -B build -DCMAKE_PREFIX_PATH=/path/to/librime
cmake --build build
```

### Run

This example uses an already provisioned Sogou 16.3 IMM prefix. Run from `src/ime-grpc-host-v2` after verifying [network isolation](docs/SETUP_AND_USAGE.md#network-isolation-iptables). The listener must match the [sample schema](src/rime-remote/remote.schema.yaml). For a TSF engine, use its guide above instead.

```bash
# Terminal 1: Start the IME host under Wine
WINEPREFIX="${WINEPREFIX:?Set the dedicated Sogou 16.3 prefix}" WINEDEBUG=-all \
  target/host/ime-host \
  --bind 127.0.0.1:50051 --ime-path "C:\\windows\\system32\\SogouPY.ime"

# Terminal 2: Deploy Rime schema and restart your frontend
rime_deployer --build
```

Keep the entire host directory together. Winelib is the project default; existing services are not migrated automatically. Sustained Sogou TSF input still shows [memory growth under Wine](docs/superpowers/plans/2026-12-28-general-ime-host.md#sogou-tsf-heap-investigation-2026-12-29).

Type `nihao` in any editor — you should see Chinese candidates from Sogou.

See [docs/SETUP_AND_USAGE.md](docs/SETUP_AND_USAGE.md) for full setup instructions including Wine prefix creation, IME installation, production systemd deployment, and troubleshooting.

## Documentation

| Document | Audience | Description |
|---|---|---|
| [LLM_CONTEXT.md](docs/LLM_CONTEXT.md) | AI assistants | Compact context manual for code generation |
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | Developers | Component design, data flow, thread model |
| [SETUP_AND_USAGE.md](docs/SETUP_AND_USAGE.md) | Operators | Build, configure, deploy, troubleshoot |
| [DEVELOPMENT_HISTORY.md](docs/DEVELOPMENT_HISTORY.md) | Anyone | Historical decisions and evolution |
| [GRPC_PROTOCOL.md](docs/GRPC_PROTOCOL.md) | Developers | Protobuf message reference, RPC semantics |
| [REVERSE_ENGINEERING.md](docs/REVERSE_ENGINEERING.md) | Researchers | Win32 IME DLL internals, byte_3554, IDA analysis |
| [WIN32_IMM_INTERNALS.md](docs/WIN32_IMM_INTERNALS.md) | Developers | IMM DDI lifecycle, COMPOSITIONSTRING, Wine quirks |

## Version History

| Version | Component | Architecture | Status |
|---|---|---|---|
| v1 | `rime-grpc-proxy` + `ime-grpc-host` | Direct Rime C API loading | Abandoned |
| v2 | `rime-grpc-proxy-v2` + `ime-grpc-host-v2` | Monolithic API hooking | Plugin retired; host and v2 protocol retained |
| v3 | `rime-remote` + `ime-grpc-host-v2` | Standard Rime pipeline | **Production** |

## License

[MIT](LICENSE)
