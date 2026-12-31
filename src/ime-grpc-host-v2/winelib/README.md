# Direct Linux IME host

Run `make prepare` from the parent directory before invoking Cargo, including for metadata and formatting. Follow the [build guide](../../../docs/SETUP_AND_USAGE.md#1-build-the-linux-host) for required inputs. The [preparation script](../scripts/prepare-winelib) uses an unmodified archive of winelib-rs `67f970ff8c7ccde6b18594d9066dd3fea90fdd4c`, including upstream COM projections. It does not modify the checkout. Preserve the stamp and generated source together in the ignored host `target/winelib-rs` directory, independent of `CARGO_TARGET_DIR`. If inputs change, inspect and move the old directory aside. Do not mix CLI, bindings, runtime or launcher versions.

| Make target | Rust host / PE view | Required files beside `ime-host` |
|---|---|---|
| `make` | ELF64 / x86_64 native | `ime_winelib.exe` script and `ime_winelib.exe.so` |
| `make BITS=32` | ELF64 / i386 via WoW64 mixed | `i386-windows/ime_winelib.exe`, `i386-windows/winelib_bridge.dll`, `x86_64-unix/winelib_bridge.so` and `.winelib-files` |

The PE32 bridge dispatches generated Win32 calls and COM slots, not project-specific IME commands. Native calls use the PE32+ ABI. Both share [TSF](src/tsf/mod.rs), [IMM](src/imm/mod.rs), [session ownership](src/engine.rs) and the Linux RPC path. No `ime_companion.dll`, v1 snapshots or `--serve DLL` argument. The old [snapshot control](../winelib-control/README.md) is an independent workspace. `make exe` builds a different, TCP-only host.

## Verification

From the parent directory after preparation, with locked dependencies cached:

```sh
for target in x86_64 wow64; do
  WINELIB_TARGET=$target cargo clippy --manifest-path winelib/Cargo.toml --frozen --all-targets -- -D warnings || exit 1
  WINELIB_TARGET=$target cargo test --manifest-path winelib/Cargo.toml --frozen --lib || exit 1
done
```

The unit tests exercise owned policy and transport, not live Win32 calls. For real input use an offline disposable prefix, a private desktop and clipboard, and an isolated listener. Check `ime-host` startup, the owner's mapped modules and IME width, candidate text, release requests, commits, session separation, TERM and private Wine server exit. Validate both registered activation and `--tip-dll` without registration. A missing DLL must fail before listening.

For [standalone TSF controls](src/tsf/controls.rs), build with `IME_TSF_CONTROLS=1 make` or `IME_TSF_CONTROLS=1 make BITS=32`. Run the resulting `ime-host --check-tsf` in an isolated headless Wine prefix and require both `TSF controls: PASS` and exit zero. This uses Wine COM, a real document manager, and scripted sinks and candidate lists, not a vendor TIP or RPC server. It checks asynchronous editing and cancellation, ACP and composition views, property values, selection range ownership, event order, preserved-key registration and removal, language-bar enumeration, the x64 system menu and native selection without keyboard replay. Keep the test bundles separate. Rebuild **without** `IME_TSF_CONTROLS` before real-IME tests or packaging. The [independent probes](../tests/tsf-probes/) are separate applications.

## Direct TSF scope

Use a CLSID and optionally an absolute Windows DLL path. Use `--tsf-ui-less` for the Sogou fixture. Both targets share a UTF-16 document with native ACP and adapted TSF interfaces. The session STA pumps queued edits, routes document and profile events and hosts language-bar items without displaying them. Profile discovery is optional; the host does not install a language profile. For Sogou, Wine handles text-edit subscriptions. Local notifications for other clients provide a read cookie and selection status, not a full text/property update record.

[Selection](src/tsf/selection.rs) checks document focus and page identity. Where available, native behavior receives an absolute index and the host verifies the highlight before finalizing. Otherwise it uses verified keyboard navigation and Space. It does not retry by keyboard after a native call. WeType always uses the keyboard path.

[WeType and Google Japanese Input](../../../docs/TSF_WINE_COMPAT.md) require `--tsf-wine-compat` on the tested Wine build. This flag is independent of `--tsf-ui-less`. Only the native x64 bundle accepts it for the two documented CLSIDs. Keep WeType to one active session. Google selection can change preedit without committing. Its [selection handles](src/tsf/editor/selection.rs) disconnect from the document on close. The x64 control checks property access and late calls after editor destruction. Unreturned COM handles still consume memory.

Do not assume TIP name discovery, other factory adapters, arbitrary TIP reuse, visible UI, language-bar sink notifications, embedded objects or experimental heap routing. Preserve IME-provided preedit spelling, including QQ syllable delimiters. This build does not convert existing prefixes or replace services.
