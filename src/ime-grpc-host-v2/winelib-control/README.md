# WoW64 snapshot experiment

This directory preserves the v1 companion control. It is not part of the [direct Linux bundle](../winelib/README.md). Use a different target directory: packaging the two crates into the same application directory would overwrite the other experiment. No existing prefix or service is required or should be reused.

From the host directory with a clean `WINELIB_RS` checkout, a private absolute `CARGO_TARGET_DIR`, matching Wine Staging 12.0-rc3 tools on `PATH` and cached dependencies:

```sh
test "$(git -C "${WINELIB_RS:?}" rev-parse HEAD)" = 3ee89b8769841dacbe11856492a63cfd6d653f52 || exit 1
cargo build --frozen --manifest-path "$WINELIB_RS/Cargo.toml" -p cargo-winelib --target-dir "${CARGO_TARGET_DIR:?}/cli"
export WINELIB_WINE_ROOT=/opt/wine-staging
cargo build --frozen --release --target i686-pc-windows-gnu --manifest-path companion/Cargo.toml
"$CARGO_TARGET_DIR/cli/debug/cargo-winelib" build --frozen --release --target wow64 --memory mixed --manifest-path winelib-control/Cargo.toml \
    --dll "${CARGO_TARGET_DIR:?}/i686-pc-windows-gnu/release/ime_companion.dll"
(cd winelib-control && cargo test --frozen && cargo clippy --frozen --all-targets -- -D warnings)
```

Rebuild the launcher, PE dispatcher and ELF bridge together. Keep the entire `winelib/wow64/release/ime_winelib/app` directory under the target directory intact. An older application pair is not compatible with v3. Cache **all** locked dependencies with `cargo fetch --locked` for each manifest before a frozen build if necessary. The packager uses Cargo metadata for all targets.

Plain Cargo reads [the local default](.cargo/config.toml) only when invoked from this crate or below. From the host directory use `WINELIB_TARGET=wow64 cargo test --frozen --manifest-path winelib-control/Cargo.toml`. The feature alone does not select the ABI. Linux tests use a generated layout-only projection with PE32 width checks, not Wine address limits or a live callback trampoline.

Only run with trusted PE32 fixtures inside an isolated, disk-backed `WINEARCH=wow64` prefix, private clipboard, no display or external routes and no i386 Unix Wine libraries. Mount the generated `app` directory read-only at `/app`, set `WINEDLLPATH=/app` and use `wine /app/i386-windows/ime_winelib.exe --serve 'Z:\app\i386-windows\ime_companion.dll'` with matching IME arguments. The path and v1 signature are fixture assertions; the heap exports are optional. `LAB_PROBE` must be unset for RPC. Only for matching test images, `LAB_PROBE=qq` and `LAB_PROBE=sg` run the QQ 6.6 IMM and Sogou 16.11 TSF probes; `LAB_PROBE=multiline` adds the x86-specific Sogou phrase. The probe assumes that the prefix contains only the preverified sample. The launcher uses `panic=abort`.

