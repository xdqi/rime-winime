# gRPC v2 Protocol Reference

> Complete API reference for the `rime.service.v2` gRPC protocol.

---

## Overview

The `rime.service.v2` protocol defines a stateful session-based API for remote input method processing. A client (rime-remote plugin) opens a session, sends key events, queries composition state and committed text, and eventually destroys the session. All RPCs are unary (request-response).

**Proto file:** `src/grpc-contract-v2/proto/rime_service.proto`
**Package:** `rime.service.v2`
**Default port:** `50051`

---

## Service Definition

```protobuf
service RimeService {
  rpc OpenSession(OpenSessionRequest) returns (OpenSessionResponse);
  rpc ProcessKey(ProcessKeyRequest) returns (ProcessKeyResponse);
  rpc GetContext(GetContextRequest) returns (GetContextResponse);
  rpc GetCommit(GetCommitRequest) returns (GetCommitResponse);
  rpc DestroySession(DestroySessionRequest) returns (DestroySessionResponse);
  rpc SelectCandidateOnCurrentPage(SelectCandidateRequest) returns (SelectCandidateResponse);
}
```

---

## RPC Methods

### OpenSession

Creates a new IME session on the server. Must be called before any other session-scoped RPC.

| Field | Type | Description |
|---|---|---|
| **Request** | | |
| `schema_id` | `string` | Rime schema ID (e.g., `"remote"`). Informational; the backend IME decides its own schema. |
| **Response** | | |
| `session_id` | `string` | Opaque session identifier. Used in all subsequent RPCs. |

**Server behavior:**
- The host chooses one backend at startup. `schema_id` is not used for routing.
- IMM creates a window and input context and calls `ImeSelect`. TSF assigns a session worker with its own STA and document. The first TSF worker is prewarmed.
- Pass back the exact string. Each serving instance scopes the increasing Windows IDs to a fresh namespace. All of its listeners share the namespace; a restart invalidates it. Bare decimal IDs from older hosts are not accepted. This is restart isolation, **not** access control.
- A foreign ID cannot read, mutate, select, consume or destroy a local session. Normally keys and selection return false, context is empty, commit is absent and destroy succeeds. Admission, validation and terminal errors still apply.

---

### ProcessKey

Sends a key event to the IME for processing.

| Field | Type | Description |
|---|---|---|
| **Request** | | |
| `session_id` | `string` | Session ID from `OpenSession`. |
| `key_event` | `KeyEvent` | Key event with keycode and modifier mask. |
| **Response** | | |
| `session_id` | `string` | Echo of the session ID. |
| `accepted` | `bool` | `true` if the IME consumed the key; `false` if the key should be passed through. |
| `request_release` | `bool` | Field 3. An accepted press requests one notification of its actual release. Absent means `false`. |
| `session_expired` | `bool` | Field 4. The host rejected the token before IME key dispatch. Absent means `false`. |

Trust expiry only on an OK response echoing the original ID with neither acceptance nor release requested. It is sufficient, not necessary, evidence of session loss. Never infer it from a declined key, empty context, transport failure or timeout. The plugin can open a new session and send an undispatched press once when there was no composition. With a lost composition it clears the snapshot and consumes the triggering press instead. No recovery on releases or selections. A failed replacement Open requires an explicit reopen; even a lost Open reply can leave a server allocation behind. Older hosts cannot signal expiry; older clients ignore the field. Explicitly reopen when rolling back to an older host.

Track a request only after an OK response matching the session and an accepted down. Repeated downs share one pending release per session and keysym. On the actual up, retire the request **before** sending `ProcessKey` with the original press modifiers plus the release bit. A later modifier must not turn the end of a plain press into a different shortcut. Do not synthesize, retry, forward an unmatched up or send one to another session.

This notification ends a held key, not a second edit: the plugin lets the frontend continue processing the up, without polling for another result. `TestKeyUp` can have an effect even if `accepted` is false. Currently only TSF requests this for accepted Backspace with modifier zero; IMM already sends window key-ups and native Rime does not opt in. Old clients ignore field 3 and old hosts omit it. Such pairs retain their previous behavior, including the known TSF Backspace limitation.

**Key event encoding:**
- `keycode` uses Rime/XKB keysym values (NOT Win32 VK codes)
  - Lowercase letters: `0x61`–`0x7a` (a–z)
  - Uppercase letters: `0x41`–`0x5a` (A–Z)
  - Digits: `0x30`–`0x39` (0–9)
  - Return: `0xff0d`
  - BackSpace: `0xff08`
  - Escape: `0xff1b`
  - Space: `0x20`
- `modifier` is a bitmask:
  - Shift: `1 << 0` (0x1)
  - Lock (Caps): `1 << 1` (0x2)
  - Control: `1 << 2` (0x4)
  - Alt: `1 << 3` (0x8)
  - Release flag: `1 << 30` (for key-up events)

**Server behavior:**
- Converts Rime keysym → Win32 VK (via `rime_to_vk`)
- IMM handles window messages and direct IME exports. TSF tests and dispatches keys via `ITfKeystrokeMgr` on the owning STA.
- `accepted` is not a commit indication. Poll `GetCommit` and `GetContext` separately.

---

### GetContext

Retrieves the current composition state and candidate list.

