# Setup and Usage Guide

> How to build, configure, and run rime-winime.

---

## Prerequisites

### Linux Host

| Software | Version | Purpose |
|---|---|---|
| Rust toolchain | recent stable | Build `ime-grpc-host-v2` |
| `i686-pc-windows-gnu` target | (via `rustup`) | Cross-compile 32-bit Windows binary (for QQPinyin, Sogou 10.5b) |
| `x86_64-pc-windows-gnu` target | (via `rustup`) | Cross-compile 64-bit Windows binary (IMM or TSF) |
| CMake | ≥ 3.16 | Build `rime-remote` plugin |
| GCC / Clang | C++17 capable | Build `rime-remote` plugin |
| gRPC C++ | ≥ 1.50 | gRPC library and `protoc` plugin |
| Protobuf | ≥ 3.21 | Proto compiler |
| librime | ≥ 1.9 | Rime engine (runtime + development headers) |
| Wine | ≥ 9.0 | Run Windows IME DLLs (32-bit and/or 64-bit prefix) |
| Xvfb | any | Private display for installers and graphical test cases |
| MinGW-w64 | i686 and/or x86_64 | Cross-linker for Windows targets |

### Windows IME DLL

For TSF, follow the engine-specific instructions for [Sogou 16.11](TSF_SOGOU_1611.md) or [WeType and Google Japanese Input](TSF_WINE_COMPAT.md). Only the latter two use the opt-in x64 Wine compatibility mode. A TIP does not require an IMM entry point. The DLL examples below are for **IMM**:

| IME | Version | Arch | Installer |
|---|---|---|---|
| **QQPinyin** | 6.6.6304.400, 6.7.6800.400 | 32-bit | [Version-specific NSIS installers and offline packages](IMM_QQPINYIN_SLIM.md) |
| **Sogou 10.5b** | 10.5.0.4737 | 32-bit | `sogou_pinyin_105b_xp.exe` (Inno Setup, silent install) |
| **Sogou 16.3** | 16.3.0.3318 | 64-bit | Community "green" (portable) package from wuyou.net; deployed via `a.bat` script (no Xvfb needed). |

For direct WoW64, use a **new** `WINEARCH=wow64` prefix and place PE32 files under `C:\Windows\syswow64\`. A legacy win32-only prefix is not a direct host32 fixture.
For 64-bit IMEs: place in Wine's `C:\Windows\system32\` inside a 64-bit prefix.

---

## Building

### 1. Build the Linux host

The default Linux host in this tree uses **direct Winelib dual-target single-ELF packaging** (`cargo-winelib build --target dual --memory mixed --single-elf`). A single ELF64 binary (`ime_winelib.dll`, exposed via relative symlink `ime-host -> ime_winelib.dll`) contains IMM, TSF, TIP, native PE32+ (`win64`), and Wine WoW64 (`wow64`, via an embedded PE32 guest using `memfd` + `mlock`, not Linux multilib or an i686 Rust host); `--tsf-wine-compat` remains x64-only. Single-architecture single-ELF builds (`BITS=64` -> `ime_winelib_x64.dll`, `BITS=32` -> `ime_winelib_wow64.dll`) remain available. Legacy multi-file Winelib bundles, `ime_companion.dll`, and the private snapshot ABI are not used. Keep the [separate control](../src/ime-grpc-host-v2/winelib-control/README.md) out of the package and its build directory.

Use Rust 1.94+, GNU Make, Git, `protoc`, Wine development tools and Unix import archives from one installation. Dual and WoW64 builds also need i686 MinGW-w64 (and at runtime `/proc`, `memfd_create`, `MAP_32BIT` and sufficient `RLIMIT_MEMLOCK` for the embedded PE32 image). From `src/ime-grpc-host-v2`, point `WINELIB_RS` at a trusted local [winelib-rs](https://github.com/xdqi/winelib-rs) repository containing commit `36e07c767151649586e023efa1e3d6cab438b1a0` (`v0.2.0`). `make prepare` archives that commit under `target/winelib-rs`. COM and dual-target support are upstream; no local patch or experimental worktree is required. It never checks out or updates the input repository. Do not edit that generated tree. Inspect and move stale output aside before rebuilding.

```bash
export WINELIB_RS=/absolute/path/to/winelib-rs
export WINELIB_WINE_ROOT=/opt/wine-staging
export PATH="$WINELIB_WINE_ROOT/bin:$PATH"
make prepare
# Cache all locked dependencies on a build machine before frozen builds.
cargo fetch --locked --manifest-path target/winelib-rs/Cargo.toml
cargo fetch --locked --manifest-path winelib/Cargo.toml
make                  # target/host/ (dual single-ELF: ime_winelib.dll + ime-host -> ime_winelib.dll)
# make BITS=64        # target/host64/ (x64 single-ELF: ime_winelib_x64.dll + ime-host symlink)
# make BITS=32        # target/host32/ (WoW64 single-ELF: ime_winelib_wow64.dll + ime-host symlink)
```

The [Makefile](../src/ime-grpc-host-v2/Makefile) builds its CLI from the same prepared sources and refuses to mix legacy multi-file artifacts or mismatched single-ELF payloads in the output directory. Use an absolute `CARGO_TARGET_DIR` to move build products and packages; preparation still uses the fixed path above. Build outside live service directories. Copy the **whole** [bundle](../src/ime-grpc-host-v2/winelib/README.md) as a unit, preserving `ime-host` as a relative symlink to its `.dll` payload (never a hard link or a renamed file without `.dll`). In the default `dual` binary, the pre-Wine Rust [launcher](../src/ime-grpc-host-v2/winelib/src/launcher.rs) expects an absolute `WINEPREFIX` for a provisioned dedicated 64-bit / `WINEARCH=wow64` prefix, selects Win64 or WoW64 from `--arch` / `GRPC_IME_ARCH`, PE headers (with `system32` -> `syswow64` fallback) or offline registry TIP views (failing closed on conflicts or ambiguity), derives `WINE_LIBDIR` from `WINE_LIBDIR`, `WINELOADER`, or `wine` on `PATH`, and overrides empty/`win64` `WINEARCH` to `wow64` for WoW64 without modifying `WINEPREFIX`. Single-architecture builds run directly without a wrapper: under relocated Wine, `BITS=64` requires explicit `WINE_LIBDIR`, and `BITS=32` requires `LD_LIBRARY_PATH=<wine_libdir>/x86_64-unix` (and avoiding inherited `WINEARCH=win64` on Wine 12). The host does not create a sandbox or select another engine on failure.

For manual TCP rollback, stop the host, wait for its listener and private prefix to be released, and explicitly reopen clients. `cargo fetch --locked` then `make exe` builds `target/x86_64-pc-windows-gnu/release/ime-grpc-host-v2.exe`; use `make exe BITS=32` for `i686-pc-windows-gnu`. Run it via `wine` with the same IME options. Plain `cargo build --release` on Linux still builds the native librime test backend, not a Windows IME host. No installer, service or prefix is migrated automatically.

#### Experimental Winelib heap routing

This section applies only to the legacy [companion control](../src/ime-grpc-host-v2/winelib-control/README.md). Direct builds use native Windows heaps and do not accept `--ime-heap`. To build the [optional routing layer](superpowers/specs/2026-12-29-winelib-heap-routing-design.md), supply an absolute path to trusted **mimalloc 3.0.1** sources with `include/`, `src/static.c` and `LICENSE`. The tested Debian `3.0.1+ds` orig archive has SHA-256 `d00894960015ab2eecd0a8c738462796d6ef9ec2ec9c3f734eb85d1e57eb1ae3`. Build from the host directory, not the extracted source tree. The optional build also requires Clang with MinGW target support (tested with Clang 19), matching MinGW headers, `ar` and GCC. Clang compiles the allocator with native PE TLS rather than GCC's emulated thread storage. The companion links mimalloc statically without CRT replacement or `MIMALLOC_*` environment tuning, and pins the Rust interception dependency in its lockfile. Include all third-party notices when redistributing.

```bash
export MIMALLOC_SRC=/absolute/path/to/mimalloc-3.0.1
cargo fetch --locked --manifest-path companion/Cargo.toml
make heap-control           # builds only heap-control64; does not run Wine
make heap-control BITS=32   # builds only heap-control32
```

Only in the [isolated test environment](#running-tests), mount the matching `heap-control64` or `heap-control32` directory as `/app`. Run `wine /app/control.exe busy` to check rejection with another Windows thread present, then `wine /app/control.exe` in a fresh process. Require `heap busy control: PASS` and `heap control: PASS`, both exiting 0. The test uses separate producer and consumer DLLs, heap walking, wrong-owner and failed resize controls, concurrent readers, worker exit, private heap reuse, pressure and migration. Do not ship the test directory.

For a trial, append `--ime-heap 40` to the legacy control service arguments in a **fresh isolated process**. `auto` currently has no qualified combinations; it and `off` both leave the native entries untouched. Explicit modes require Wine reporting `12.0-rc3`, an otherwise idle Windows owner thread and a routing-enabled companion. They fail startup on missing support. The version check is not a compatibility guarantee. A 32 MiB exclusive virtual arena serves selected allocations on ordinary heaps. On pressure new allocations can fall back to Wine. The launcher reports the effective policy at startup and nonzero routing/fallback counts before normal shutdown (32-bit wrapping counters, not live memory). Restart with `--ime-heap off` to roll back. No Wine files, IME settings, RPC messages, helper processes or standalone EXE options are changed.

This is **not a transparent Windows heap replacement**. Only ordinary positive-size allocations on the process heap or newly observed growable private heaps are considered. Excess private heaps beyond 128 concurrent tracked lifetimes stay native. Consumers requiring exception-raising resizes, special heap flags or unsupported metadata behavior are not qualified. Do not use this setting to qualify an unknown IME or Wine build. Installation changes the current process's heap entry points; a partial installation failure terminates the host rather than switching allocators in place.

#### Offline checks

Run the [direct unit and generation checks](../src/ime-grpc-host-v2/winelib/README.md#verification) after `make prepare`. The [old ABI fixture](../src/ime-grpc-host-v2/winelib-control/README.md) is not a startup mode of `ime-host`. Only the companion workspace has the ABI and fault-injection tests.

#### Serve gRPC v2 from Linux

Use a fresh disk-backed prefix, private desktop and clipboard, no external routes and a private loopback. Start **one** of the following in a fresh matching prefix with private loopback and no other listener at this address:

```bash
# x86 IMM
/app/ime-host --bind 127.0.0.1:50051 \
  --ime-type imm --ime-path 'C:\windows\syswow64\QQPinyin.ime'