For the optional [heap-routing trial](../../../docs/SETUP_AND_USAGE.md#experimental-winelib-heap-routing), supply the trusted `MIMALLOC_SRC` and add `--features heap-routing` to the PE build before packaging. Use `--ime-heap off` and `--ime-heap 40` in separate RPC runs with the same DLL. Compare the `started` and `drained` counters; the delta is process-wide, not a live allocation count. `auto` stays native. The direct fixture probe bypasses RPC startup and does not prepare the heap.

In `mixed` mode the caller explicitly allocates low storage for the argument count, startup data and an opaque callback cookie. This is independent of `--ime-heap`. The static callback borrows a thread-local receiver only during the synchronous PE call. `ConstPtr32::try_with_ref` and `try_with_slice` bound each borrow, including nested text and candidate arrays. The provider must keep those allocations valid; numeric checks alone do not establish readability. Copy directly to the owned model and acknowledge only after the copy. The 4,096-row guard is an experiment limit.

The v3 binding returns PE results directly and aborts on unrecoverable bridge faults. Never replay a failed dispatch. Startup storage is owned, with no separate arena release result. Bind only after successful startup and join the RPC thread before STOP. Never call STOP after failed startup or a terminal dispatch. See the [fixture design](../../../docs/superpowers/specs/2026-12-28-general-ime-host-design.md#wow64-fixture-experiment-2026-12-30).

## v3 mixed fixture results (2026-12-30)

Tested `709ed4a` plus the working-tree migration to `3ee89b8` on Debian 13.8 x86_64 KVM, Linux 7.3.8+deb13-amd64, Rust 1.94.1, MinGW-w64 GCC 14-win32, Clang 19.1.7 and Wine Staging 12.0-rc3 without ntsync. Frozen release builds used cached dependencies. The ELF64 host passed strict Clippy and 28 Linux tests including the opt-in kernel VSOCK loopback. Both PE32 companion variants passed strict Clippy.

- QQ 6.6.6304.400 IMM and Sogou 16.11.0.6387 TSF retained rejected commits in the direct probe. With both stock and routing-enabled DLLs, librime 1.13.1 delivered `你好`, `世界`, `你好` for selection, Space and Backspace continuation.
- The 11 routing runs compared `off` and `40` on both basic inputs, QQ partial selection, Sogou 400 edit cycles plus 500 stable reads and the separate multiline control, plus Sogou `auto`. Only `40` routed allocations; no allocation fallbacks were observed. These are process-wide counters, not latency or memory savings.
- The headless `banben2` two-session test **still failed** on both the non-routing DLL and the routing-enabled DLL with `--ime-heap off`: empty instead of 73 bytes. Only the separate `dfbf0a0` EDIT focus control passed the RPC comparison and delivered the full x86 phrase with two CRLFs through librime at both cutoffs.
- A separately rebuilt companion without `ime_key_v1` passed the QQ probe via the legacy call. Bad arguments, missing heap support and test-only PE providers with a wrong signature or missing required export failed before listening. A separate provider verified UTF-8, absent and present-empty fields, returned `TERMINAL` from START and saw no follow-up dispatch. This does not simulate a v3 bridge fault or qualify `low31`/`low32`.

## Separate companion-free controls (2026-12-30)

These two disposable probes used the same environment as the v3 fixture, not the RPC host above. Both retained Winelib's generated PE32 launcher and bridge. Neither linked the project's ABI crate or staged its companion DLL.

- With unmodified `3ee89b8`, a direct PE32 QQ IMM probe in two fresh prefixes read `ni'hao` and `shi'jie`, first candidates `你好` and `世界`, and the matching Space commits. This was a single session, not a librime or RPC run.
- A separate experimental generator based on `3ee89b8` used WinMD signatures and MinGW slot checks to call Wine's built-in TSF thread manager and receive `ITfThreadMgrEventSink` callbacks. Two runs each exercised 32 focus changes on each of three sequential STAs, unregistration and two worker joins. This did not load a vendor TIP. The original generator lacks these interface projections, and the experiment rejects inherited `ITfThreadMgrEx` and record-dependent `ITextStoreACP`.

See the [companion-free feasibility gate](../../../docs/superpowers/specs/2026-12-28-general-ime-host-design.md#companion-free-feasibility-gate-2026-12-30). No companion-free backend is enabled in this host.

## Earlier arena-based fixture results (2026-12-30)

Tested `709ed4a` plus the `1a64366` adaptation on Debian 13.8 x86_64 KVM, Rust 1.94.1, MinGW-w64 GCC 14-win32, Clang 19.1.7, Wine Staging 12.0-rc3 without ntsync. Frozen release builds used cached inputs. Linux passed 27 tests and strict Clippy. In a separate instrumented copy, replacing a successful arena release result with an error after real companion startup exercised the no-bind, join and single-STOP path. This did not induce a Wine release failure.

QQ 6.6.6304.400 IMM and Sogou 16.11.0.6387 TSF passed librime 1.13.1 selection, Space and Backspace continuation (`你好`, `世界`, `你好`) with and without heap support. The direct probes retained rejected commits across sessions. The 11 routing runs covered `off`/`40` on both basic inputs, QQ partial selection, Sogou 400 edit cycles plus 500 stable reads and the separate multiline control, plus Sogou `auto`. Only `40` routed allocations; no attempted diversions fell back. This does not establish latency, memory savings or long-run stability.

The earlier experiment based on `ede93f5` reproduced an empty headless `banben2` commit with both the widening and direct decoders. On the new build the stock x86 Sogou TSF path still returned `""` instead of the expected 73 bytes. Only the separate `dfbf0a0` EDIT focus control passed the two-session RPC check. Its librime runs delivered the exact PE32 phrase, including two CRLFs and the `23:17:58` build time, with both `off` and `40`. This control is not part of the default companion.
