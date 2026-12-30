# Paired COM control

This standalone Rust application exercises the Win32 COM ABI from an ELF64
caller. It uses Wine's built-in TSF manager, not a vendor text service. The
package consists of the generated PE32 launcher, PE32 `winelib_bridge.dll` and
ELF64 `winelib_bridge.so`. It does not need a provider DLL, an application
snapshot ABI, a Windows Rust target or an i386 Linux userspace.

## Binding contract

In a `wow64_app()` system binding, select `CoCreateInstance` for the base
`IUnknown` ABI. Then select SDK interfaces, for example:

```rust
winelib_bindgen::builder()
    .filter("CoCreateInstance")
    .com_interface("msctf.h", "ITfThreadMgrEx", &["ActivateEx", "Deactivate", "Release"], false)
    .com_interface("msctf.h", "ITfThreadMgrEventSink", &[], true);
```

The method list selects **outbound** calls, including inherited slots. `true`
additionally requests the **entire inbound** vtable, not just the listed
methods. See [build.rs](build.rs) for the full selection. The generator reads
WinMD method signatures and uses the system projection for referenced records
and handles. The PE32 dispatcher calls the named SDK method. MinGW checks the
selected slot offsets and record layouts; Rust checks the guest layouts. This
is not a general WinMD projection: unsupported signatures (including by-value
records) are rejected. A successful build does not establish runtime support.

Calls are unsafe. Keep objects, vtables, data and four-byte output slots in
live PE32-addressable storage. Use static callback tokens for all vtable slots.
The caller provides valid interface pointers and is responsible for identity,
reference counts, apartment affinity, reentrancy and teardown. There is no
implicit ownership transfer or cross-apartment marshaling.

## Reproduce

From `src/ime-grpc-host-v2`, with the [Winelib prerequisites](../../../../docs/SETUP_AND_USAGE.md#1-build-the-linux-host) and matching Wine tools selected:

```sh
make prepare
probe=tests/tsf-probes/com/Cargo.toml
cargo fmt --manifest-path "$probe" --check
WINELIB_TARGET=wow64 cargo clippy --locked --manifest-path "$probe" --all-targets -- -D warnings
cargo build --manifest-path target/winelib-rs/Cargo.toml --frozen -p cargo-winelib --target-dir "${CARGO_TARGET_DIR:-target}/winelib-cli"
cli="${CARGO_TARGET_DIR:-target}/winelib-cli/debug/cargo-winelib"
"$cli" build --target wow64 --memory mixed --release --frozen --manifest-path "$probe"
```

The separate upstream MinGW test compiles a valid pair, then independently moves the inherited
`Deactivate` slot and the `TF_SELECTION.style` field. Both modified headers
must fail their own SDK assertion. Ordinary generator tests do not start Wine.

The default CLI sandbox uses tmpfs. For disk-only validation,
use `build` and a separate isolated runner: mount the generated
`winelib/wow64/release/com_probe/app/` directory read-only at `/app`, use a
fresh private disk-backed prefix, home, temporary and runtime directories,
and disable external networking and desktop access. Use only the matching
Wine installation, with no i386 Unix loader. Inside that sandbox, initialize
Wine, wait for its server, then run:

```sh
WINEDLLPATH=/app wine /app/i386-windows/com_probe.exe
wineserver -w
```

Check both exit codes, the final `COM PASS` line and the per-thread assertions.
Never use an existing prefix. Repeat with another disposable prefix.

## What the control measures

- [Manager and sinks](src/lib.rs): `ActivateEx`, inherited `Deactivate` and
  `Release`, plus two sink interfaces at different addresses with a shared
  `IUnknown` identity. Register each through the other interface. Alternate
  focus between two documents 32 times per STA, check old/new pointers and
  focus readback, then unregister. Verify no more sink events through focus
  changes, context push/pop and teardown. Check two joined workers and TLS
  cleanup in addition to the startup thread. The STAs run **serially**.
- [Read-only store](src/store.rs): four synchronous read sessions per STA.
  `RequestEditSession` calls `RequestLock`, which calls Wine's `OnLockGranted`.
  The nested `DoEditSession` calls Wine's `ITfContext::GetSelection`, which
  reads the Rust store. Check the returned range, selection style, unlocked
  rejection, disconnected status and final reference counts.
- **Direct PE32 controls**: call `BeginUIElement`, `UpdateUIElement` and
  `EndUIElement` on the secondary interface, and `ITextStoreACP::GetText` on
  the store. Verify the show flag, event order, UTF-16 fixture `你好`, guard
  words, run information and next ACP. These calls do not demonstrate UI
  events from a TIP, `ITfRange::GetText` or actual typed text.

On Debian 13.8 x86-64, Wine Staging 12.0-rc3, Rust 1.94.1 and i686 MinGW
GCC 14-win32, two fresh disk-backed runs of the cached release build each
completed 96 focus callbacks and 12 edit sessions. `GetActiveFlags` returned
`E_NOTIMPL` on every STA; the probe accepts that result or `S_OK` with zero
flags. No asynchronous locking, editing, simultaneous apartments, vendor IME,
RPC integration or native Windows behavior was tested.