# x64 TSF
/app/ime-host --bind 127.0.0.1:50051 \
  --ime-type tsf --tip-clsid '{E7EA138E-69F8-11D7-A6EA-00065B844310}' \
  --tip-dll 'C:\windows\system32\SogouTSF.ime' --tsf-ui-less
```

Point a v2 client inside the same network namespace at that endpoint. The default address is `127.0.0.1:50051`; keep this plaintext service isolated. Direct TSF selects a TIP by `--tip-clsid`, `--tip-name`, or basename `--tip-dll` (activating via COM), or directly from an absolute Windows `--tip-dll` path for an unregistered TIP. It initializes a real worker before listening. `--help` lists the options. There is no schema routing or automatic session expiry.

For ordered shutdown send Linux SIGTERM to the **actual host PID** reported by `Winelib RPC pid=...` in its PID namespace (verified via `ime-host-stop.py` in systemd units). Check the process exit status and private wineserver wait independently. The host does not force-stop a hung native call or kill IME helpers.

The service returns `RESOURCE_EXHAUSTED` rather than waiting for space when 16 jobs are already queued. An admitted destroy is ordered even if its caller cancels. `FAILED_PRECONDITION` after rejected local delivery requires an explicit `GetCommit` or close. Do not replay a key or selection on an RPC error: cancellation cannot undo a dispatched call or recover a lost response.

#### Direct VSOCK listener

The resident **Winelib** host can accept gRPC v2 directly on Linux `AF_VSOCK/SOCK_STREAM`. The fallback Windows EXE and native librime test backend do not gain this transport. Neither a TCP backend nor a forwarding process is required. Keep the same isolation and matching-bitness rules above. Use only with trusted host/guest peers: this is plaintext, CID ANY is not authentication, and IP firewall rules alone do not restrict VSOCK.

```bash
# Example inside a prepared Linux guest: VSOCK only, no TCP listener.
/app/ime-host --bind vsock::50056 \
  --ime-type imm --ime-path 'C:\windows\system32\SogouPY.ime'
```

- `--bind vsock::50056` binds CID ANY, using the former guest port. `--bind vsock:1:70000` binds Linux CID_LOCAL for testing only. VSOCK ports are 32-bit (1–4294967294); the kernel can require privileges on low ports.
- To keep a local TCP client too, use `--bind 127.0.0.1:50056 --bind vsock::50056` or set `GRPC_BIND_ADDR=127.0.0.1:50056,vsock::50056` without `--bind`. Both transports share sessions, not separate access domains. Omitting both settings selects only `127.0.0.1:50051`. A failed bind aborts startup; there is no fallback to TCP.
- Continue using the existing `hvsock:` target in a Weasel build with Hyper-V transport, pointing at the matching guest and port. `vsock::PORT` is the Linux listener syntax, not a replacement client URI. The guest kernel and hypervisor must support the transport. A local Linux loopback test does not establish Hyper-V compatibility.
- The VSOCK backlog and active connection limit are 32. Extra clients are closed. VSOCK inactivity expires after 30 minutes, a blocked write or inactivity after half-close after 30 seconds. These are transport limits, not session expiry or RPC deadlines.
- Use a regular resident service, not systemd socket activation. If the retired `ime-vsock-proxy.socket` and `.service` are installed, plan a separate cutover: release the old listener before binding its port and ensure only one host owns the Wine prefix. Repository changes do not stop or uninstall anything. An EXE-only rollback still needs the previous relay for Hyper-V.

To check kernel loopback without Wine or an IME, run this separately from `src/ime-grpc-host-v2` in an isolated Linux environment with VSOCK loopback support. The test requests a local ephemeral port, not CID ANY:

```bash
cargo test --locked --manifest-path winelib/Cargo.toml -- \
  --ignored --exact transport::tests::kernel_loopback_preserves_reply_after_half_close
