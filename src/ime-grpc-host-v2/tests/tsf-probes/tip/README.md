# Opt-in direct text service control

This is a single-STA, single-composition experiment for an explicitly provisioned
Sogou 16.11.0.6387 test fixture (PE32 or PE32+). No vendor material is included. Unlike the
[built-in control](../com/), this application loads an actual in-process text
service. It uses native Winelib or the generated WoW64 launcher and bridge,
not a separate application DLL, snapshot ABI, RPC server or client.

Both targets build this same project. The editor, layout subscriptions and
candidate checks are shared. [abi.rs](src/abi.rs) isolates the stored pointer,
window handle and UTF-16 buffer differences. The opt-in `com_projection`
uses WinMD interface identities, strong references and explicit single-output
getters for `GetCount`, `GetSelection` and `GetCurrentPage`. `com_typed`
projects key registration, key delivery, document creation and focus, active
flags, UI callbacks, candidate ownership and counted strings. The same
selection generates typed `Result` signatures in both directions. The page
index buffer, creation of a context with an edit cookie and other unselected
contracts remain raw.

Before activating a service on the host, [control.rs](src/control.rs) drives
separate Rust UI objects through the target ABI. It checks borrowed inputs,
explicit retention, exactly one returned reference, S_FALSE, E_POINTER,
invalid `Err(0)`, zeroing failed outputs, and successful vs failed in/out
writeback. Real Automation calls round-trip `[0x4f60, 0, 0x597d]`, an allocated
empty string and a null BSTR. These are **not** service labels. The separate
`stock` control bypasses these objects and the host.

The [manager](src/thread_mgr_wrap.rs) uses `#[winelib::implement]` for ITfThreadMgrEx,
ITfKeystrokeMgr, ITfSourceSingle, ITfSource and ITfCompartmentMgr. UI controls
add [ITfUIElementMgr](src/ui.rs) before publication. The text-only controls
must not expose it. These interfaces use generated static callbacks, a common
IUnknown and a single reference count. Before activation, check duplicate
rejection, querying the inherited thread manager and nulling a failed query's
output. After deactivation a retained secondary interface must outlive the
initial handle, return the canonical identity and trigger exactly one final
destruction. The document and range model still uses explicit reverse tables.

## Port from the Windows host

This fixture ports the active-document path of the IME host at `709ed4a`.
See [LICENSE-host](LICENSE-host). It has no build-time dependency on a separate
checkout. The following are ported code, not a claim that the entire host or
its original windows-rs module compiles unchanged:

- `win_tsf/thread_mgr_wrap.rs`: activation flags from the first successful
  `ActivateEx` when Wine reports `E_NOTIMPL`, foreground registration,
  native-first advice, active-context key routing, `SetFocus`, local UI sink
  cookie, element registry and snapshot enumerator. The four key routes share
  one macro. STA-local `Rc`, `Cell` and short `RefCell` borrows replace locks;
  no application borrow spans a call to the service. `IEnumTfUIElements::Clone`
  uses WinMD `Self`, resolved on the declaring interface. `Next` writes an
  array of target-sized slots and a fetched count, never host Rust owners.
- `win_tsf/ui_less.rs` and `session/keystroke.rs`: [activation guard](src/ui_less.rs),
  application sink, per-event [document focus check and dispatch](src/host.rs).
  Key input enters the proxy's real `ITfKeystrokeMgr` face, not a saved sink.
  A pre-context control must fall back to Wine and decline the key. Once focused,
  all tests and handled downs reach the registered service sink. The driver
  checks refusal for another document and after clearing focus. These are
  routing checks, not simulated keyboard events or a full Rime session.
- `win_tsf/tsf_candidates.rs` and `win_model.rs`: [enumerated candidate lookup](src/candidates.rs),
  canonical document identity, visible menu, [page policy and tests](src/menu.rs).
  `Candidate`, `Menu`, `PageState`, page bounds, padding removal and the three
  portable tests reuse the original code with visibility/import changes.
  This control rejects unreadable labels, unrecognized document errors and
  malformed page tables rather than using display fallbacks. The service's
  raw page stays zero after PageDown; observed page one comes from comparing
  two menus, not the service's `GetCurrentPage`.

The [independent registry control](src/control.rs) uses a different manager
before service activation. It registers two elements without a UI sink,
ends both, and verifies that an older enumerator and its clone retain their
snapshots with independent cursors. A three-slot read returns two references
and clears the unused slot. Both objects return to their initial counts.
No control element appears in a real service menu.

## Setup

