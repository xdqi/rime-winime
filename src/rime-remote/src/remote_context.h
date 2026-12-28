#ifndef RIME_REMOTE_CONTEXT_H_
#define RIME_REMOTE_CONTEXT_H_

#include <optional>
#include <string>
#include <vector>

namespace rime {

class GrpcImeClientV2;
namespace service::v2 {
class RimeContextProto;
}

struct RemoteCandidate {
    std::string text;
    std::string comment;
};

// Owned by one engine. Segmentors and translators do not issue RPCs.
struct RemoteContext {
    std::string preedit;
    int cursor_pos = 0;
    int sel_start = 0;
    int sel_end = 0;

    std::vector<RemoteCandidate> candidates;
    int page_size = 5;
    int page_no = 0;
    bool is_last_page = false;
    int highlighted_candidate_index = 0;
    std::string select_keys;
    std::string commit_text_preview;
};

// A preview alone is not a renderable composition or a commit receipt.
std::optional<RemoteContext> MakeRemoteContext(
    const service::v2::RimeContextProto& proto, const GrpcImeClientV2& client);

}  // namespace rime

#endif  // RIME_REMOTE_CONTEXT_H_
