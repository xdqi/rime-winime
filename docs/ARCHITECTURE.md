# System architecture

`rime-winime` connects a native Rime frontend to a Windows input method. The [Rime plugin](../src/rime-remote/) owns the frontend integration. A separate [Rust host](../src/ime-grpc-host-v2/winelib/src/host.rs) runs the IME under Wine. They communicate using the six unary RPCs in [rime.service.v2](../src/grpc-contract-v2/proto/rime_service.proto).

## Deployment and backend selection

Run **one configured IME per host process**, with a dedicated writable Wine prefix per IME. For example, a Pinyin schema and a Japanese schema can set different `remote/backend_address` values. Each host selects its engine once at startup. `OpenSession.schema_id` does not select a DLL, TIP or process. Multiple frontend engines can have separate sessions on one host.

| Build and option | Backend | State per session |
|---|---|---|
| Windows engine, `--ime-type imm` (default) | [ImmRimeAdapter](../src/ime-grpc-host-v2/src/win_imm/mod.rs) | Window, input context (HIMC), page tracking and pending text |
| Windows engine, `--ime-type tsf` | [TsfRimeAdapter](../src/ime-grpc-host-v2/src/win_tsf/worker.rs) | A single-threaded COM apartment (STA), text input processor (TIP), document, text store, EDIT, candidates and pending text |
| Default Linux Winelib | ELF64 v2 service with direct Win32 bindings | A Wine worker, private HIMC or TSF document, and owned results per session. |
| Standalone native Linux test binary | [NativeRimeBackend](../src/ime-grpc-host-v2/src/backend/native.rs) | A native librime session; attempts to select `luna_pinyin`. Candidate selection RPC returns false. This does not exercise Windows IMEs. |

Select the Windows view by IME width, not frontend width. Both Linux packages are ELF64; the x86 package uses WoW64 mixed memory. The default listener is `127.0.0.1:50051`. The C++ client uses insecure gRPC over TCP unless built with the optional Weasel Hyper-V transport and given a `hvsock:` address. The Winelib host [accepts VSOCK directly](../src/ime-grpc-host-v2/winelib/src/transport.rs): the same tonic service handles each HTTP/2 stream without a proxy or intermediate TCP connection. Multiple explicit listeners share one queue and the same IME sessions. A VSOCK CID is not peer authentication.