```

### 2. Build rime-remote (C++ librime plugin)

The plugin includes its own gRPC client. Keep `src/grpc-contract-v2` beside `src/rime-remote` so [CMake](../src/rime-remote/CMakeLists.txt) can generate the bindings from `proto/rime_service.proto`. A symlink from `librime/plugins/` can point to this source tree. For a plugin copied into `librime/plugins/rime-remote`, the build also checks `deps/sogou/src/grpc-contract-v2` under the directory containing `librime/`.

**Standalone build** (links to system librime):

```bash
cd src/rime-remote

# gRPC needs a CMake config package. Protobuf can also use FindProtobuf.
# pkg-config supplies librime. The offline checks are optional (default OFF).
cmake -S . -B build -DCMAKE_BUILD_TYPE=Release -DRIME_REMOTE_BUILD_TESTS=ON
cmake --build build
(cd build && ctest --output-on-failure)

# Plugin: build/librime-remote.so
```

**Integrated build** (as part of librime):

When building librime from source, place `rime-remote` in `plugins/` and it will be compiled as part of `librime.so`:

```bash
# In the librime source tree:
cd plugins/
ln -s /path/to/src/rime-remote .

# Then build librime normally:
cd ..
cmake -B build -DBUILD_MERGED_PLUGINS=ON
cmake --build build
```

The CMakeLists.txt detects the `rime_library` variable set by librime's build system and compiles as an object library instead of a shared library.

**Weasel (Windows) build:**

```powershell
# In the librime source tree (Weasel uses its own librime):
$env:RIME_PLUGINS="rime-remote"
build.bat release
# gRPC triplet must be x64-windows-static
# Copy remote.schema.yaml to build/bin/Release for testing
```

**Squirrel (macOS) build:**

```bash
# Build grpc via homebrew first: brew install grpc
# Symlink plugin into librime/plugins/
ln -s /path/to/src/rime-remote librime/plugins/rime-remote
# Build via librime Makefile
make -C librime
# Output: librime/dist/lib/rime-plugins/librime-remote.dylib
```

---

## Wine Environment Setup

Before starting Wine, verify [IPv4 and IPv6 isolation](#network-isolation-iptables). Use one dedicated prefix per IME. A prefix is not a network, desktop or clipboard sandbox. Do not use the following setup commands in a live prefix. Keep graphical installers and visible test editors on a private display.

### 1. Create Wine Prefix

Choose **one** example in a fresh shell, using a new, empty prefix path. Match the launcher, prefix architecture and IME. For Sogou 10.5b use a separate x86 prefix instead of the QQ Pinyin prefix.

For QQ Pinyin, the command below accepts **6.6.6304.400 only**. For **6.7.6800.400**, use the [separate helper copy and matching manifests](IMM_QQPINYIN_SLIM.md#qq-pinyin-67) instead, including for settings. This helper provisions a win32-only prefix for the Windows EXE, **not** direct host32. For direct host32 provision a new WoW64 prefix with the matching x86 runtime, private registry and dictionaries. Do not convert an existing prefix in place.

```bash
# QQ Pinyin 6.6.6304.400 x86, from the repository root; the destination must not exist.
src/ime-grpc-host-v2/scripts/qqpinyin.sh create \
  "${QQ_INSTALLER:?}" "$HOME/qqpinyin-6.6.6304.400"
export WINEPREFIX="$HOME/qqpinyin-6.6.6304.400/prefix" WINEARCH=win32
```

```bash
# Sogou 16.3 x64
export WINEPREFIX="$HOME/.wine-sogou-163" WINEARCH=win64
wineboot -i
```

### 2. Install IME DLL

Use an isolated installer environment for the selected IME. For Sogou 10.5b, the installer needs a display. Both [QQ Pinyin offline recipes](IMM_QQPINYIN_SLIM.md) already install the x86 `pureIME` image, dictionaries and registry values. Do not overwrite it with the different top-level `QQPinyin.ime`. For Sogou 16.3 see the [installation example](#sogou-163-green-package-installation).

The hidden IMM host uses a message-only window. Direct TSF enables a per-session message-only EDIT only without DISPLAY and WAYLAND_DISPLAY. A TSF host can use a real or message-only EDIT; see [editor capture requirements](TSF_SOGOU_1611.md#multiline-input).

### 3. Suppress Wine Dialogs

```bash
export WINEDLLOVERRIDES="mscoree=d;mshtml=d"
export WINEDEBUG=-all
```

### 4. Wine Wrapper Script (recommended)

Create `run_host.sh`:

```bash
#!/bin/bash
export WINEPREFIX="${QQ_WOW64_PREFIX:?Set a provisioned isolated WoW64 prefix}"
export WINEARCH=wow64
export WINEDEBUG=-all
export WINEDLLOVERRIDES="mscoree=d;mshtml=d"

exec /path/to/host32/ime-host \
  --bind 127.0.0.1:50051 \
  --ime-path "C:\\windows\\syswow64\\QQPinyin.ime"
```

For 64-bit Sogou 16.3, use a separate wrapper and set `remote/backend_address` to `127.0.0.1:50056`:

```bash
#!/bin/bash
export WINEPREFIX="$HOME/.wine-sogou-163"
export WINEDEBUG=-all
export WINEDLLOVERRIDES="mscoree=d;mshtml=d"

exec /path/to/host64/ime-host \
  --bind 127.0.0.1:50056 \
  --ime-path "C:\\windows\\system32\\SogouPY.ime"
