#ifndef RIME_REMOTE_PENDING_RELEASES_H_
#define RIME_REMOTE_PENDING_RELEASES_H_

#include <rime/key_table.h>
#include <optional>
#include <unordered_map>

namespace rime {

// One processor/session, never shared by clients pooled at the same address.
class PendingReleases {
 public:
    void Press(int keycode, int mask, bool requested) {
        // Across an empty update the old up may have gone to another window.
        // A new down must not lend that stale request to a shortcut.
        auto it = keys_.find(keycode);
        if (it != keys_.end() && it->second.interrupted)
            keys_.erase(it);
        // Repeats share the original chord, even if a modifier changed.
        if (requested)
            keys_.emplace(keycode, PressState{mask, false});
    }

    std::optional<int> Take(int keycode) {
        auto it = keys_.find(keycode);
        if (it == keys_.end())
            return std::nullopt;
        const int mask = it->second.mask | kReleaseMask;
        keys_.erase(it);
        return mask;
    }

    void Interrupt() {
        for (auto& key : keys_)
            key.second.interrupted = true;
    }

    void Clear() { keys_.clear(); }

 private:
    struct PressState {
        int mask;
        bool interrupted;
    };
    std::unordered_map<int, PressState> keys_;
};

}  // namespace rime

#endif  // RIME_REMOTE_PENDING_RELEASES_H_