The host does not provision or enforce isolation. Separate prefixes do not guarantee private displays, clipboards or network policies. Restrict access to each listener and apply [outbound isolation](SETUP_AND_USAGE.md#network-isolation-iptables) before installation. For editor capture, also isolate the desktop and clipboard.

## Frontend and session lifetime

[RemoteProcessor](../src/rime-remote/src/remote_processor.cc) reads the [schema](../src/rime-remote/remote.schema.yaml) through [ReadRemoteConfig](../src/rime-remote/src/remote_config.cc), opens or reuses a session and registers [RemoteSharedState](../src/rime-remote/src/shared_state.h) by `Engine*`. The plugin's [GrpcImeClientV2](../src/rime-remote/src/client/grpc_client.cc) maps local engine keys to remote session IDs per endpoint. [MakeRemoteContext](../src/rime-remote/src/remote_context.cc) copies the backend response into an engine-owned snapshot; the segmentor and translator need neither the protobuf nor the client.

RPCs are synchronous. The first client for an address sets the deadline for each call (200 ms fallback; the example schema specifies 1000 ms). The V-mode regex is also on that client: another schema using the same address can replace it. The rendered composition and menu are per engine.

The processor disconnects notifiers, unregisters the state and destroys its session on teardown. Module finalization calls `ShutdownAll` while gRPC is still available. The client destructor avoids RPCs during DLL unload. The fallback EXE parses `--session-timeout-sec` but does not expire idle sessions. A lost client can leave resources allocated. Treat IDs as opaque and local to the issuing host's lifetime. Both services use the same [wire ID codec](../src/ime-grpc-host-v2/src/session_id.rs), with a fresh namespace per service. A TCP channel-state poll after 250 ms idle (1 ms budget, capped at the RPC deadline) lets synchronous gRPC++ notice an idle disconnect. Only [explicit expiry](GRPC_PROTOCOL.md#processkey) proves no dispatch and allows the plugin to reopen without a schema switch. This does not restore a lost composition or recover ambiguous RPCs.

## Input and output

1. `ascii_composer` precedes the remote processor. The processor checks mode changes before filtering modifier-only events, ASCII input and unmatched releases. An accepted down can request one [real release](GRPC_PROTOCOL.md#processkey). The processor tracks that request per session and keysym, not by endpoint or visible preedit. The up is a notification only: no second edit, local consumption or retry. For example, `commit_code` keeps the locally committed preedit and cancels the backend rather than committing twice. An external clear also cancels and drains the remote composition.
2. A forwarded key goes through `ProcessKey` with a Rime/XKB keysym and modifier mask. Clicking a Rime candidate instead reaches `OnSelect`, which passes its visible-page index to `SelectCandidateOnCurrentPage`. A typed digit is still a key, not a selection RPC.
3. Presses and selections poll **`GetCommit` then `GetContext`**, even on rejection or timeout. Release notifications do not poll. A request may already have reached the engine. Do not retry a selection or insert its display label. `GetCommit` consumes pending text, not the highlighted candidate. A second read with no new result is empty; this does not guarantee delivery after a lost response.
4. The plugin commits returned text through Rime and caches a `RemoteContext`. For ordinary keys it returns `kNoop` if the key was not accepted and the preedit did not change. Rendering guards prevent a local clear during refresh from cancelling the IME. The segmentor tags the input `remote`; the translator reads a stable candidate snapshot without making RPCs.

## Thread model and native behavior

[The fallback EXE server](../src/ime-grpc-host-v2/src/server.rs) runs on Tokio's current-thread runtime. Each RPC holds the backend mutex while awaiting one [RimeBackend](../src/ime-grpc-host-v2/src/backend/mod.rs) method. This does not lock a whole sequence of RPCs or stop native work when an RPC is cancelled.

The [Windows RPC adapter](../src/ime-grpc-host-v2/src/backend/windows.rs) translates between generated v2 messages and [owned Windows values](../src/ime-grpc-host-v2/src/win_model.rs). [WindowsBackend](../src/ime-grpc-host-v2/src/win_backend.rs) provides six blocking operations for an owner thread. IMM executes directly. For TSF the executable awaits the STA replies instead of blocking the reactor; a synchronous caller waits for those same jobs without a Tokio runtime. Neither path creates a second session table.

### Direct Linux Winelib host

The [entry point](../src/ime-grpc-host-v2/winelib/src/lib.rs) uses [generated bindings](../src/ime-grpc-host-v2/winelib/build.rs) for both targets. The PE32+ view calls COM through its native ABI. The PE32 view uses the generated i386 launcher and dispatch bridge with guest-width pointer slots and guest-addressable storage. No project-specific PE service, private snapshots or v1 DLL contract are involved. The old [companion control](../src/ime-grpc-host-v2/winelib-control/README.md) remains a separate experiment.

```text
v2 clients → Linux pthread: tonic + current-thread Tokio, validation and v2 conversion
           → bounded FIFO → Wine entry thread → selected Wine worker → IMM or TSF
           ← owned replies; local receipts for new sessions and nonempty commits
```

The [engine](../src/ime-grpc-host-v2/winelib/src/engine.rs) opens a real worker before listening and assigns opaque session IDs to at most 32 active documents. Handles and interface owners stay on that worker. An idle STA may dispatch sent messages, but not queued timers during another worker's desktop operation. Direct [IMM](../src/ime-grpc-host-v2/winelib/src/imm/mod.rs) uses a message-only window, per-session HIMC and public DDI exports. Direct [TSF](../src/ime-grpc-host-v2/winelib/src/tsf/mod.rs) uses the selected class factory or a registered TIP. It shares the EXE's key map, menu tracking and UI-less wait policy.

The native Wine context receives an [ACP text store](../src/ime-grpc-host-v2/winelib/src/tsf/editor/store.rs) and composition owner. The TIP-facing context, ACP ranges, composition views and properties use the same UTF-16 document. Native locks and edit cookies grant different permissions. A [bounded FIFO](../src/ime-grpc-host-v2/winelib/src/tsf/editor/store/grants.rs) defers asynchronous requests to the document STA. Outstanding grants prevent commit collection. Closing cancels queued work; only a clean headless UI-less Sogou worker may remain parked. No old document, pending output or token is assigned to a new client.

The [manager](../src/ime-grpc-host-v2/winelib/src/tsf/thread_mgr_wrap.rs) tracks document, focus and profile events and keeps a headless language bar. The [profile adapter](../src/ime-grpc-host-v2/winelib/src/tsf/profile.rs) uses registered profiles when available and initializes keyboard compartments without replacing existing shared values. Sogou text-edit subscriptions go to Wine rather than receiving synthetic end-edit notifications. As in the Windows host, recycled Sogou workers skip the extra proxy document-focus callback but retain native, thread and key-sink focus notifications.

For [WeType and Google Japanese Input](TSF_WINE_COMPAT.md), `--tsf-wine-compat` enables the [native x64 adapter](../src/ime-grpc-host-v2/winelib/src/tsf/factories.rs). It shares [binding lifetime](../src/ime-grpc-host-v2/src/win_tsf/wine_compat/imports.rs) with the EXE, not COM objects across workers. The active STA supplies a language bar with a [system menu](../src/ime-grpc-host-v2/winelib/src/tsf/langbar/system_menu.rs). Profile discovery does not activate a second TIP in this mode. The first WeType worker pumps for two seconds before listen. Google uses Wine's preserved-key registrations and text-edit source; the host sets thread conversion and open state after focus. For this Japanese profile, a [selection handle](../src/ime-grpc-host-v2/winelib/src/tsf/editor/selection.rs) exposes an independent COM identity backed by a mutable anchor on the document STA. Closing disconnects the handle without consuming the caller's references. Unreturned handles still occupy memory but no longer keep the editor alive. Other outstanding objects retain the existing deferred-release protection.

[Selection](../src/ime-grpc-host-v2/winelib/src/tsf/selection.rs) translates the visible index into an absolute index for `ITfCandidateListUIElementBehavior`. It checks focus, list identity, page and highlight before `Finalize`. A self-closing list requires a write in the same composition and a stable retained choice. Without the interface, or for the WeType exception, the host verifies keyboard navigation and confirms with Space. It never retries by keyboard after changing the list. In headless Wine a focused session's EDIT can receive the result of a composing key or selection. Document text takes precedence.

The [Linux service](../src/ime-grpc-host-v2/winelib/src/service.rs) and EXE share [v2 model conversions](../src/ime-grpc-host-v2/src/win_rpc.rs), not a registry of session IDs. The [queue](../src/ime-grpc-host-v2/winelib/src/queue.rs) admits up to 16 waiting calls in addition to one active call, across all sessions. Admission does not wait for capacity. An abandoned queued read, key, selection or open is skipped; an admitted destroy stays ordered. A dispatched operation finishes on its owner. Open waits for a local receipt from the RPC handler. If the handler disappears before taking the ID, even after the channel send succeeds, the owner closes the unpublished session. This does not recover a lost network reply.

On SIGTERM the [reactor](../src/ime-grpc-host-v2/winelib/src/reactor.rs) stops admission and closes its listener. The [owner](../src/ime-grpc-host-v2/winelib/src/host.rs) drains the FIFO, joins the reactor and joins the remaining Wine workers. After native drain, local RPC bodies and pending writes have two seconds to flush. An idle peer need not answer an HTTP/2 shutdown PING. This limit does not interrupt native calls or guarantee remote receipt.

If the RPC handler drops a nonempty commit before local receipt, the FIFO owner retains the exact result separately from later native output. A new key or selection for that session is blocked until a new read accepts the text or the session is closed. This is not an acknowledgment from a remote client. Native faults still affect the whole process.

### Windows EXE: IMM

The executable calls the adapter directly, not through `channel_adapter.rs`. The DLL entry points are cached process-wide. Each [session](../src/ime-grpc-host-v2/src/win_imm/session.rs) normally uses a message-only window; `--show-window` opts into a top-level window with an EDIT target when available. The adapter switches the active context and filters queued messages by session window.

[Key dispatch](../src/ime-grpc-host-v2/src/win_imm/dispatch.rs) maps keysyms and modifiers. `dispatch_vk` sends the window message, runs the IMM translation path, pumps messages, then calls the IME's direct `ImeProcessKey` and, if consumed, `ImeToAsciiEx`. A key-down also sends a window key-up. Within a batch, result text takes precedence over character messages. The adapter does not synthesize Chinese punctuation. Context and commit reads can harvest more messages.

Candidate confirmation verifies the native highlight and visible list before Space. Return is only used for a consumed Space that left the composition and menu unchanged. A partial selection can succeed without final text.

### Windows EXE: TSF

The [worker](../src/ime-grpc-host-v2/src/win_tsf/worker.rs) prewarms the first STA and limits open sessions to 32. Only owned requests and results cross the queue. The owning thread creates and tears down the document and TIP, pumps messages and handles keys. On a clean close the UI-less Sogou policy may park a worker without its document until the next open. Retained workers count toward the high-water mark rather than accumulating per request. Other profiles still tear down the TIP. Per-session COM objects do not guarantee that an external engine supports parallel compositions: see the [WeType and Google Japanese Input limits](TSF_WINE_COMPAT.md).

[TIP policy](../src/ime-grpc-host-v2/src/win_tsf/tip_policy.rs) separates known profile defaults, thread input mode, startup grace and confirmation preferences from native calls. Recognizing a TIP does not enable Wine compatibility. Unknown TIPs follow the standard interface path.

The host [tests keys](../src/ime-grpc-host-v2/src/win_tsf/session/keystroke.rs) through `ITfKeystrokeMgr`. [Candidate snapshots](../src/ime-grpc-host-v2/src/win_tsf/tsf_candidates.rs) translate page-local indices into absolute offsets. Where supported, the host [sets and verifies selection](../src/ime-grpc-host-v2/src/win_tsf/session/selection.rs) before `Finalize`. Otherwise it can choose keyboard navigation up front, including for WeType. It does not retry a failed Behavior operation with keys.

Some TIPs end their list during `SetSelection`. In a UI-less session the host can acknowledge that choice without `Finalize` when a synchronous write preserves the active composition, the sole matching UI registration ends without replacement, and the retained object still confirms the full pagination, visible choices and absolute index through the usual wait. This includes a rewrite of the current highlight. A failed refresh, an unverified viewport or a dismissal alone is insufficient. Only native committed output enters `GetCommit`.

For `--tsf-ui-less`, the EXE and companion share a [per-document readiness policy](../src/ime-grpc-host-v2/src/win_tsf/readiness.rs). Only accepted, unmodified `a`–`z` downs with a synchronous text write and changed nonempty composition can shorten the post-key wait. The first handled down, a gap of at least two seconds or a late revision requires 15 ms. Otherwise eligible letters wait 2 ms, then omit the sleep after 24 clean letter observations. The STA always pumps messages. New activity in the first pump or hitting its 256-message limit restores the full wait. These durations are not response deadlines. Activation, confirmation, selection, key-up and non-UI-less behavior retain their previous handling.

Missing synchronous evidence holds just that document at 15 ms. A later edit might belong to the previous key. After a subsequent composition end, restart cold only on inactive, empty text with no pending commit and an empty thread manager UI registry. Check both at context reads and before the next down because external cancellation need not read context. This does not add a refresh mechanism or make invisible pending input cancellable.

[TextStore](../src/ime-grpc-host-v2/src/win_tsf/text_store.rs) output is authoritative. Some TIPs paste into the [focused EDIT](../src/ime-grpc-host-v2/src/win_tsf/text_store/editor.rs) instead. The host prepares that editor before a tested key-down during composition and accepts only text from that handled key after composition ends. It never reads the clipboard directly. See [headless and visible editor requirements](TSF_SOGOU_1611.md#multiline-input).

The process-wide desktop permit travels with a queued job even when its RPC waiter is cancelled. A fair handoff prevents idle pumps from overtaking an already waiting job. Document creation and destruction also pump messages and need exclusion. While another job holds the permit, idle STAs service synchronous sends without dispatching queued timers that could restore the clipboard mid-paste. This lock does not protect other processes.