```

---

## Configuration

### ime-grpc-host-v2 CLI Options

| Flag | Env Variable | Default | Description |
|---|---|---|---|
| `--arch` | `GRPC_IME_ARCH` | auto | Winelib host (`win64`/`x64`/`x86_64`/`64` or `wow64`/`win32`/`x86`/`32`): overrides automatic PE/registry selection in the dual single-ELF binary, or validates against the compiled target in single-architecture builds |
| `--bind` | `GRPC_BIND_ADDR` | `127.0.0.1:50051` | gRPC listen address |
| `--ime-heap` | `GRPC_IME_HEAP` | `auto` | Legacy companion control only. `off`, `auto` (currently native), or an explicit experimental cutoff in bytes: `16`, `40`, `64`, `128`, `256`. |
| `--ime-type` | `GRPC_IME_TYPE` | `imm` | Select `imm` or `tsf` at startup |
| `--tip-clsid` | `GRPC_TIP_CLSID` | unset | TSF class ID |
| `--tip-name` | `GRPC_TIP_NAME` | unset | TSF display name substring resolved from the Wine/Windows registry |
| `--tip-dll` | `GRPC_TIP_DLL` | unset | Trusted absolute Windows DLL path (with `--tip-clsid` or `--tip-name`), or a registered DLL filename resolved via registry |
| `--tsf-ui-less` | `GRPC_TSF_UI_LESS` | `false` | Require UI-less TSF activation and host UI elements |
| `--tsf-wine-compat` | `GRPC_TSF_WINE_COMPAT` | `false` | Native x64 Winelib or Windows EXE: opt in to [Wine compatibility for WeType or Google Japanese Input](TSF_WINE_COMPAT.md); separate from `--tsf-ui-less` |
| `--ime-path` | `GRPC_IME_PATH` | `C:\Windows\system32\SogouPY.ime` | Path to `.ime` DLL (Wine path) |
| `--show-window` | `GRPC_SHOW_WINDOW` | `false` | Show the IMM/TSF host window on a private desktop (disables Sogou TSF STA reuse). [Headless x64 Wine TSF](TSF_SOGOU_1611.md#multiline-input) can receive pastes without this flag. |
| `--session-timeout-sec` | `GRPC_SESSION_TIMEOUT_SEC` | `600` | EXE only, parsed but unused. Explicitly destroy sessions; TSF permits 32 open sessions. |

### rime-remote Schema

Copy `remote.schema.yaml` to Rime user directory (e.g., `~/.local/share/rime/`).

Key settings in the schema:

```yaml
remote:
  backend_address: "127.0.0.1:50051"   # must match --bind
  rpc_timeout_ms: 1000                  # gRPC deadline in milliseconds
  v_mode_preedit_regex: "^v\\d"         # Sogou v-mode detection regex

menu:
  page_size: 7                          # candidates per page

ascii_composer:
  switch_key:
    Shift_L: commit_code    # Left Shift: commit raw input + toggle ASCII
    Shift_R: commit_code    # Right Shift: same
```

The host ignores `remote/backend_schema_id` for engine selection. Use distinct addresses for distinct hosts. The client is pooled per address, so the first RPC timeout and subsequent changes to the V-mode regex can affect other schemas for that address.

**Switch key actions:**
- `commit_text` — commit current composition translation
- `commit_code` — commit raw input string
- `inline_ascii` — preserve the backend composition
- `clear` — cancel the composition
- `noop` — no mode-switch action

### librime Plugin Loading

Ensure `rime-remote` is discoverable by librime:
- **Standalone**: Copy `librime-remote.so` to librime's plugin directory (e.g., `/usr/lib/rime-plugins/`)
- **Integrated**: No extra step needed if built as a merged plugin

Then set the schema as default in `default.custom.yaml`:

```yaml
patch:
  schema_list:
    - schema: remote
```

---

## Running

### Start the Server

```bash
# Terminal 1: IME host (no Xvfb needed)
./run_host.sh
# Expected output:
#   Starting RimeService v2 at 127.0.0.1:50051
```

### Start Rime

```bash
# Terminal 3: Deploy Rime schema and restart
rime_deployer --build
# Then restart your Rime frontend (ibus-daemon, fcitx5, etc.)
```

### Verify End-to-End

1. Open any text editor
2. Activate the "Remote IME" schema in Rime
3. Type `nihao` — you should see pinyin composition and Chinese candidates from the backend IME
4. Press `1` to select the first candidate — `你好` should be committed

### Test Client (manual verification)

The demo sends one `a` to **fixed** `http://127.0.0.1:50051` and does not close its session. Run it only with an isolated throwaway server on that port. It does not read `GRPC_SERVER_ADDR` or `--bind`.

```bash
cd src/ime-grpc-host-v2
cargo run --bin test-client
```

---

## Production Deployment (Dedicated Server)

This section describes the actual production setup running on a dedicated Debian 13 (trixie) machine. The host is `ime` — a bare-metal or VM server with no desktop environment.

### OS and Wine Installation

```bash
# Debian 13.4 (trixie)
cat /etc/debian_version   # 13.4

# Install Wine staging from official WineHQ repository
sudo mkdir -pm755 /etc/apt/keyrings
wget -O - https://dl.winehq.org/wine-builds/winehq.key | \
  sudo gpg --dearmor -o /etc/apt/keyrings/winehq-archive.key -
sudo wget -NP /etc/apt/sources.list.d/ \
  https://dl.winehq.org/wine-builds/debian/dists/trixie/winehq-trixie.sources
sudo apt update
sudo apt install --install-recommends winehq-staging
sudo apt install winetricks
```

### Dedicated Service User

A dedicated `ime` user (uid 1001) runs the Wine host. No login shell needed in production, but `/bin/bash` is set for maintenance:

```bash
# Created as: useradd -r -m -s /bin/bash ime
# Verify:
grep ime /etc/passwd
# ime:x:1001:1001::/home/ime:/bin/bash
```

### Network Isolation (iptables)

Block new outbound connections from the dedicated `ime` account **on both IPv4 and IPv6**. IPv4 `iptables` rules do not cover IPv6. Apply the rules before starting Wine, including during installation and prefix updates. These OUTPUT rules do not restrict who can connect to the gRPC listener.

On a fresh Debian host, install `iptables` and `iptables-persistent` first (`sudo apt install iptables iptables-persistent`). On an existing deployment, back up the saved configuration and add only missing rules. Inspect both OUTPUT chains before continuing: an earlier ACCEPT can bypass the restrictions below.

```bash
sudo iptables -S OUTPUT
sudo ip6tables -S OUTPUT
```

Apply the policy in Bash. Do not start Wine if either address family fails verification.