Use the [Winelib prerequisites](../../../../docs/SETUP_AND_USAGE.md#1-build-the-linux-host) for each target. From `src/ime-grpc-host-v2`, with dependencies cached:

```sh
make prepare
probe=tests/tsf-probes/tip/Cargo.toml
cargo build --manifest-path target/winelib-rs/Cargo.toml --frozen -p cargo-winelib --target-dir "${CARGO_TARGET_DIR:-target}/winelib-cli"
# The portable policy tests do not enter Wine or load the service.
WINELIB_TARGET=x86_64 cargo test --frozen --manifest-path "$probe" --test menu
WINELIB_TARGET=wow64 cargo clippy --locked --manifest-path "$probe" --all-targets -- -D warnings
"${CARGO_TARGET_DIR:-target}/winelib-cli/debug/cargo-winelib" build --frozen --release \
    --target wow64 --memory mixed --manifest-path "$probe"
WINELIB_TARGET=x86_64 cargo clippy --locked --manifest-path "$probe" --all-targets -- -D warnings
"${CARGO_TARGET_DIR:-target}/winelib-cli/debug/cargo-winelib" build --frozen --release \
    --target x86_64 --memory native --manifest-path "$probe"
```

Use a trusted local installation and a fresh, offline sandbox for each run.
Do not use the default Wine prefix or a running service. The standard CLI `run`
sandbox does not stage this fixture. Use a private disk-backed prefix and home,
no desktop, no network egress, Wine's built-in msctf and imm32, and a read-only
mount of the matching generated application at `/app`:

| Target | Directory under the Cargo target | WINEARCH | Service under `C:\windows` | COM registry view |
| --- | --- | --- | --- | --- |
| WoW64 | `winelib/wow64/release/tip_probe/app/` | `wow64` | `syswow64\SogouTSF.ime` | 32-bit |
| native x64 | `winelib/release/tip_probe/app/` | `win64` | `system32\SogouTSF.ime` | 64-bit |

In the disposable prefix only, stage the installation with no second service
copy in the other system directory. Set the **32-bit** `HKLM\Software\SogouInput`
default installation directory and `Version` on both targets. Register the
in-process class `{E7EA138E-69F8-11D7-A6EA-00065B844310}` in the indicated COM
view using the absolute DLL path and `ThreadingModel=Apartment`. Do not enable
an additional system input profile. Verify the fixture digest before loading.

Only inside the matching sandbox with a private wineserver:

```sh
export WINELIB_TIP_CONTROL=isolated TIP_MODE=extended TIP_KEYS=nihao WINEDLLPATH=/app
case "$WINEARCH" in
    wow64) wine /app/i386-windows/tip_probe.exe ;;
    win64) /app/tip_probe.exe ;;
    *) exit 2 ;;
esac
rc=$?
wineserver -w || exit 1
exit "$rc"
```

The environment marker is an opt-in, **not** an isolation mechanism. Record the
application and server wait statuses separately. Each invocation accepts one
input (`nihao` or `shijie`); the default confirmation is Space. Do not reuse a
previous prefix.

## Controls and boundaries

- `stock`: Wine 12.0-rc3 negative control. The class can be created, but plain
  activation on Wine's manager fails. The Wine manager's key test declines the
  input and `KeyDown` reports `E_NOTIMPL`. Zero exit means the negative control
  matched, not that text was entered.
- `host`: let the TIP register its foreground key sink on a Rust thread manager.
  Test delivery using Wine's native context without an attached text store. Key
  consumption alone is not a commit.
- `editor`: supply a host document, synchronous context, ranges and composition.
  Compare each letter's preedit to the typed prefix, then require the expected
  `你好` or `世界` at Space and a matching `EndComposition`. Expected strings
  are assertions only; document contents come from the service's `SetText`.
- `plain-ui` and `extended`: add a single-element UI manager and a local
  context layout subscription. Use `Activate` or `ActivateEx(4)` respectively.
  Require a real Begin/Update/End cycle and read the service's candidate list
  after each letter. Compare the selected label with the commit at Space.
- `second`: send `2` instead of Space and compare the commit with row 1
  (zero-based). `next`: send PageDown before Space and require changed labels
  and a commit matching the new viewport. Both use extended activation.
- `native-layout`: negative UI control, identical to `extended` except that
  layout subscription requests go to Wine. A missing UI lifecycle returns 2
  after the text assertions, subscription checks and teardown.

The installed MinGW headers lack `ITfTextInputProcessorEx`, `ITfTextLayoutSink`
and `ITfCandidateListUIElement`. [tipex.h](tipex.h) supplements the WoW64 SDK
base tables. These additional offsets are checked against WinMD, not an
independent SDK definition. Native calls use the target-width Rust vtable
without that C header. `GetCount` occupies byte offset 72 on x64 and 36 on PE32.
[candidates.rs](src/candidates.rs) reads `list.GetString(index)` and decodes
1–4096 counted UTF-16 units. The owning `com::BSTR` uses `SysStringLen` and
calls `SysFreeString` on drop for non-null strings. Only uniform
single-space display padding is removed. `GetDocumentMgr` returns `E_NOTIMPL`
on this service. An unbound list is accepted only in this one-document,
one-element fixture. A returned document must match by `IUnknown` identity.

## Observations (2026-12-30)

Debian 13.8 x86-64, Wine Staging 12.0-rc3, Rust 1.94.1, i686 MinGW GCC
14-win32, cached release builds and fresh disk-backed prefixes. Both native
x64 with PE32+ and WoW64 with PE32 produced the following commits from the
same Rust source. The manager control queried a second interface at a distinct
address, retained it across a clone, checked canonical IUnknown identity,
rejected an unsupported IID and returned to one reference. Wine's context
rejected `ITfTextLayoutSink` with `E_NOTIMPL`; `native-layout` committed `你好`
but failed the UI check with six updates for ID `0xffffffff` and no Begin/End.
Accepting the layout sink locally was sufficient to get a real Begin, even
before sending layout notifications. The host notifies the retained listener
only after an outer edit with a text write releases its lock. It treats a
repeated End for the already released ID during teardown as a no-op.

| Input | Visible labels before confirmation | Commit |
| --- | --- | --- |
| `nihao` + Space | 你好, 你号, 拟好, 倪好, 倪浩 | 你好 |
| `shijie` + Space | 世界, 师姐, 世杰, 时节, 视界 | 世界 |
| `nihao` + `2` | 你好, 你号, 拟好, 倪好, 倪浩 | 你号 |
| `nihao` + PageDown + Space | 泥蒿, 泥嚎, 氼乚, 你, 尼 | 泥蒿 |

These labels are observations, not a fixed dictionary. `GetCurrentPage` and
`GetPageIndex` returned 0 and `[0]` even after PageDown. The list is a viewport,
not proof of the absolute page number or the last page. This is not a complete
editor: one composition, synchronous edits, no general property support,
preserved keys, simultaneous sessions, RPC or native Windows validation.
