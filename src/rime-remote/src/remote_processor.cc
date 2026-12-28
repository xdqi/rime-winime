// Include gRPC before Rime so glog defines LOG after Abseil on macOS.
#include "client/grpc_client.h"

#include "remote_processor.h"
#include "remote_context.h"
#include <rime/context.h>
#include <rime/engine.h>
#include <rime/key_event.h>
#include <rime/schema.h>

namespace rime {

// Modifier-only keycodes (XK_Shift_L through XK_Hyper_R).
static bool IsModifierOnlyKey(int keycode) {
  return (keycode >= 0xFFE1 && keycode <= 0xFFEE);
}

RemoteProcessor::RemoteProcessor(const Ticket& ticket)
    : Processor(ticket),
      state_(New<RemoteSharedState>()),
      config_(ReadRemoteConfig(engine_->schema()->config())) {
  // Pooling remains per address: only a nonempty pattern replaces the shared one.
  state_->client = GrpcImeClientV2::GetOrCreate(config_.backend_address,
                                              config_.rpc_timeout_ms);
  if (state_->client && !config_.v_mode_preedit_regex.empty()) {
    state_->client->SetVModeRegex(config_.v_mode_preedit_regex);
  }

  // Open gRPC session (skip if already opened for this engine, e.g. after
  // ApplySchema re-creates components).
  state_->session_id = reinterpret_cast<uintptr_t>(engine_);
  if (state_->client && !state_->client->HasSession(state_->session_id)) {
    if (state_->client->OpenSession(state_->session_id, config_.backend_schema_id)) {
      state_->grpc_session_open = true;
      LOG(INFO) << "[remote] opened gRPC session for engine " << state_->session_id
                << " schema=" << config_.backend_schema_id;
    }
  } else if (state_->client) {
    state_->grpc_session_open = true;
    LOG(INFO) << "[remote] reusing existing gRPC session for engine " << state_->session_id;
  }

  // Register shared state so Segmentor/Translator can find it.
  RemoteStateRegistry::instance().Register(engine_, state_);

  Context* ctx = engine_->context();
  select_connection_ = ctx->select_notifier().connect(
      [this](Context* ctx) { OnSelect(ctx); });
  update_connection_ = ctx->update_notifier().connect(
      [this](Context* ctx) { OnUpdate(ctx); });
  // ascii_composer can intercept both the switch and subsequent events. Do
  // not carry a pending up across a round trip through ASCII mode.
  option_connection_ = ctx->option_update_notifier().connect(
      [this](Context* ctx, const std::string& name) {
        if (name == "ascii_mode" && ctx->get_option(name))
          pending_releases_.Clear();
      });
  ascii_was_on_ = ctx->get_option("ascii_mode");
}

RemoteProcessor::~RemoteProcessor() {
  select_connection_.disconnect();
  update_connection_.disconnect();
  option_connection_.disconnect();
  RemoteStateRegistry::instance().Unregister(engine_);
  if (state_->grpc_session_open && state_->client) {
    state_->client->DestroySession(state_->session_id);
    state_->grpc_session_open = false;
  }
}

ProcessResult RemoteProcessor::ProcessKeyEvent(const KeyEvent& key_event) {
  if (!state_->grpc_session_open || !state_->client)
    return kNoop;

  int keycode = key_event.keycode();
  int mask = key_event.modifier();
  Context* ctx = engine_->context();

  // ascii_composer runs before us and may have already toggled the option.
  // Compare current state with our saved snapshot to detect toggles.
  bool ascii_now = ctx->get_option("ascii_mode");

  // Detect ascii_mode toggle (e.g. Shift tap via ascii_composer).
  if (ascii_now != ascii_was_on_) {
    pending_releases_.Clear();
    if (ascii_now && state_->has_context()) {
      HandleAsciiModeToggle(keycode);
    }
    ascii_was_on_ = ascii_now;
    // Don't forward this key — it was a mode-switch key.
    // Return kAccepted so that no other processor (e.g. selector)
    // processes the release event after the toggle.
    return kAccepted;
  }

  // Repeat downs share one physical release. Complete the original chord,
  // even if a modifier was pressed later. Retire before the RPC: no retries.
  if (key_event.release()) {
    if (auto mask = pending_releases_.Take(keycode))
      state_->client->ProcessKey(state_->session_id, keycode, *mask);
    // This notification does not consume the frontend's release event.
    return kNoop;
  }

  // Modifier-only keys — don't forward to gRPC.
  if (IsModifierOnlyKey(keycode))
    return kNoop;

  // If ascii_mode is ON, let keys pass through as English.
  if (ascii_now) {
    return kNoop;
  }

  // Forward to gRPC backend.
  // Save old preedit to detect if context changed (handles timeout case).
  std::string old_preedit;
  if (state_->has_context()) {
    old_preedit = state_->context().preedit;
  }

  bool request_release = false;
  bool expired = false;
  bool accepted = state_->client->ProcessKey(
      state_->session_id, keycode, mask, &request_release, &expired);
  if (expired) {
    // The new host explicitly rejected the old token before dispatch. Never
    // infer this from a timeout, a missing reply or an ordinary IME decline.
    pending_releases_.Clear();
    const bool composing = state_->has_context();
    // Losing an Open reply does not prove the replacement was never created.
    // Stop after one attempt; require an explicit schema reopen on failure.
    state_->grpc_session_open = state_->client->OpenSession(
        state_->session_id, config_.backend_schema_id);
    if (composing) {
      // The key addressed a lost composition (possibly its confirmation).
      // Neither apply it to an empty document nor leak it into the editor.
      state_->ClearContext();
      RenderContext();
      return kAccepted;
    }
    if (!state_->grpc_session_open || ctx->IsComposing())
      return kNoop;  // Do not clear another processor's local composition.
    accepted = state_->client->ProcessKey(
        state_->session_id, keycode, mask, &request_release);
  }
  pending_releases_.Press(keycode, mask, request_release);

  LOG(INFO) << "[remote] ProcessKey(key=" << keycode
            << ", mask=" << mask << ") -> " << accepted;

  // Always sync state — even if ProcessKey timed out, the backend may have
  // processed the key, and GetContext/GetCommit will reflect that.
  SyncCommitFromBackend();
  SyncContextFromBackend();

  // Detect if the context actually changed (handles RPC timeout: ProcessKey
  // returns false but the backend did process the key).
  bool context_changed = false;
  if (state_->has_context()) {
    context_changed = (state_->context().preedit != old_preedit);
  } else {
    context_changed = !old_preedit.empty();  // had context before, now gone
  }

  if (!accepted && !context_changed) {
    // Backend truly rejected the key and context didn't change.
    // Let the key pass through to other processors.
    return kNoop;
  }

  RenderContext();
  return kAccepted;
}

void RemoteProcessor::OnSelect(Context* ctx) {
  if (rendering_ || !state_->grpc_session_open || !state_->has_context())
    return;

  // The engine's OnSelect runs first and may append an empty segment.
  // Save the page-local index before refreshing the composition.
  const auto& composition = ctx->composition();
  for (auto it = composition.rbegin(); it != composition.rend(); ++it) {
    if (it->start == it->end)
      continue;
    if (!it->HasTag("remote") || it->status < Segment::kSelected ||
        it->selected_index >= state_->context().candidates.size())
      return;
    const int index = static_cast<int>(it->selected_index);
    // Even a timed-out or declined selection may have changed the IME.
    // Never commit a display label locally, or retry the same selection.
    state_->client->SelectCandidateOnCurrentPage(state_->session_id, index);
    SyncCommitFromBackend();
    SyncContextFromBackend();
    RenderContext();
    return;
  }
}

void RemoteProcessor::OnUpdate(Context* ctx) {
  // An update on an already empty context (e.g. a change of focus) is
  // not cancellation of a composition or evidence that a key was released.
  if (rendering_ || ctx->IsComposing() || !state_->grpc_session_open)
    return;
  if (!state_->has_context()) {
    pending_releases_.Interrupt();
    return;
  }
  pending_releases_.Clear();

  // An external Clear (including focus loss or a local commit) has already
  // finalized the frontend. Cancel the IME rather than replay its old input.
  state_->ClearContext();
  state_->client->ProcessKey(state_->session_id, 0xff1b /* Escape */, 0);
  std::string discard;
  state_->client->GetCommit(state_->session_id, &discard);
}

void RemoteProcessor::RenderContext() {
  Context* ctx = engine_->context();
  rendering_ = true;
  // If context has composition, inject input to trigger Compose pipeline.
  if (state_->has_context()) {
    const auto& rc = state_->context();

    // Dynamically update schema select_keys based on v_mode detection.
    // RimeGetContext reads select_keys from schema->select_keys(), so we
    // must push the computed value there for the frontend to display the
    // correct key hints (e.g. "abcde" for v-mode vs "12345" for normal).
    if (!rc.select_keys.empty()) {
      engine_->schema()->set_select_keys(rc.select_keys);
    }

    // Use the actual preedit text from the backend as input.
    // This ensures:
    //  - commit_code (ascii_composer) commits the real preedit, not garbage
    //  - cursor positioning works via rime's native caret_pos mechanism
    //  - the Candidate does NOT override preedit(), so GetPreedit() falls
    //    back to displaying the raw input string from the Segmentation.
    const std::string& input_text =
        rc.preedit.empty() ? std::string(1, ' ') : rc.preedit;

    // Clear the old composition before setting new input.
    // Without this, Segmentation::Reset's prefix-matching optimization keeps
    // stale segments whose end <= diff_pos, causing split segmentation
    // (e.g. "ss"→"ssh" keeps old [0,2) and only adds [2,3) instead of [0,3)).
    // Clear() fires update_notifier on empty input, which Compose ignores.
    if (ctx->IsComposing()) {
      ctx->Clear();
    }

    // set_input triggers update_notifier → Compose → Segmentor → Translator.
    // set_input always resets caret to end; set_caret_pos corrects it and
    // triggers a second Compose only if the cursor is not at the end.
    ctx->set_input(input_text);
    if (rc.cursor_pos >= 0 &&
        static_cast<size_t>(rc.cursor_pos) < input_text.length()) {
      ctx->set_caret_pos(static_cast<size_t>(rc.cursor_pos));
    }
    if (rc.highlighted_candidate_index >= 0 &&
        static_cast<size_t>(rc.highlighted_candidate_index) < rc.candidates.size()) {
      ctx->Highlight(static_cast<size_t>(rc.highlighted_candidate_index));
    }
  } else {
    // Backend accepted but no composition (e.g. committed everything).
    if (ctx->IsComposing()) {
      ctx->Clear();
    }
  }

  rendering_ = false;
}

void RemoteProcessor::SyncContextFromBackend() {
  service::v2::RimeContextProto proto;
  if (!state_->client->GetContext(state_->session_id, &proto)) {
    state_->ClearContext();
    return;
  }

  if (auto snapshot = MakeRemoteContext(proto, *state_->client)) {
    state_->SetContext(std::move(*snapshot));
  } else {
    state_->ClearContext();
  }
}

void RemoteProcessor::SyncCommitFromBackend() {
  std::string commit_text;
  if (state_->client->GetCommit(state_->session_id, &commit_text) &&
      !commit_text.empty()) {
    engine_->CommitText(commit_text);
    LOG(INFO) << "[remote] committed: " << commit_text;
  }
}

void RemoteProcessor::HandleAsciiModeToggle(int keycode) {
  Context* ctx = engine_->context();

  const auto style = config_.SwitchStyleFor(keycode);
  if (!state_->has_context()) {
    return;
  }

  // --- inline_ascii ---
  // Preserve backend composition; user may switch back to Chinese later.
  // Do NOT call ctx->Clear() — ascii_composer hooked update_notifier and
  // would reset ascii_mode to false if it sees !IsComposing().
  if (style == AsciiSwitchStyle::InlineAscii) {
    return;
  }

  // --- commit_code ---
  // ascii_composer already called ClearNonConfirmedComposition() + Commit()
  // which committed our local input_ (= the preedit text from backend).
  // That IS the raw code, so the local commit is correct.
  // Just tell the backend to discard its composition — don't double-commit.
  if (style == AsciiSwitchStyle::CommitCode) {
    state_->client->ProcessKey(state_->session_id, 0xFF1B /* Escape */, 0);
    std::string discard;
    state_->client->GetCommit(state_->session_id, &discard);
    state_->ClearContext();
    return;
  }

  // A complete ConfirmCurrentSelection was handled by OnSelect. If a
  // composition remains, finish it before clearing the local snapshot.
  if (style == AsciiSwitchStyle::CommitText) {
    state_->client->ProcessKey(state_->session_id, 0x20 /* space */, 0);
    SyncCommitFromBackend();
    state_->ClearContext();
    ctx->Clear();
    return;
  }

  // --- clear ---
  // Discard everything.
  if (style == AsciiSwitchStyle::Clear) {
    state_->client->ProcessKey(state_->session_id, 0xFF1B /* Escape */, 0);
    std::string discard;
    state_->client->GetCommit(state_->session_id, &discard);
    state_->ClearContext();
    ctx->Clear();
    return;
  }

  // noop: do nothing (shouldn't reach here — noop keys don't trigger toggles).
  state_->ClearContext();
}

}  // namespace rime