| Field | Type | Description |
|---|---|---|
| **Request** | | |
| `session_id` | `string` | Session ID. |
| **Response** | | |
| `session_id` | `string` | Echo. |
| `context` | `RimeContextProto` | Current composition and menu state. May be empty if no active composition. |

**Typical call pattern:** The plugin reads `GetCommit` then `GetContext` after a forwarded key, even after rejection or timeout.

---

### GetCommit

Consumes pending committed text for this session, if any.

| Field | Type | Description |
|---|---|---|
| **Request** | | |
| `session_id` | `string` | Session ID. |
| **Response** | | |
| `session_id` | `string` | Echo. |
| `commit_text` | `string` | The committed text (UTF-8). Empty if no commit. |
| `has_commit` | `bool` | `true` if this read returned a pending commit. |

**Server behavior:**
- Returns `pending_commit` from the session, then clears it
- Commit text is produced when: user selects a candidate, presses Space on a completed composition, or the IME auto-commits

---

### SelectCandidateOnCurrentPage

Selects a candidate by index on the current page.

| Field | Type | Description |
|---|---|---|
| **Request** | | |
| `session_id` | `string` | Session ID. |
| `index` | `int32` | 0-based candidate index on the current page. |
| **Response** | | |
| `success` | `bool` | `true` if selection succeeded. |

**Server behavior:**
- IMM32 checks the visible page, moves the native highlight and verifies the candidate list before confirming. Numeric keys are not universal selection keys.
- TSF verifies selection before `Finalize` when using the Behavior interface, or chooses native keyboard confirmation up front. It does not retry a failed Behavior operation with keys.
- A successful selection may commit text or advance a partial composition. For example, [Google Japanese Input under Wine](TSF_WINE_COMPAT.md) can close the list inside `SetSelection`. The UI-less host can acknowledge a verified choice even when the user clicked the existing highlight and preedit is unchanged.
- A dismissed list alone proves neither a selection nor a commit. `success=false` does not guarantee unchanged state: the host may have been unable to verify an edit.
- Read `GetCommit()` then `GetContext()` even after a declined or timed-out selection. Do not retry the selection, send an extra confirmation key or insert the display label as a substitute for committed text.

---

### DestroySession

Tears down an IME session and frees associated resources.

| Field | Type | Description |
|---|---|---|
| **Request** | | |
| `session_id` | `string` | Session ID. |
| **Response** | | |
| `success` | `bool` | The current server returns `true` after dispatch, even for an unknown ID. |

**Server behavior:**
- IMM deselects the IME and releases its context and window.
- TSF removes the worker and joins the STA after document cleanup.

---

## Message Types

### KeyEvent

```protobuf
message KeyEvent {
  uint32 keycode = 1;   // Rime/XKB keysym
  uint32 modifier = 2;  // Modifier bitmask
}
```

### CandidateProto

```protobuf
message CandidateProto {
  string text = 1;      // Candidate text (e.g., "你好")
  string comment = 2;   // Annotation (e.g., pinyin reading)
  double quality = 3;   // Ranking quality score
}
```

### MenuProto

```protobuf
message MenuProto {
  repeated CandidateProto candidates = 1;
  int32 page_size = 2;                    // Max candidates per page
  int32 page_no = 3;                      // Current page (0-based)
  bool is_last_page = 4;                  // No more pages after this
  int32 highlighted_candidate_index = 5;  // Zero-based index on this page
  int32 num_candidates = 6;               // Number of candidates in this snapshot
  string select_keys = 7;                 // Key labels for candidates (e.g., "12345")
}
```

IMM32 returns the visible page, not a concatenation of all pages. Some IMEs always report `dwPageStart=0`; the host then tracks observed page changes per session. A full page by itself does not prove that another page exists. In that case `is_last_page=false` means the end is not yet known. The stock Rime menu still uses its schema's page capacity, so configure it to accommodate the largest expected IME page.

### CompositionProto

```protobuf
message CompositionProto {
  int32 length = 1;      // Total composition length
  int32 cursor_pos = 2;  // Cursor position in preedit
  int32 sel_start = 3;   // Selection start
  int32 sel_end = 4;     // Selection end
  string preedit = 5;    // Preedit text shown to user (e.g., "ni hao")
}
```

### RimeContextProto

```protobuf
message RimeContextProto {
  CompositionProto composition = 1;   // Current preedit state
  MenuProto menu = 2;                 // Current candidate list
  string commit_text_preview = 3;     // Optional preview, not proof of a commit
}
```

---

## Typical Interaction Sequence

For a Pinyin engine with `你好` as the first candidate:

1. `OpenSession` returns a session ID. Use that ID on the same endpoint for every following call.
2. For each character in `nihao`, send `ProcessKey`, then `GetCommit` (normally empty) and `GetContext` (updated composition and visible menu).
3. Send `ProcessKey` for Space **or** `SelectCandidateOnCurrentPage` with index 0 for a click. Do not send both.
4. `GetCommit` returns `has_commit=true` and `commit_text="你好"` on a complete conversion. Refresh `GetContext`. A second commit read without new output is empty. If the engine only advanced a composition, continue with the new context.
5. `DestroySession` when done. The CLI parses `--session-timeout-sec` but there is no idle cleanup.

All RPCs are unary. The sequence is not a transaction and clearing a pending commit does not guarantee delivery after a lost response. See [architecture](ARCHITECTURE.md) for backend-specific ownership and cancellation.
