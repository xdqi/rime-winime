# rime-winime: current implementation

Read [CONTRIBUTING](../CONTRIBUTING.md) before changes. This is a source map for the current code, not a migration plan or evidence of runtime validation. See [architecture](ARCHITECTURE.md) for ownership and [setup](SETUP_AND_USAGE.md) for commands.

## Entry points

| Concern | Current source and behavior |
|---|---|
| Rime | [rime-remote](../src/rime-remote/src/remote_module.cc) registers `remote_processor`, `remote_segmentor` and `remote_translator`. [Schema](../src/rime-remote/remote.schema.yaml) settings live under `remote` and `ascii_composer`. |
| Client | [rime-remote](../src/rime-remote/CMakeLists.txt) builds its own [gRPC client](../src/rime-remote/src/client/grpc_client.cc) and generates bindings from the v2 contract. TCP by default, optional Weasel Hyper-V transport. The [Winelib listeners](../src/ime-grpc-host-v2/winelib/src/transport.rs) terminate gRPC directly over TCP and/or VSOCK. No guest relay or socket activation. |
| Contract | [rime.service.v2](../src/grpc-contract-v2/proto/rime_service.proto) is authoritative. Rust [build.rs](../src/ime-grpc-host-v2/build.rs) and CMake generate bindings. Rebuild and verify both ends for any protocol change. |
| Host | [main.rs](../src/ime-grpc-host-v2/src/main.rs) selects one backend at startup. [server.rs](../src/ime-grpc-host-v2/src/server.rs) serializes individual RPCs over a mutable [RimeBackend](../src/ime-grpc-host-v2/src/backend/mod.rs). No schema-based routing. |
| Windows operations | The [RPC adapter](../src/ime-grpc-host-v2/src/backend/windows.rs) converts [owned input and context](../src/ime-grpc-host-v2/src/win_model.rs) to and from v2. [WindowsBackend](../src/ime-grpc-host-v2/src/win_backend.rs) blocks on the owner thread. The EXE calls IMM directly and awaits the same TSF jobs asynchronously. |
| Opt-in Winelib | [Entry point](../src/ime-grpc-host-v2/winelib/src/lib.rs): `--probe` runs without a listener; `--serve` starts the [Linux v2 service](../src/ime-grpc-host-v2/winelib/src/service.rs) on its own pthread. A [bounded FIFO](../src/ime-grpc-host-v2/winelib/src/queue.rs) sends owned jobs to the Wine entry thread. Only that thread calls the [PE DLL](../src/ime-grpc-host-v2/src/companion.rs) via its [private v1 ABI](../src/ime-grpc-host-v2/companion/abi/src/lib.rs). Rejected local commits stay with their sessions until accepted or closed. No network acknowledgment or automatic replay. |
| Windows IMEs | Use the matching Windows binary under Wine. IMM is the default, TSF is selected with `--ime-type tsf`. One IME per host, dedicated prefix and endpoint per IME, multiple session IDs per host. |
| Native Linux | [NativeRimeBackend](../src/ime-grpc-host-v2/src/backend/native.rs) links librime, uses fixed data paths and selects `luna_pinyin` on open. It cannot confirm candidates by RPC. A Linux gRPC test client can instead target a real Windows host under Wine. |

## Follow a key

- [RemoteProcessor](../src/rime-remote/src/remote_processor.cc) filters ASCII mode, unmatched releases and modifier-only events. `request_release` on an accepted press asks for one real up on the same session, using the press modifiers. Only TSF opts in for plain Backspace. The PE reports this via optional `ime_key_v1`; a missing export falls back to the boolean Key call. An up lost to another window is not synthesized. This notification adds one `ProcessKey` without extra reads or retries. A forwarded press calls `ProcessKey`; Rime selection notification calls `SelectCandidateOnCurrentPage` with a zero-based visible-page index. Both paths read `GetCommit` **before** `GetContext`, even after an uncertain result. Do not retry a selection or locally commit a candidate label.
- [ReadRemoteConfig](../src/rime-remote/src/remote_config.cc) reads schema settings. The client is pooled per address: the first timeout persists and a later nonempty V-mode regex replaces the shared pattern.
- [MakeRemoteContext](../src/rime-remote/src/remote_context.cc) copies the response into a per-engine [snapshot](../src/rime-remote/src/shared_state.h). The regex supplies missing selection hints only. The segmentor and translator do not issue RPCs.
- `GetCommit` drains pending output. `GetContext` is not a receipt for committed text. Selection can advance an unfinished composition. A hidden menu, an accepted key or a successful selection does not guarantee a commit. Keep repeated identical commits distinct.
- Destroy sessions explicitly. The host parses `--session-timeout-sec` but does not implement expiry. Client finalization calls `ShutdownAll`; keep blocking calls out of DLL destruction.

## IMM