```bash
set -euo pipefail
ime_uid=$(id -u ime)

# Existing IPv4 policy: reject NEW connections, including new loopback connections.
# Replies to inbound gRPC requests are not NEW.
sudo iptables -A OUTPUT -m owner --uid-owner "$ime_uid" \
  -m conntrack --ctstate NEW -j REJECT --reject-with icmp-port-unreachable
sudo iptables -A OUTPUT -d 127.0.0.1/32 -m owner --uid-owner "$ime_uid" -j ACCEPT

# IPv6: exempt ::1 and established/related traffic, including gRPC replies.
sudo ip6tables -A OUTPUT ! -d ::1/128 -m owner --uid-owner "$ime_uid" \
  -m conntrack ! --ctstate ESTABLISHED,RELATED -j REJECT --reject-with icmp6-adm-prohibited

# Verify both REJECT rules before saving. A syntax check alone cannot detect a missing rule.
sudo iptables -C OUTPUT -m owner --uid-owner "$ime_uid" \
  -m conntrack --ctstate NEW -j REJECT --reject-with icmp-port-unreachable
sudo ip6tables -C OUTPUT ! -d ::1/128 -m owner --uid-owner "$ime_uid" \
  -m conntrack ! --ctstate ESTABLISHED,RELATED -j REJECT --reject-with icmp6-adm-prohibited
sudo netfilter-persistent save
sudo sh -c 'iptables-restore --test < /etc/iptables/rules.v4 && ip6tables-restore --test < /etc/iptables/rules.v6'
```

Run local IPv4 gRPC clients and probes under a **different account** in the same network namespace. The IPv4 REJECT applies to new connections from `ime` even to `127.0.0.1`; the later ACCEPT does not override it.

The saved rules contain a numeric UID. Recheck it if the service account changes. For a local-only test, use the host's own non-loopback IPv6 address (verify `ip -6 route get` reports `local` via `lo`). A new connection from `ime` should increment the REJECT counter in `sudo ip6tables -nvxL OUTPUT`; `::1` and replies to inbound requests should still work.

### Sogou 16.3 Green Package Installation

Sogou 16.3 is installed from a "green" (portable) package obtained from: `https://bbs.wuyou.net/forum.php?mod=viewthread&tid=430198`

This is NOT the official Sogou installer — it's a community-maintained green package. The original green package's provided scripts (`_绿化.bat` etc.) call many Windows-specific tools (VBS, mshta, COM automation) that fail under Wine, so a custom `a.bat` was written to replace them.

The package is deployed to a 64-bit Wine prefix:

```
/opt/ime/.wine64/drive_c/Program Files/Sogou/
├── 16.3.0.3318/           # Version directory (contains SGTool.exe, SogouTSF.dll, etc.)
│   ├── _Green/            # Green package payload
│   │   ├── SogouPY.ime    # 32-bit IME DLL
│   │   ├── SogouPY64.ime  # 64-bit IME DLL (copied to system32 as SogouPY.ime)
│   │   ├── SogouTSF.ime   # 32-bit TSF component
│   │   ├── SogouTSF64.ime # 64-bit TSF component
│   │   ├── Binmay.exe     # Binary patcher (for env.ini tweaks)
│   │   ├── NirCmd.exe     # Shortcut creator
│   │   └── SogouPY/       # Default user data
│   └── Scd/               # Bundled cell dictionaries (.scel)
├── a.bat                  # ← Custom deployment script (see below)
├── _绿化.bat              # Original green script (NOT used — too Windows-specific for Wine)
└── _卸载.bat              # Original uninstaller
```

#### Deployment Script (`a.bat`)

Custom script created to replace the original green package scripts that fail under Wine. Performs 5 steps:

1. **Copy IME DLLs** to Wine system directories — detects 64-bit via `CommonProgramW6432`: `SogouPY64.ime` → `system32\SogouPY.ime`, `SogouPY.ime` → `SysWOW64\` (WoW64 layer)
2. **Patch `env.ini`** — binary-patch via Binmay to disable candidate emoji and hide status bar
3. **Write registry entries** — IME registration under `HKLM\SOFTWARE\SogouInput`, then block ads, telemetry, red-dot notifications, AI chat, and user-experience reporting under `HKCU\SOFTWARE\SogouInput*`
4. **Register IME components** — `SGTool.exe --appid=install -i -w`, `regsvr32` for TSF DLLs, install bundled cell dictionaries (`.scel`)
5. **Create shortcuts** — desktop shortcuts via NirCmd, Shortcut.exe, or mshta VBS fallback

Full script content:

```batch
@echo off
:: Switch to script directory
cd /d "%~dp0"
Set "SGdir=%CD%"
Set "XD=%SGdir:&=^&%"

:: Find version folder and enter
Set SGver=&for /f "delims=" %%i in ('dir /a:d /o:d /b 2^>nul') do if exist "%%~i\Data\Runtime.ini" Set "SGver=%%~i"
cd "%SGver%" 1>nul 2>nul

echo [1/5] Killing old processes and copying core files...
taskkill /f /im SGTool.exe /t 1>nul 2>nul

:: Copy IME files based on architecture
if defined CommonProgramW6432 (
    Set "SW=HKLM\SOFTWARE\WOW6432Node"
    copy /v /y "_Green\SogouPY.ime" "%WinDir%\SysWOW64\" 1>nul 2>nul
    copy /v /y "_Green\SogouPY64.ime" "%WinDir%\System32\SogouPY.ime" 1>nul 2>nul
    copy /v /y "_Green\SogouTSF.ime" "%WinDir%\SysWOW64\" 1>nul 2>nul
    copy /v /y "_Green\SogouTSF64.ime" "%WinDir%\System32\SogouTSF.ime" 1>nul 2>nul
) else (
    Set "SW=HKLM\SOFTWARE"
    copy /v /y "_Green\SogouPY.ime" "%WinDir%\System32\" 1>nul 2>nul
    copy /v /y "_Green\SogouTSF.ime" "%WinDir%\System32\" 1>nul 2>nul
)

echo [2/5] Applying binary patches (env.ini)...
Set "SGData=%AppData%"
xCopy /c /e /h /r /y "_Green\SogouPY" "%SGData%\SogouPY\" 1>nul 2>nul

:: Binmay: Disable candidate emoji
_Green\Binmay.exe -s 45006D006F006A006900460069006C006C003D0030 -S "0fffffffffffffffffff0ffffffffffffffffffff0" -r 45006D006F006A006900460069006C006C003D0030 -U "%SGData%\SogouPY\env.ini" 1>nul 2>nul
:: Binmay: Hide status bar
_Green\Binmay.exe -s 53007400610074007500730041007000700065006100720061006E00630065003D0030 -S "0fffffffffffffffffffffff0ffffffffffffffffffffffffffffffffffffffffffff0" -r 53007400610074007500730041007000700065006100720061006E00630065003D0032 -U "%SGData%\SogouPY\env.ini" 1>nul 2>nul

echo [3/5] Writing registry (Ad-block, Telemetry, File Associations)...
reg add "%SW%\SogouInput" /f /ve /t REG_SZ /d "%SGdir%" 1>nul 2>nul
reg add "%SW%\SogouInput" /f /v "EnableSogouEudc" /t REG_DWORD /d "1" 1>nul 2>nul
reg add "%SW%\SogouInput" /f /v "PatchFlag" /t REG_DWORD /d "1" 1>nul 2>nul
reg add "%SW%\SogouInput" /f /v "Version" /t REG_SZ /d "%SGver%" 1>nul 2>nul

