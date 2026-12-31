# Direct Linux IME host

Run `make prepare` from the parent directory before invoking Cargo, including for metadata and formatting. Follow the [build guide](../../../docs/SETUP_AND_USAGE.md#1-build-the-linux-host) for required inputs. The [preparation script](../scripts/prepare-winelib) uses an unmodified archive of winelib-rs `36e07c767151649586e023efa1e3d6cab438b1a0` (`v0.2.0`), including dual-target single-ELF packaging and upstream COM projections. It does not modify the checkout. Preserve the stamp and generated source together in the ignored host `target/winelib-rs` directory, independent of `CARGO_TARGET_DIR`. If inputs change, inspect and move the old directory aside. Do not mix CLI, bindings, runtime or bundle versions.

| Make target | Rust host / PE view | Bundle directory and files |
|---|---|---|
| `make` (`BITS=all`) | ELF64 / dual (`x86_64` native + WoW64 mixed, single-ELF) | `target/host/`: `ime_winelib.dll` and relative symlink `ime-host -> ime_winelib.dll` |
| `make BITS=64` | ELF64 / `x86_64` native (single-ELF) | `target/host64/`: `ime_winelib_x64.dll` and relative symlink `ime-host -> ime_winelib_x64.dll` |
| `make BITS=32` | ELF64 / `i386` via WoW64 mixed (single-ELF) | `target/host32/`: `ime_winelib_wow64.dll` and relative symlink `ime-host -> ime_winelib_wow64.dll` |

Each single-ELF image contains IMM, TSF and TIP support (`--tsf-wine-compat` remains native x64 only); legacy multi-file Winelib bundles are no longer supported. Preserve `ime-host` as a relative symlink to its `.dll` payload (never a hard link or a renamed file without `.dll`), because the Win64 runtime resolves its `.dll` basename via `/proc/self/exe`.

In the default `dual` build (`ime_winelib.dll`, zero `DT_NEEDED ntdll.so` and zero `RUNPATH`/`RPATH`), [launcher.rs](src/launcher.rs) and [registry_core.rs](src/registry_core.rs) run single-threaded in Rust before Wine loads: they select Win64 or WoW64 from explicit `--arch` / `GRPC_IME_ARCH`, target DLL PE headers (with `system32` -> `syswow64` fallback), or offline Wine `.reg` TIP views (`--tip-clsid`, `--tip-name`, or basename `--tip-dll`), fail closed on conflicts or ambiguity, derive `WINE_LIBDIR` from `WINE_LIBDIR`, `WINELOADER`, or `wine` on `PATH`, and set `WINEARCH=wow64` for WoW64 without altering `WINEPREFIX`. Single-architecture builds run directly without a wrapper: under a relocated Wine installation, `BITS=64` requires explicit `WINE_LIBDIR`, while `BITS=32` links `DT_NEEDED ntdll.so` with a build-time `RUNPATH` and requires `LD_LIBRARY_PATH=<wine_libdir>/x86_64-unix` (and avoiding inherited `WINEARCH=win64` on Wine 12). Both Win64 and WoW64 require a provisioned 64-bit / `WINEARCH=wow64` prefix; WoW64 also requires `/proc`, `memfd_create`, `MAP_32BIT` and sufficient `RLIMIT_MEMLOCK` for its embedded PE32 guest.

The PE32 bridge dispatches generated Win32 calls and COM slots, not project-specific IME commands. Native calls use the PE32+ ABI. Both ABIs are compiled from the same [TSF](src/tsf/mod.rs) and [IMM](src/imm/mod.rs) modules via `#[winelib::for_abi(win32, win64)]` and share [session ownership](src/engine.rs) and the Linux RPC path. No `ime_companion.dll`, v1 snapshots or `--serve DLL` argument. The old [snapshot control](../winelib-control/README.md) is an independent workspace. `make exe` builds a different, TCP-only host.

## Verification

From the parent directory after preparation, with locked dependencies cached:

```sh
for target in dual x86_64 wow64; do
  WINELIB_TARGET=$target cargo clippy --manifest-path winelib/Cargo.toml --frozen --all-targets -- -D warnings || exit 1
  WINELIB_TARGET=$target cargo test --manifest-path winelib/Cargo.toml --frozen --lib || exit 1
done
IME_TSF_CONTROLS=1 WINELIB_TARGET=dual cargo clippy --manifest-path winelib/Cargo.toml --frozen --all-targets -- -D warnings
IME_TSF_CONTROLS=1 WINELIB_TARGET=dual cargo test --manifest-path winelib/Cargo.toml --frozen --lib
python3 -I tests/test_ime_host_scripts.py -v
```

The unit tests exercise owned policy and transport, not live Win32 calls. For real input use an offline disposable prefix, a private desktop and clipboard, and an isolated listener. Check `ime-host` startup, the owner's mapped modules and IME width, candidate text, release requests, commits, session separation, TERM and private Wine server exit. Validate both registered activation and `--tip-dll` without registration. A missing DLL must fail before listening.

For [standalone TSF controls](src/tsf/controls.rs), build with `IME_TSF_CONTROLS=1 make` (or `BITS=64` / `BITS=32`). Run `ime-host --arch win64 --check-tsf` and `ime-host --arch wow64 --check-tsf` (omit `--arch` on single-arch `host64`/`host32` bundles) in an isolated headless 64-bit / `WINEARCH=wow64` Wine prefix and require both `TSF controls: PASS` and exit zero. This uses Wine COM, a real document manager, and scripted sinks and candidate lists, not a vendor TIP or RPC server. It checks asynchronous editing and cancellation, ACP and composition views, property values, selection range ownership, event order, preserved-key registration and removal, language-bar enumeration, the x64 system menu and native selection without keyboard replay. Keep the test bundles separate. Rebuild **without** `IME_TSF_CONTROLS` before real-IME tests or packaging. The [independent probes](../tests/tsf-probes/) are separate applications.

## Direct TSF scope

Select a TIP by `--tip-clsid` (optionally with an absolute Windows `--tip-dll` path for an unregistered TIP), by registry display name substring (`--tip-name` / `GRPC_TIP_NAME`), or by registered DLL filename (`--tip-dll SogouTSF.ime`). Basename `--tip-dll` resolves via registry and activates through COM (`CoCreateInstance`) rather than passing an unqualified filename to `LoadLibraryW`. Use `--tsf-ui-less` for the Sogou fixture. Use `--show-window` (`GRPC_SHOW_WINDOW`) only on a private virtual display to opt into visible IMM/TSF host windows; headless Wine TSF captures pastes without it. Diagnostic logging uses `tracing` controlled by `RUST_LOG` (default `ime_winelib=info`, written to stderr). Both targets share a UTF-16 document with native ACP and adapted TSF interfaces. The session STA pumps queued edits, routes document and profile events and hosts language-bar items without displaying them. Profile discovery is optional; the host does not install a language profile. For Sogou, Wine handles text-edit subscriptions. Local notifications for other clients provide a read cookie and selection status, not a full text/property update record.

[Selection](src/tsf/selection.rs) checks document focus and page identity. Where available, native behavior receives an absolute index and the host verifies the highlight before finalizing. Otherwise it uses verified keyboard navigation and Space. It does not retry by keyboard after a native call. WeType always uses the keyboard path.

[WeType and Google Japanese Input](../../../docs/TSF_WINE_COMPAT.md) require `--tsf-wine-compat` on the tested Wine build. This flag is independent of `--tsf-ui-less`. Only the native x64 bundle accepts it for the two documented CLSIDs. Keep WeType to one active session. Google selection can change preedit without committing. Its [selection handles](src/tsf/editor/selection.rs) disconnect from the document on close. The x64 control checks property access and late calls after editor destruction. Unreturned COM handles still consume memory.

Do not assume other factory adapters, arbitrary TIP reuse, language-bar sink notifications, embedded objects or experimental heap routing. Preserve IME-provided preedit spelling, including QQ syllable delimiters. This build does not convert existing prefixes or replace services.
