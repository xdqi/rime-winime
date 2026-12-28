# General Windows IME host: process, prefix and module boundaries

## Goal and decision

Let Rime use different Windows IMEs through the same host implementation. **One host process loads one configured IME for its lifetime. Each IME has its own Wine prefix.** Multiple Rime sessions can use that process. A session is not a new installation, Wine prefix or host process.

For example, two applications using Sogou can open two sessions against endpoint A. A Rime schema for Google Japanese Input points to endpoint B, backed by another process and prefix. The two instances can use the same host executable if their architectures match. IME helper processes and per-session TSF objects do not change this boundary.

## Responsibilities and constraints

- **Deployment** selects the host binary, backend (IMM or TSF), IME DLL or TIP, dedicated writable `WINEPREFIX` and distinct reachable endpoint for each instance. Do not share a live prefix just because two IMEs have the same bitness. Scope installation, upgrades, shutdown and recovery to the intended instance. This is a deployment contract, not a claim that the host enforces prefix exclusivity.
- **Rime** selects the endpoint via `remote/backend_address`. Keep the [v2 contract](../../../src/grpc-contract-v2/proto/rime_service.proto): `OpenSession.schema_id` is not an engine selector. A session ID is meaningful only at its issuing host, within that host's lifetime.
- **The host** owns sessions for the selected engine. Preserve separate IMM contexts and the TSF model of one STA, TIP instance and document per session. Use public interfaces by default. Keep verified IME exceptions distinct from generic behavior and Wine compatibility; do not require a new backend per vendor.
- **Desktop and network isolation** are separate from prefix ownership. A prefix does not guarantee a private display, clipboard or network. For [TSF editor capture](2026-12-27-tsf-editor-capture-design.md), provide a private desktop and clipboard per instance. The desktop lock coordinates workers in one process only. Apply [IPv4 and IPv6 isolation](../../SETUP_AND_USAGE.md#network-isolation-iptables) before running Wine, including installation and updates. Restrict listener access separately.

## Rationale and alternatives

At baseline `cf6e6c6`, the [entry point](../../../src/ime-grpc-host-v2/src/main.rs) selects one backend at startup and [IMM](../../../src/ime-grpc-host-v2/src/win_imm/mod.rs) caches the DLL entry points process-wide. Keeping that boundary allows different bitness, independent restarts and separate Wine registration and settings without changing the protocol.

Loading multiple engines in one process would couple native failures and require routing and shared-state changes. Sharing a prefix between separate hosts would still couple registry changes and Wine shutdown. A process per session would repeat initialization and discard the existing session isolation model. None is needed for switching engines by Rime schema.

## One refactor, two execution paths

The in-place refactor and the Linux Winelib migration share one Windows implementation, one client contract and the same behavior baselines. Do not maintain a second copy of IMM or TSF in a new host. First extract responsibilities in place without changing the shipped entry points. Then expose the same operations to an opt-in Linux host and compare it with the existing executable. Preserve the old executable as a control and rollback path; replacing it is a separate release decision. The new RPC host needs Linux facilities, not deployment on native Windows.

| Boundary | Responsibility | Do not cross this boundary |
|---|---|---|
| Native Linux RPC | Run tonic on a Linux thread, validate requests, translate v2 data and submit owned work to a bounded queue. | Do not block the reactor in an IME call, enter Win32 from an arbitrary Tokio thread or allocate a second set of session IDs. |
| Winelib entry thread | Load a matching PE DLL, check its ABI, dispatch synchronous calls and complete replies. | No COM object, native window, borrowed response or allocator ownership on the RPC queue. |
| Windows Rust PE | Own engine state and session lifetimes. Keep IMM calls on the owner thread and TSF calls on each session's STA. | No gRPC server or Tokio runtime in the DLL. A synchronous export does not make the underlying TIP synchronous. |
| Rime client | Route by endpoint and maintain per-engine snapshots. Use the same six RPCs for both hosts. | Do not infer the backend from schema, vendor or the shape of a candidate. |

Use [xdqi/winelib-rs](https://github.com/xdqi/winelib-rs) for `cargo winelib`, target-specific Win32 imports and `#[winelib::callback]` on Windows-to-Linux callback definitions. Take the CLI and macro from the same verified upstream revision. Do not duplicate the i386 realignment trampoline in the host: a `stdcall` type alone does not align a Linux callback stack. The custom PE exports, snapshot layout, borrowed lifetimes and IME compatibility policy remain this project's responsibility. These are ownership boundaries, not a commitment to a package count or public ABI.

### Companion ABI and failure boundaries

- Use explicit calling conventions in both directions, version and layout checks before initialization, checked ID and length conversions, and scalar fields or borrowed pointer/length views. The callback must finish while the PE storage is valid. The receiver owns any retained data. No Rust collection, cross-allocator free, panic or exception may traverse the boundary. Reject a wrong architecture or ABI before dispatching a key.
- Test matching Linux and PE targets first. A 32-bit IME requires a 32-bit Windows caller. Running a PE executable under WoW64 is not proof that a 64-bit Winelib function can call a 32-bit export. Verify callback stack alignment and pointer layout independently of whether the DLL loads. Keep the old x86 path until a replacement passes its own fixture suite.
- Keep protobuf on the RPC side only. Prefer normal generated wire encoding unless a measured end-to-end gain justifies maintaining another encoder. Never replay a mutating call to resize an output buffer. A rejected local commit callback must leave the text recoverable under the owning session, without overwriting it with later input. This local transfer is not a network acknowledgment.
- Drop cancelled work before dispatch when safe. Once dispatched, the native owner must finish and release its resources even if the RPC waiter is gone. Define close, timeout and shutdown ordering before cutover. A shared address space does not isolate a DLL crash. Use process-level recovery, not an assumption that catching Rust panics keeps arbitrary native faults recoverable.

### Private companion v1: contract for stage 6b

This version is independent of gRPC v2. Use the same Rust declarations in both builds, `repr(C)` records passed by pointer and only matching i686 or x86_64 pairs. The convention is `stdcall` on i686, `win64` on x86_64. The Linux callback is defined with `#[winelib::callback]`; Win32 imports come from `winelib_bindgen` in the application build script. Use the CLI, generator and callback macro from the same upstream checkout. Reject any unknown export set, target width, version or layout before starting an engine. Load a trusted companion by explicit absolute path, not a search-path basename. A layout check does not make an arbitrary DLL or invalid address safe.

- `ime_abi_v1() -> u64` has no pointer arguments. Compare the packed signature before invoking other exports. From most to least significant byte: magic `0x49`, `0x4d`, version `1`, pointer width in bits, sizes of `Text`, `Candidate`, `Snapshot` and `Options`. Assert sizes, alignment and field offsets in both builds. Breaking field changes require a new version even when sizes match.
- `ime_start_v1(options: *const Options) -> i32`: one initialization on the Wine owner thread. `Options` contains `u32` backend (1 IMM, 2 TSF), `u32` flags (1 visible, 2 UI-less, 4 Wine compatibility, reject unknown bits), then four `Text` views for the IMM path, TIP CLSID, description and DLL. Null with length zero means absent; preserve an explicit empty string separately. Copy configuration before returning. Return 1 on success; a failed start never exposes a live backend. No callback may reenter the owner. Only this thread can dispatch or stop; finish the active job before shutdown and do not reinitialize an engine in the same process.
- `ime_call_v1(op: u32, id: u64, arg: u32, mask: u32, observe: Option<Observe>, cookie: *mut c_void) -> i64`. Open (1) returns a positive backend ID representable as `i64`; reject exhaustion rather than truncating. Key (2, keysym + mask) and selection (3, zero-based page index) return 1 or 0. Context (4) and commit (5) require an observer and cookie and return 1 only after acceptance. Close (6) and stop (7) return 1. Only open and stop take ID zero. Open failure returns `-2` without publishing a session. Unused scalar arguments must be zero and unused callback arguments null. Session operations reject zero, stale IDs and values outside `usize` without aliasing. Map only invalid sessions to the control responses: false key or selection, empty context, no commit or successful close. A disconnected STA is a terminal failure, not an invalid or empty session; the native owner must report it before the EXE's compatibility fallbacks.
- Errors: `-1` malformed call, `-2` lifecycle or initialization failure, `-3` terminal Rust failure, `-4` observer rejection, `-5` previous commit not accepted, `-6` wrong thread or reentrancy, `-7` invalid session. In particular, reject malformed CLSIDs before setup. Missing mandatory IMM exports or failed `ImeInquire` fail startup. A null HIMC or failed `ImeSelect(TRUE)` fails open without publishing an ID; destroy the new resources and restore the prior active context if it was deactivated.
- Catch unwinds at Rust boundaries. Signal a failing STA before handing the desktop permit to its next waiter. Recheck after acquiring it, including on close and stop: teardown runs native message pumps too. A terminal failure requires process recovery, not a second attempt to dispatch or tear down other sessions. Native faults are not Rust errors. No automatic replay.
- `Observe(cookie: *mut c_void, result: *const Snapshot) -> i32` is synchronous on the entry thread, never the STA. Only 1 accepts. Return 0 to reject the local transfer, or `-3` after catching a callback panic to terminate dispatch. `Text` is `*const u8, usize` in UTF-8 bytes. `Candidate` contains two `Text` views (text, comment) and `f64` quality with record alignment 8. `Snapshot` contains `Text` preedit, preview, commit and select keys, then `*const Candidate, usize` for visible candidates, `u32` presence flags (1 composition, 2 menu, 4 commit, 8 last page), then `i32` length, cursor, selection start/end, page size/number, highlight and candidate total. Preserve empty versus absent values. Validate counts, nonempty pointers, alignment, checked byte lengths and UTF-8 before retaining a copy. All views expire on return. Never signal acceptance before the receiver owns the result.
- A successful read calls the observer exactly once, including absence of a commit. A present empty string has the commit bit set and a non-null pointer. Reject either mismatch between that bit and the borrowed text; never acknowledge contradictory data as an empty read. Move any newly consumed commit into a separate delivery slot on the owning session before calling the observer. On rejection retain it byte for byte. Context collection may append later input to the native pending text, never to this slot. Retry the slot first on the next explicit read, prevent key/selection mutations while occupied and clear it only on acceptance or explicit teardown. Do not turn `commit_text_preview` into a receipt. Test repeated rejection, close, independent sessions and loss of the RPC reply separately.

## Module boundaries for the refactor

These are target responsibilities, not a description of changes already shipped. For the in-place steps keep the existing crates, binary names, CLI, schema keys and public module paths. Split by ownership of state and side effects, not by file length.

### 1. Host core and Windows key mapping

[The service](../../../src/ime-grpc-host-v2/src/server.rs) translates RPCs and serializes calls to the selected [RimeBackend](../../../src/ime-grpc-host-v2/src/backend/mod.rs). Keep the six methods across both paths. Preserve the existing current-thread runtime in the control executable; in the Linux path, that runtime serves RPC on its own thread rather than driving Windows APIs. Do not move session allocation, native handles or pending text into a second session registry. A successful selection may only advance the composition. `GetCommit` consumes pending text; a subsequent read without new input must not replay it. This is not a guarantee of delivery across a lost RPC response.

Use [win_keymap](../../../src/ime-grpc-host-v2/src/win_keymap.rs) for the three identical Windows operations: keysym translation, inferred Shift and key-message data. Re-export them at the old IMM path. Keep keyboard-state installation, key releases and dispatch local: TSF also marks the pressed key in its state array, while IMM translates the Rime mask into a different internal mask. Native Rime must not depend on Windows code.

### Blocking Windows operations

Keep the v2 adapter outside the Windows engine. [WindowsBackend](../../../src/ime-grpc-host-v2/src/win_backend.rs) accepts a borrowed key and returns owned, transport-independent [snapshots](../../../src/ime-grpc-host-v2/src/win_model.rs). It does not require a transferable backend or introduce a session table. IMM dispatch is synchronous on the caller thread. For TSF, a blocking caller uses `futures_executor::block_on` only to wait for the existing STA job. The control executable instead awaits that job directly, preserving cancellation while a TIP is busy. Do not turn the current-thread gRPC reactor into a blocking waiter.

Use a runtime-independent oneshot and a **fair** desktop mutex. A queued STA job owns the permit until completion, not the RPC awaiting it. A pending waiter must also have priority over a new idle `try_lock`. The ordinary `futures_util` mutex allowed an idle pump to overtake a woken waiter in a deterministic handoff test. Use `futures_intrusive` with fairness enabled rather than changing the idle pump, adding a runtime to the DLL or maintaining separate scheduling code for two hosts.

### 2. Native backend ownership

| Owner | Target responsibility | Boundary to preserve |
|---|---|---|
| [IMM adapter](../../../src/ime-grpc-host-v2/src/win_imm/mod.rs) and `session` | DLL lifetime, monotonically allocated session IDs, active context, HWND/HIMC and page state | Keep activation and teardown on the owning thread. Do not switch to the unused channel adapter. |
| IMM `messages`, `dispatch`, `selection` | Collect message batches, dispatch a key and confirm a page-local selection, respectively | Filter by session window. Within each batch prefer result text over character text; never deduplicate equal commits across batches. Preserve the IMM API, direct DDI and key-up order. |
| [TSF worker](../../../src/ime-grpc-host-v2/src/win_tsf/worker.rs), `apartment`, `profile` | Queue owned requests, control STA and TIP lifetime, apply language profiles and compartments | No COM pointers cross threads. The queued job owns the desktop permit even if its caller disappears. Keep document open/close and idle-pump exclusion. |
| [TSF session](../../../src/ime-grpc-host-v2/src/win_tsf/session.rs), [keystroke](../../../src/ime-grpc-host-v2/src/win_tsf/session/keystroke.rs), [selection](../../../src/ime-grpc-host-v2/src/win_tsf/session/selection.rs) | Own the document, pending text and page state; dispatch tested keys; confirm the native selection | Push the native context before adaptation. Release document interfaces before TIP deactivation and COM teardown. Keyboard selection uses the same dispatch as ordinary input. |
| [Text store](../../../src/ime-grpc-host-v2/src/win_tsf/text_store.rs) and its `editor` helper | Own UTF-16 text, composition and edit locks; isolate Win32 window operations | Keep the window lifetime tied to the store. Only a handled, tested key-down during composition may supply an EDIT fallback after composition ends. TextStore wins. No clipboard reads or late sampling. |

Keep IMM and TSF page tracking and confirmation separate. TSF translates visible indices to absolute UI element offsets and verifies selection before `Finalize`; it must not retry with keys after a failed Behavior operation. IMM can send Return after a consumed Space only under its existing unchanged-state check. A shared confirmation algorithm would lose those distinctions. Retain COM interface identities and forwarding code; moving interface families is optional, not a reason to change locking or generate new macros.

### 3. Compatibility decisions

Use a small private TSF `tip_policy` module for known profile defaults, thread input mode, startup grace and confirmation preferences. Resolve facts by CLSID; apply them at the existing call sites. The policy must not own COM objects, sleep, pump messages or dispatch keys. Unknown TIPs follow the normal interface path, not a vendor fallback.

Keep three independent decisions:

- Detect missing public capabilities where they are used. For example, [context adaptation](../../../src/ime-grpc-host-v2/src/win_tsf/host_context.rs) handles `E_NOINTERFACE`, not arbitrary COM failures.
- Preserve observed TIP differences. WeType selects keyboard confirmation up front and Google Japanese Input needs a specific thread conversion mode. Neither a known profile nor a selection preference enables Wine compatibility.
- Keep [Wine compatibility](../../TSF_WINE_COMPAT.md) explicit and restricted to supported TIPs and environments. Keep the WeType startup delay conditional on compatibility mode and separate from UI-less activation. No Wine changes, private key protocols or guessed commits.

### 4. Rime client and transport

The production plugin owns the [gRPC client](../../../src/rime-remote/src/client/grpc_client.cc). Retire the superseded `rime-grpc-proxy-v2` plugin and its dedicated ARIF tooling rather than maintaining a second build against the moved sources. The client was its only remaining production dependency. The old plugin remains in Git history; the [v2 wire contract](../../../src/grpc-contract-v2/proto/rime_service.proto) and host are still in use. Standalone and embedded builds generate their own protocol headers and retain their transport options.

Keep transport pooling and local-to-remote session lookup in the client. In [RemoteProcessor](../../../src/rime-remote/src/remote_processor.cc), separate schema parsing, backend snapshot conversion and Rime callbacks. Segmentor and translator read the per-engine snapshot, not the network. Preserve key and selection synchronization (`GetCommit` before `GetContext` even on an uncertain result), render reentrancy guards, external clear and ASCII switch behavior. Never retry a timed-out selection or commit its display label.

The target is per-schema display rules and deadlines, but changing their effective scope is a behavior fix. Today the first timeout for an address persists and later nonempty V-mode patterns can replace the shared pattern. Characterize this separately; a source move must preserve the legacy client's methods and shutdown semantics.

## Input behavior work, separate from source moves

The editing failure and the asynchronous first-frame case expose different assumptions. Do not assume a common root cause. A migration must first reproduce the control; changing behavior requires its own comparison against that control.

- **Real releases.** Treat press/release pairing as a session-scoped input lifecycle, independent of whether preedit is visible. The frontend observes physical events; the backend owns native dispatch. A per-key `forward_backspace_release` setting would leak backend details into each schema. Avoid both synthetic releases after every down (breaks repeats) and blanket forwarding into IMM (which already performs release work). Preserve modifier transitions and passthrough. The existing v2 modifier can carry a release, but a false test result may still have an effect. How to select, associate and retire pending pairs on focus changes, unmatched releases and RPC failure remains open. No new flag or wire field is assumed.
- **Readiness and cancellation.** Keep adaptive observation on the document's STA. Use actual text, composition and UI events; restore conservative handling after late changes, lack of synchronous evidence or idle. Neither the first edit nor a nonempty menu guarantees a final snapshot. An empty first frame is not proof of native idle, and a failed read is not an empty frame. Test external clear while output is pending and prevent a stale refresh from crossing a key, session or schema change. Choose thresholds and any refresh mechanism from paired results, not from the prototype constants. No unconditional removal of the existing wait in a refactor.
- **Selection.** A Japanese selection can change preedit without finalizing it. Compare keyboard, candidate click, subsequent Return, and cancellation separately. Never replay a selection, synthesize commit text or silently append Return to make a test pass.

## Acceptance for a future refactor

- Start two different real IMEs on distinct endpoints in disposable, isolated prefixes. Switch between their Rime schemas and confirm each engine's own expected conversion. Interleave compositions and verify no cross-instance commit, even when session IDs coincide.
- Restart one instance while the other has an active composition. The unaffected instance must retain its composition and commit it exactly once. Do not assume automatic reconnection to the restarted instance.
- Within one instance, retain the applicable [candidate and interleaved-session regressions](../../../src/ime-grpc-host-v2/tests/test_grpc_candidates.rs). Separate host session ownership from engine capability: WeType 3.0.5.10 is currently a single-active-composition case, not evidence of parallel composition support. Where editor capture applies, preserve multiline text, focus ownership and cancellation behavior. Report host-level and Rime end-to-end results separately.
- Build the production plugin from just the plugin and v2 contract, including symlinked and copied plugin layouts. Compare RPC order, late selection replies and session teardown against the pre-move production plugin. Test transport and shutdown on the actual target separately.

## Scope and open items

See the [staged plan](../plans/2026-12-28-general-ime-host.md) for checks and handoff. This records a design decision, not a deployment or validation result. Service packaging, endpoint allocation and migration of existing installations are deferred. Idle expiry, reconnection, per-schema client settings and RPC error semantics require separate behavior decisions. No existing prefix needs to be moved or modified to record this decision.