:: Core settings to block ads, pop-ups, and AI models
reg add "HKCU\SOFTWARE\SogouInput" /f /v "Recover" /t REG_DWORD /d 0 1>nul 2>nul
reg add "HKCU\SOFTWARE\SogouInput" /f /v "UpUseBT" /t REG_DWORD /d 0 1>nul 2>nul
reg add "HKCU\SOFTWARE\SogouInput" /f /v "SendUserExperience" /t REG_DWORD /d 0 1>nul 2>nul
reg add "HKCU\SOFTWARE\SogouInput.store.user" /f /v "EnableShowJumpSogou" /t REG_DWORD /d 0 1>nul 2>nul
reg add "HKCU\SOFTWARE\SogouInput.store.user" /f /v "Status_Pop_Switch" /t REG_DWORD /d 0 1>nul 2>nul
reg add "HKCU\SOFTWARE\SogouInput.store.user" /f /v "Status_Skin_Red" /t REG_DWORD /d 0 1>nul 2>nul
reg add "HKCU\SOFTWARE\SogouInput.store.user" /f /v "Systoast_Enable" /t REG_DWORD /d 0 1>nul 2>nul
reg add "HKCU\SOFTWARE\SogouInput.store.user\Large_Model\IChat" /f /v "Enable_Try_Launch" /t REG_DWORD /d 0 1>nul 2>nul
reg add "HKCU\SOFTWARE\SogouInput.store.user\Large_Model\Temp" /f /v "Enable_Tlar" /t REG_DWORD /d 0 1>nul 2>nul

:: File associations for dictionaries (.scel) and skins (.ssf)
reg add "HKLM\SOFTWARE\Classes\.scel" /f /ve /t REG_SZ /d "SogouCellDict" 1>nul 2>nul
reg add "HKLM\SOFTWARE\Classes\.ssf" /f /ve /t REG_SZ /d "SogouSkinFile" 1>nul 2>nul
reg add "HKLM\SOFTWARE\Classes\SogouCellDict\Shell\Open\Command" /f /ve /t REG_SZ /d "\"%XD%\%SGver%\SGTool.exe\" -line 0 -border --appid=scdreg -add \"%%1\"" 1>nul 2>nul
reg add "HKLM\SOFTWARE\Classes\SogouSkinFile\Shell\Open\Command" /f /ve /t REG_SZ /d "\"%XD%\%SGver%\SGTool.exe\" -line 0 -border --appid=skinreg -install -c \"%%1\"" 1>nul 2>nul

echo [4/5] Registering components (SGTool) and loading dictionaries...
SGTool.exe --appid=install -i -w
regsvr32 /s "%CD%\SogouTSF.dll" 1>nul 2>nul
regsvr32 /s "%WinDir%\System32\SogouTSF.ime" 1>nul 2>nul
if defined CommonProgramW6432 regsvr32 /s "%WinDir%\SysWOW64\SogouTSF.ime" 1>nul 2>nul

SGTool.exe --appid=scdreg -register "%CD%"
SGTool.exe --appid=skinreg -register "%CD%"
SGTool.exe --appid=ucfont -yahei -extb6 "%CD%"
SGTool.exe --appid=pinyinrepair /k
SGTool.exe --appid=scdreg -ConvV1toV2InstPath "%CD%"

:: Batch install local .scel files
for %%a in (Scd\*.scel) do (SGTool.exe --appid=scdreg -add "%%~a" -s)

SGTool.exe --appid=scdreg -CombScd "%CD%"
SGTool.exe --appid=scdreg -cdefault
SGTool.exe --appid=userpage -register_protocol
SGTool.exe --appid=dictconv

echo [5/5] Creating shortcuts...
Set "lnkPath=%USERPROFILE%\Desktop"

:: Extract and create shortcuts
if exist "_Green\NirCmd.exe" (
    "_Green\NirCmd.exe" shortcut "%SGdir%\%SGver%\SGTool.exe" "%lnkPath%" "SG_Config" "--appid=config" "%CD%\SGTool.exe" 0
    "_Green\NirCmd.exe" shortcut "%SGdir%\%SGver%\SGTool.exe" "%lnkPath%" "SG_IME_Mgr" "--appid=config /m" "%CD%\SGTool.exe" 0
    "_Green\NirCmd.exe" shortcut "%SGdir%\%SGver%\SGTool.exe" "%lnkPath%" "SG_Symbols" "--appid=exinput -cid=totalsym" "%CD%\SGTool.exe" 0
) else if exist "_Green\Shortcut.exe" (
    "_Green\Shortcut.exe" "%lnkPath%\SG_Config.lnk" "%SGdir%\%SGver%\SGTool.exe" "--appid=config" "%CD%\SGTool.exe" 0
    "_Green\Shortcut.exe" "%lnkPath%\SG_IME_Mgr.lnk" "%SGdir%\%SGver%\SGTool.exe" "--appid=config /m" "%CD%\SGTool.exe" 0
    "_Green\Shortcut.exe" "%lnkPath%\SG_Symbols.lnk" "%SGdir%\%SGver%\SGTool.exe" "--appid=exinput -cid=totalsym" "%CD%\SGTool.exe" 0
) else (
    mshta VBScript:Execute("Set a=CreateObject(""WScript.Shell""):Set b=a.CreateShortcut(""%lnkPath%\SG_Config.lnk""):b.TargetPath=""%SGdir%\%SGver%\SGTool.exe"":b.Arguments=""--appid=config"":b.Save:Close")
    mshta VBScript:Execute("Set a=CreateObject(""WScript.Shell""):Set b=a.CreateShortcut(""%lnkPath%\SG_Symbols.lnk""):b.TargetPath=""%SGdir%\%SGver%\SGTool.exe"":b.Arguments=""--appid=exinput -cid=totalsym"":b.Save:Close")
)

echo Setup Complete.
exit /b
```

Run inside Wine:

```bash
sudo -u ime bash -c '
  export WINEPREFIX=/opt/ime/.wine64
  export WINEDEBUG=-all
  cd "/opt/ime/.wine64/drive_c/Program Files/Sogou"
  wine cmd /c a.bat
