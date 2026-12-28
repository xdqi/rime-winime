#ifndef RIME_REMOTE_PROCESSOR_H_
#define RIME_REMOTE_PROCESSOR_H_

#include <rime/processor.h>
#include "pending_releases.h"
#include "remote_config.h"
#include "shared_state.h"

namespace rime {

class Context;

class RemoteProcessor : public Processor {
 public:
  explicit RemoteProcessor(const Ticket& ticket);
  ~RemoteProcessor() override;

  ProcessResult ProcessKeyEvent(const KeyEvent& key_event) override;

 private:
  // Fetch gRPC context and store into shared state + engine context.
  void SyncContextFromBackend();
  // Fetch gRPC commit and call engine->CommitText().
  void SyncCommitFromBackend();
  void RenderContext();
  void OnSelect(Context* ctx);
  void OnUpdate(Context* ctx);
  // Handle ascii_mode toggle with active composition.
  void HandleAsciiModeToggle(int keycode);

  an<RemoteSharedState> state_;
  const RemoteConfig config_;
  connection select_connection_;
  connection update_connection_;
  connection option_connection_;
  PendingReleases pending_releases_;
  bool rendering_ = false;
  bool ascii_was_on_ = false;
};

}  // namespace rime

#endif  // RIME_REMOTE_PROCESSOR_H_
