# WoW64 snapshot experiment

This branch captures a fixture program, not a replacement for the normal Linux bundles. Use the same-bitness build on `main` for deployment. Do not use `make` on this branch to package a host. No existing prefix or service is required or should be reused.

From the host directory with the matching `cargo-winelib` CLI (9d73a7b), a private absolute `CARGO_TARGET_DIR`, matching Wine Staging 12.0-rc3 tools and cached dependencies:

```sh
cargo build --frozen --release --target i686-pc-windows-gnu --manifest-path companion/Cargo.toml
cargo winelib build --frozen --release --target wow64 --manifest-path winelib/Cargo.toml \
    --dll "${CARGO_TARGET_DIR:?}/i686-pc-windows-gnu/release/ime_companion.dll"
cargo test --frozen --manifest-path winelib/Cargo.toml
```

Only run with trusted PE32 fixtures inside an isolated, disk-backed `WINEARCH=wow64` prefix, private clipboard, no display or external routes and no i386 Unix Wine libraries. Mount the generated `app` directory read-only at `/app`, set `WINEDLLPATH=/app` and use `wine /app/i386-windows/ime_winelib.exe --serve 'Z:\app\i386-windows\ime_companion.dll'` with matching IME arguments. The path and v1 signature are fixture assertions; the heap exports are optional. `LAB_PROBE` must be unset for RPC. Only for matching test images, `LAB_PROBE=qq` and `LAB_PROBE=sg` run the QQ 6.6 IMM and Sogou 16.11 TSF probes; `LAB_PROBE=multiline` adds the x86-specific Sogou phrase. The probe assumes that the prefix contains only the preverified sample. The launcher uses `panic=abort`.

For the optional [heap-routing trial](../../../docs/SETUP_AND_USAGE.md#experimental-winelib-heap-routing), supply the trusted `MIMALLOC_SRC` and add `--features heap-routing` to the PE build before packaging. Use `--ime-heap off` and `--ime-heap 40` in separate RPC runs with the same DLL. Compare the `started` and `drained` counters; the delta is process-wide, not a live allocation count. `auto` stays native. The direct fixture probe bypasses RPC startup and does not prepare the heap.

The PE32 callback lends a snapshot to the original Wine thread. Validate guest extents before widening addresses, copy directly to the owned model and acknowledge only after the copy. Do not pass an ELF64 pointer through the guest cookie, retry a failed dispatch, or let any view escape. The 4,096-row guard and fixed startup arena are experiment limits.

Baseline `ede93f5`, Debian 13.8 x86_64, Rust 1.94.1, MinGW-w64 GCC 14-win32, frozen release builds with cached inputs, no ntsync. Both PE32 fixtures passed librime 1.13.1 selection, Space and Backspace continuation. The direct probes retained rejected commits across sessions. The stock x86 Sogou headless multiline test returned an empty commit with both decoders; a separate EDIT focus control delivered the full 73 bytes. No sustained memory, other Wine version or heap-routing qualification.