'
```

After this, `SogouPY.ime` (64-bit PE32+) lives at `C:\Windows\system32\SogouPY.ime` inside the Wine prefix.

### Systemd Service

Example for a dedicated, non-delegated cgroup v2 service. Stage the matching single-ELF Winelib bundle under `/opt/ime/host` (dual `ime_winelib.dll`) or `/opt/ime/host64` (`ime_winelib_x64.dll`), preserving the relative `ime-host -> <payload>.dll` symlink. Verify network isolation, Wine and the dedicated prefix separately. Install the [stop helper](../src/ime-grpc-host-v2/scripts/ime-host-stop.py) separately from the bundle (it supports single-ELF bundles only and rejects legacy multi-file or mixed bundles). It needs Linux pidfds, Python 3.11+ and service-user access to the unit's process list, mappings, process roots and environment. Set `WINEPREFIX` in the unit, not only in a launcher.

```bash
# From the repository root, before installing the unit:
sudo install -D -o root -g root -m 0644 src/ime-grpc-host-v2/scripts/ime-host-stop.py /usr/local/libexec/ime-host-stop.py
```

```ini
# /etc/systemd/system/ime64.service
[Unit]
Description=Wine IME Service
After=network.target

[Service]
Type=simple
User=ime
Group=ime

# Wine environment
Environment="WINEPREFIX=/opt/ime/.wine64"
Environment="WINEDEBUG=-all"
Environment="WINELOADER=/opt/wine-staging/bin/wine"
Environment="DISPLAY="
Environment="XDG_RUNTIME_DIR=/run/ime"
Environment="XDG_CACHE_HOME=/run/ime/.cache"

# Application config
Environment="GRPC_BIND_ADDR=127.0.0.1:50056"
Environment="GRPC_IME_PATH=C:\\Windows\\system32\\SogouPY.ime"
Environment="PATH=/opt/wine-staging/bin:/usr/bin:/bin"
TimeoutStartSec=120
ExecStart=/opt/ime/host/ime-host
ExecStop=/usr/bin/python3 -I /usr/local/libexec/ime-host-stop.py /opt/ime/host

KillMode=control-group
TimeoutStopSec=20
SendSIGKILL=yes
Restart=on-failure
RestartSec=5

# Filesystem sandboxing
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
InaccessiblePaths=/mnt /media /run/user
ReadWritePaths=/opt/ime/.wine64
RuntimeDirectory=ime

# For WoW64 IMEs (32-bit PE32 via embedded memfd+mlock guest), raise memlock:
# LimitMEMLOCK=64M

[Install]
WantedBy=multi-user.target
```

Key design choices:
- **`DISPLAY=""`** — explicitly unset. The host uses `HWND_MESSAGE` windows; no display server needed at runtime.
- **`ProtectSystem=strict`** — the entire filesystem is read-only except `ReadWritePaths`.
- **`RuntimeDirectory=ime`** — creates `/run/ime` automatically for XDG runtime.
- **`LimitMEMLOCK`** — WoW64 single-ELF locks its embedded PE32 guest image in memory (`memfd_create` + `mlock`); ensure the unit's `LimitMEMLOCK` (e.g. `64M`) covers it when serving 32-bit IMEs.
- **Single-architecture bundles under relocated Wine** — if staging `host64/` (`BITS=64`) instead of the default dual `host/`, set `Environment="WINE_LIBDIR=/opt/wine-staging/lib/wine"`; for `host32/` (`BITS=32`), also set `LD_LIBRARY_PATH=/opt/wine-staging/lib/wine/x86_64-unix` and avoid `WINEARCH=win64`.

### Service Management

For an existing Winelib service, clear inherited stop commands with an empty `ExecStop=` before the new one in the drop-in. Use the actual bundle and prefix paths. Verify with `systemd-analyze verify ime64.service`, then reload the manager. Before a planned stop, check the running unit without sending a signal:

```bash
sudo -u ime env WINEPREFIX=/opt/ime/.wine64 /usr/bin/python3 -I \
  /usr/local/libexec/ime-host-stop.py /opt/ime/host \
  --check "$(systemctl show ime64.service -p ControlGroup --value)"
```

Confirm the reported PID owns the configured listeners. Do not replace the running bundle or change its paths before stopping. On normal stop, the helper signals only the verified owner via pidfd and waits for exit before systemd cleans up Wine. On failure or timeout systemd may still kill the group and lose unsaved learning. Verify the journal and user files after stop; session destruction is not a save guarantee. This hook does not protect against crashes or power loss.

```bash
sudo systemctl daemon-reload
sudo systemctl enable ime64.service
sudo systemctl start ime64.service

# Check status
sudo systemctl status ime64.service
sudo journalctl -u ime64.service -f   # Follow service output
```

---

## Logging

### ime-grpc-host-v2

Both the direct Winelib host and the standalone EXE / native test binary initialize `tracing` with `RUST_LOG` (`error`, `warn`, `info`, `debug`, `trace`; Winelib defaults to `ime_winelib=info` on stderr) and print the listener PID and startup errors to stderr. Direct Winelib RPC debug logs record session metadata and counts without logging typed text or candidates. Keep service logs private; Wine or EXE diagnostics may still include sensitive session details.

### rime-remote

Uses librime's built-in logging. Enable via Rime configuration or `RIME_LOG_DIR`/`RIME_LOG_LEVEL` environment variables.

---

## Running Tests

### Build without running an IME

From `src/ime-grpc-host-v2`, keep the default features. These commands do not execute the generated test binaries. Use `--frozen` instead of `--locked` when all dependencies are cached and downloads are not permitted.

```bash
cargo test --locked --no-run           # Linux; requires librime development files
cargo test-win32 --locked --no-run     # MinGW x86
cargo test-win64 --locked --no-run     # MinGW x64
```

### Live gRPC regressions

The Linux gRPC test clients require **an explicit `GRPC_SERVER_ADDR`**. Use a fresh test host, not a running user service. Confirm the endpoint, dictionary, network isolation and private prefix/desktop/clipboard first. Missing or blank addresses fail before connection. A supplied address is not checked for isolation. Use the matching engine's fixtures; these examples assume a Pinyin engine where `nihao ` commits `你好` and Chinese punctuation is enabled.

```bash
# Set test_uri to the verified isolated host's HTTP URI in this shell.
GRPC_SERVER_ADDR="${test_uri:?Set the test URI}" cargo test --locked --test test_grpc_punctuation -- --test-threads=1
GRPC_SERVER_ADDR="${test_uri:?Set the test URI}" cargo test --locked --test test_grpc_candidates -- --test-threads=1
```

Expect two punctuation regressions (conversion, repeated punctuation and editing without replay) and four shared candidate regressions on the matching fixture. `probe_punctuation_and_shift` is an ignored diagnostic, not an assertion. Run the ignored [Sogou multiline](TSF_SOGOU_1611.md#multiline-input), [WeType or Japanese conversion](TSF_WINE_COMPAT.md) test by exact name only on its designated host. Do not run all ignored tests together. Report the actual test count; zero tests is not a pass.

### Isolated lifecycle regressions

Run the [opt-in cases](../src/ime-grpc-host-v2/tests/lifecycle/mod.rs) one at a time. For an already isolated host, use the matching fixture only:

```bash
# Fresh QQ 6.6 x86 or Sogou 16.3 x64 IMM test host
GRPC_SERVER_ADDR="${test_uri:?}" cargo test --frozen --test test_grpc_candidates -- \
  --ignored --exact lifecycle::partial_selection_commits_the_whole_phrase_once
