#ifndef RIME_REMOTE_CONFIG_H_
#define RIME_REMOTE_CONFIG_H_

#include <string>
#include <unordered_map>

namespace rime {

class Config;

enum class AsciiSwitchStyle { Noop, InlineAscii, CommitText, CommitCode, Clear };

struct RemoteConfig {
    std::string backend_address = "127.0.0.1:50051";
    std::string backend_schema_id = "luna_pinyin";
    int rpc_timeout_ms = 200;
    std::string v_mode_preedit_regex;
    std::unordered_map<int, AsciiSwitchStyle> switch_key_bindings;

    AsciiSwitchStyle SwitchStyleFor(int keycode) const;
};

RemoteConfig ReadRemoteConfig(Config* config);

}  // namespace rime

#endif  // RIME_REMOTE_CONFIG_H_
