#include "remote_config.h"

#include <rime/config.h>

namespace rime {
namespace {

AsciiSwitchStyle ParseSwitchStyle(const std::string& value) {
    if (value == "inline_ascii") return AsciiSwitchStyle::InlineAscii;
    if (value == "commit_text") return AsciiSwitchStyle::CommitText;
    if (value == "commit_code") return AsciiSwitchStyle::CommitCode;
    if (value == "clear") return AsciiSwitchStyle::Clear;
    return AsciiSwitchStyle::Noop;
}

}  // namespace

AsciiSwitchStyle RemoteConfig::SwitchStyleFor(int keycode) const {
    auto it = switch_key_bindings.find(keycode);
    return it == switch_key_bindings.end() ? AsciiSwitchStyle::Noop : it->second;
}

RemoteConfig ReadRemoteConfig(Config* config) {
    RemoteConfig result;
    if (!config) return result;

    config->GetString("remote/backend_address", &result.backend_address);
    config->GetString("remote/backend_schema_id", &result.backend_schema_id);
    config->GetInt("remote/rpc_timeout_ms", &result.rpc_timeout_ms);
    config->GetString("remote/v_mode_preedit_regex", &result.v_mode_preedit_regex);

    static constexpr struct {
        const char* name;
        int keycode;
    } keys[] = {
        {"Shift_L", 0xFFE1}, {"Shift_R", 0xFFE2},
        {"Control_L", 0xFFE3}, {"Control_R", 0xFFE4},
        {"Caps_Lock", 0xFFE5}, {"Eisu_toggle", 0xFF30},
    };
    for (const auto& key : keys) {
        std::string value;
        const auto path = std::string("ascii_composer/switch_key/") + key.name;
        if (config->GetString(path, &value)) {
            result.switch_key_bindings[key.keycode] = ParseSwitchStyle(value);
        }
    }
    return result;
}

}  // namespace rime