[ImmRimeAdapter](../src/ime-grpc-host-v2/src/win_imm/mod.rs) runs directly on the current-thread runtime. `channel_adapter.rs` is not on the executable path. [DLL entry points](../src/ime-grpc-host-v2/src/win_imm/imm_ops.rs) are cached once per process. [WinImmSession](../src/ime-grpc-host-v2/src/win_imm/session.rs) owns the HWND, HIMC, page state and pending text. Preserve window-filtered pumping, context activation and the existing release sequence.

IMM and TSF share [keysym translation, Shift inference and key-message flags](../src/ime-grpc-host-v2/src/win_keymap.rs). The [IMM module](../src/ime-grpc-host-v2/src/win_imm/vk_map.rs) re-exports these functions. Each backend still installs its own keyboard state and handles releases.

[Key dispatch](../src/ime-grpc-host-v2/src/win_imm/dispatch.rs) runs both the Win32 IMM path and direct IME exports. For each [message batch](../src/ime-grpc-host-v2/src/win_imm/messages.rs), `PumpResult::commit` prefers nonempty result text to character messages. Append each batch independently, even for equal text. Never synthesize commits from window text or a local punctuation map. [Candidate selection](../src/ime-grpc-host-v2/src/win_imm/selection.rs) verifies highlight movement before confirmation. Do not substitute a numeric key for a page-local selection.

## TSF

- [Registry](../src/ime-grpc-host-v2/src/win_tsf/registry.rs) resolves the TIP. [Activation](../src/ime-grpc-host-v2/src/win_tsf/tip_loader.rs), [thread manager proxy](../src/ime-grpc-host-v2/src/win_tsf/thread_mgr_wrap.rs) and [context adaptation](../src/ime-grpc-host-v2/src/win_tsf/host_context.rs) supply the host interfaces. `--tsf-ui-less` and `--tsf-wine-compat` are separate options.
- [Workers](../src/ime-grpc-host-v2/src/win_tsf/worker.rs) own one STA, TIP and document per session, up to 32 sessions. Keep the desktop permit with the job across RPC cancellation. Preserve document open/close exclusion and idle synchronous message handling. These are process-local protections.
- The [apartment](../src/ime-grpc-host-v2/src/win_tsf/apartment.rs) initializes COM and activates the TIP. [Profile helpers](../src/ime-grpc-host-v2/src/win_tsf/profile.rs) apply language profiles and compartment values. Push the native context before adapting it. Drop document interfaces before TIP deactivation and keep the COM guard last.
- The [session](../src/ime-grpc-host-v2/src/win_tsf/session.rs) owns the document and pending text. [Keystrokes](../src/ime-grpc-host-v2/src/win_tsf/session/keystroke.rs) check focus before dispatch. [Selection](../src/ime-grpc-host-v2/src/win_tsf/session/selection.rs) uses [page snapshots](../src/ime-grpc-host-v2/src/win_tsf/tsf_candidates.rs) and must not retry a failed Behavior operation with keys. When `SetSelection` itself closes a UI-less list, an edit in the same active composition, verified removal and retained page/index evidence can establish success without a commit or `Finalize`.
- [Readiness](../src/ime-grpc-host-v2/src/win_tsf/readiness.rs) is per UI-less document. Only accepted plain lowercase letters with synchronous composing edits can shorten the wait. Always pump messages. Missing evidence holds the full wait until a later native end and empty state; check recovery before the next down as well as on context reads. Neither a timer nor an empty frame proves cancellation.
- [TextStore](../src/ime-grpc-host-v2/src/win_tsf/text_store.rs) wins over the [EDIT fallback](../src/ime-grpc-host-v2/src/win_tsf/text_store/editor.rs). Only capture actual text in the confirming session during the handled key, never ambient clipboard data. Preserve CRLF.
- [TIP policy](../src/ime-grpc-host-v2/src/win_tsf/tip_policy.rs) supplies profile defaults, thread mode, first-worker grace and confirmation preferences. It does not activate Wine compatibility, own native interfaces or dispatch input.
- [Sogou 16.11](TSF_SOGOU_1611.md) and its [offline runtime](TSF_SOGOU_1611_SLIM.md) use x64 TSF. [WeType and Google Japanese Input](TSF_WINE_COMPAT.md) have separate compatibility requirements. WeType's external engine is not reliable for simultaneous compositions. Japanese conversion can replace the preedit without committing it.

## Build and verification boundaries

Keep the default Cargo features for the host binary, including TSF. Match IME bitness: `i686-pc-windows-gnu` for QQ Pinyin 6.6 or Sogou 10.5b IMM; `x86_64-pc-windows-gnu` for Sogou 16.3 IMM or the documented TSF fixtures. The frontend does not need to match this bitness.

See [test commands](SETUP_AND_USAGE.md#running-tests). Windows test builds with `--no-run` are compile checks only. The live gRPC tests require an explicit `GRPC_SERVER_ADDR`; the separate demo client and TSF probe use fixed loopback port 50051. Never use a production endpoint or prefix for regressions. Verify [IPv4 and IPv6 isolation](SETUP_AND_USAGE.md#network-isolation-iptables) before Wine startup and isolate the desktop and clipboard independently of the prefix. Report native checks, Wine IME behavior and frontend delivery separately.