# Fresh Sogou 16.11 x64 UI-less TSF test host
GRPC_SERVER_ADDR="${test_uri:?}" cargo test --frozen --test test_grpc_candidates -- \
  --ignored --exact lifecycle::repeated_edits_keep_one_live_composition
```

The IMM case finds `你好` on the actual `nihaoshijie` page, requires no commit at that selection, then selects `世界` and expects `你好世界` exactly once. The TSF case inserts and removes the next letter 100 times at each of four prefixes, sends requested Backspace releases, reads the final composition 500 times and checks one `你好` commit. This checks input correctness, **not** a bound on input-related memory.

For the restart and resource test do **not** launch a host first. The [Linux runner](../src/ime-grpc-host-v2/tests/lifecycle/run.py) needs an inactive x64 Sogou 16.11 test prefix with `Z:` mapped to `/`, a trusted self-contained x64 Wine installation (local `bin`, `lib`, `share` and executable `bin/wine` and `bin/wineserver`), Python 3.9+ with pidfd support, a merged `/usr`, `ip`, `findmnt`, `localedef` with zh_CN sources, and bubblewrap with unprivileged user namespaces and `--tmp-overlay`. Run from `src/ime-grpc-host-v2` with frozen dependencies cached and the x64 build environment above:

```bash
make
cargo test --frozen --test test_grpc_candidates --no-run
# Use the exact Linux test executable printed by the previous command.
python3 -I tests/lifecycle/run.py --prefix "${test_prefix:?}" --wine-root "${WINELIB_WINE_ROOT:?}" \
  --client "${test_client:?}" --bundle "${CARGO_TARGET_DIR:-target}/host"  # or host64
# To test the fallback, run make exe and replace --bundle and its argument with:
# --exe "${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-gnu/release/ime-grpc-host-v2.exe"
```

The runner creates a temporary prefix overlay, private PID and network namespaces with only loopback, no user desktop and no ntsync device. It restarts its own mapped host with two open documents on the same private port. The old tokens must not read, modify, select, steal a commit from or close the replacement sessions. The new sessions must still deliver `你好` and `世界`. Only the Winelib launcher is expected to exit cleanly; explicit EXE rollback uses targeted TERM. Require `lifecycle: PASS`, not just an open port or a zero-test result.

At 200, 600 and 1,000 empty opens and closes the supervisor samples the mapped owner's memfds and private dirty KiB. From the 200-open baseline, an increase of 32 memfds or 64 MiB private dirty at either later point fails this fixture. These generous thresholds target the old one-memfd and roughly 1 MiB per activation regression; they do not certify a flat long-term footprint or measure all Wine processes.

### Direct Windows IMM test

Use a dedicated Wine test runner for the matching target; none is configured by the repository. Run one case per process because the DLL is cached. `IME_PATH` is required and must be a Windows path in the disposable test prefix. The example below assumes the x86 QQ Pinyin fixture and a separately configured, isolated runner.

```bash
IME_PATH='C:\windows\syswow64\QQPinyin.ime' cargo test-win32 --locked --test test_imm -- --exact test_basic_nihao_commit
```

`test_basic_nihao_commit` and `test_grpc_nihao_commit` check each key-down on the same type of Pinyin fixture. Both read the commit before the context without a delay. Letters must be accepted and leave nonempty preedit without committing; Space must be accepted, commit exactly `你好` and clear the preedit. A second read must be empty. The ignored `probe_*` cases preserve the historical extra raw key-up and delay for diagnosis only. Compare `probe_basic_nihao_commit` on a fresh copy of the same fixture to investigate release handling. The Windows version probe is also ignored and is not conversion evidence.

To verify [requested releases](GRPC_PROTOCOL.md#processkey), rebuild the client and the service (including the entire selected Winelib bundle). In a fresh isolated fixture with `GRPC_SERVER_ADDR` set as above, choose **one** matching test per process:

```bash
# Sogou 16.11 TSF
cargo test --locked --test test_grpc_punctuation -- --ignored --exact tsf_requests_the_real_backspace_release
# QQ or Sogou IMM
cargo test --locked --test test_grpc_punctuation -- --ignored --exact imm_does_not_request_a_second_release
```

Each types `ni` and taps Backspace three times. Only TSF should request releases after the first two presses. Both should reject the third press. The original down-only editing test still exercises a different sequence. A mixed-version client/server or Winelib/PE pair does not enable the new behavior.

### Direct Windows backend tests

The [blocking tests](../src/ime-grpc-host-v2/tests/test_windows_backend.rs) exercise all six operations without an RPC server or Tokio runtime. Use the same isolated runner and a fresh prefix overlay per invocation. `blocking_imm_sessions` also supports x64 Sogou 16.3 IMM. `blocking_tsf_sessions` expects the Sogou 16.11 x64 TIP, not an IMM DLL.

```bash
IME_PATH='C:\windows\syswow64\QQPinyin.ime' cargo test-win32 --locked --test test_windows_backend -- --ignored --exact blocking_imm_sessions
IME_PATH='C:\windows\system32\SogouTSF.ime' cargo test-win64 --locked --test test_windows_backend -- --ignored --exact blocking_tsf_sessions
```

Session A selects `你好` at index 0 after an out-of-range selection fails. Closing A and opening C must not disturb B's `shijie`. Space on B must produce `世界` once, with no text on C.

---

## Troubleshooting

| Problem | Cause | Fix |
|---|---|---|
| Server starts but no candidates returned | IME DLL not loaded or wrong path | Check `--ime-path` points to valid `.ime` file in Wine filesystem |
| `ImeProcessKey` always returns FALSE | IME not activated | Verify `ImeSelect(himc, true)` succeeds; for Sogou, check gate byte |
| Wine config dialog pops up on every launch | Missing `WINEDLLOVERRIDES` | Set `WINEDLLOVERRIDES="mscoree=d;mshtml=d"` |
| `CreateWindowExW` fails | No display | Check the backend and window mode. Use a private display if required. |
| gRPC connection refused | Server not running or wrong address | Verify `--bind` matches `backend_address` in schema |
| Deadlock on key press | Win32 calls from wrong thread | Check HWND ownership: IMM runs directly on the current-thread runtime; TSF uses a session STA. |
| Punctuation not converted | IME returns empty result for punctuation | Check IME settings and actual result/character messages. No punctuation table is applied. |
| Sogou returns wrong code path | PE version mismatch (byte_3554) | Verify engine and Wine versions against an isolated baseline. Do not patch shared Wine files. |
| 64-bit TRANSMSG parsing errors | Wrong struct size | Use platform-correct TRANSMSG (24 bytes on 64-bit, 12 on 32-bit) |
