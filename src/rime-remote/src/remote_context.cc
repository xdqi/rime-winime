#include "client/grpc_client.h"
#include "remote_context.h"

#include <rime/common.h>

namespace rime {

std::optional<RemoteContext> MakeRemoteContext(
    const service::v2::RimeContextProto& proto, const GrpcImeClientV2& client) {
    RemoteContext rc;
    if (proto.has_composition()) {
        const auto& comp = proto.composition();
        rc.preedit = comp.preedit();
        rc.cursor_pos = comp.cursor_pos();
        rc.sel_start = comp.sel_start();
        rc.sel_end = comp.sel_end();
        DLOG(INFO) << "[remote] context: preedit=\"" << rc.preedit
                   << "\" cursor=" << rc.cursor_pos;
    }
    if (proto.has_menu()) {
        const auto& menu = proto.menu();
        rc.page_size = menu.page_size();
        rc.page_no = menu.page_no();
        rc.is_last_page = menu.is_last_page();
        rc.highlighted_candidate_index = menu.highlighted_candidate_index();
        rc.select_keys = menu.select_keys();
        rc.candidates.reserve(menu.candidates_size());
        for (const auto& candidate : menu.candidates()) {
            rc.candidates.push_back({candidate.text(), candidate.comment()});
        }
    }
    rc.commit_text_preview = proto.commit_text_preview();

    // The backend's hints take priority. The regex belongs to the pooled client.
    if (rc.select_keys.empty() && !rc.preedit.empty() && rc.page_size > 0 &&
        client.HasVModeRegex()) {
        const char* keys = client.MatchesVMode(rc.preedit) ? "abcdefghij" : "1234567890";
        rc.select_keys.assign(keys, rc.page_size > 10 ? 10 : rc.page_size);
    }
    if (rc.preedit.empty() && rc.candidates.empty()) return std::nullopt;
    return rc;
}

}  // namespace rime
