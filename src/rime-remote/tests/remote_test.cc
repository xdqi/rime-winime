// No live server or IME is needed. Keep gRPC headers before Rime's glog headers.
#include "client/grpc_client.h"
#include "pending_releases.h"
#include "remote_config.h"
#include "remote_context.h"

#include <rime/config.h>
#include <iostream>
#include <stdexcept>

namespace {

void Check(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

void TestReleasePairing() {
    using namespace rime;
    PendingReleases a, b;
    const int key = 0xff08;
    a.Press(key, 0, true);
    a.Press(key, kControlMask, false);  // Repeat while Ctrl is held.
    a.Press('x', kShiftMask, true);
    Check(!b.Take(key), "no release in a peer session");
    Check(a.Take(key) == kReleaseMask && !a.Take(key), "one up for the original chord");
    Check(a.Take('x') == (kReleaseMask | kShiftMask), "independent overlapping key");

    a.Press(key, 0, true);
    a.Interrupt();
    Check(a.Take(key) == kReleaseMask, "matching up after focus returned");
    a.Press(key, 0, true);
    a.Interrupt();
    a.Press(key, kControlMask, false);
    Check(!a.Take(key), "a shortcut must not inherit a lost release");
    a.Press(key, 0, true);
    a.Clear();
    Check(!a.Take(key), "no release after cancellation");
}

void TestConfig() {
    using rime::AsciiSwitchStyle;
    auto defaults = rime::ReadRemoteConfig(nullptr);
    Check(defaults.backend_address == "127.0.0.1:50051" &&
              defaults.backend_schema_id == "luna_pinyin" &&
              defaults.rpc_timeout_ms == 200 && defaults.v_mode_preedit_regex.empty(),
          "missing schema defaults");

    rime::Config schema;
    schema.SetString("remote/backend_address", "127.0.0.1:50057");
    schema.SetString("remote/backend_schema_id", "");
    schema.SetInt("remote/rpc_timeout_ms", 0);
    schema.SetString("remote/v_mode_preedit_regex", "^v");
    schema.SetString("ascii_composer/switch_key/Shift_L", "commit_code");
    schema.SetString("ascii_composer/switch_key/Shift_R", "clear");
    schema.SetString("ascii_composer/switch_key/Control_L", "inline_ascii");
    schema.SetString("ascii_composer/switch_key/Control_R", "commit_text");
    schema.SetString("ascii_composer/switch_key/Caps_Lock", "unknown");
    schema.SetString("ascii_composer/switch_key/Eisu_toggle", "clear");
    const auto config = rime::ReadRemoteConfig(&schema);
    Check(config.backend_address == "127.0.0.1:50057" && config.backend_schema_id.empty() &&
              config.rpc_timeout_ms == 0 && config.v_mode_preedit_regex == "^v",
          "explicit settings, including empty schema ID and zero timeout");
    Check(config.SwitchStyleFor(0xFFE1) == AsciiSwitchStyle::CommitCode &&
              config.SwitchStyleFor(0xFFE2) == AsciiSwitchStyle::Clear &&
              config.SwitchStyleFor(0xFFE3) == AsciiSwitchStyle::InlineAscii &&
              config.SwitchStyleFor(0xFFE4) == AsciiSwitchStyle::CommitText &&
              config.SwitchStyleFor(0xFFE5) == AsciiSwitchStyle::Noop &&
              config.SwitchStyleFor(0xFF30) == AsciiSwitchStyle::Clear &&
              config.SwitchStyleFor(0) == AsciiSwitchStyle::Noop,
          "ASCII switch bindings");
}

void TestSnapshot() {
    rime::GrpcImeClientV2 client("127.0.0.1:1", 200);
    rime::service::v2::RimeContextProto proto;
    proto.set_commit_text_preview("pending");
    Check(!rime::MakeRemoteContext(proto, client), "preview alone must clear the snapshot");
    auto* comp = proto.mutable_composition();
    comp->set_preedit("v12");
    comp->set_cursor_pos(2);
    comp->set_sel_start(1);
    comp->set_sel_end(3);
    const auto initial = rime::MakeRemoteContext(proto, client).value();
    Check(initial.preedit == "v12" && initial.cursor_pos == 2 && initial.sel_start == 1 &&
              initial.sel_end == 3 && initial.commit_text_preview == "pending" &&
              initial.page_size == 5 && initial.select_keys.empty(),
          "composition without a regex or menu");
    client.SetVModeRegex("^v");
    auto* menu = proto.mutable_menu();
    menu->set_page_size(12);
    menu->set_page_no(2);
    menu->set_is_last_page(true);
    menu->set_highlighted_candidate_index(1);
    menu->add_candidates()->set_text("first");
    auto* candidate = menu->add_candidates();
    candidate->set_text("second");
    candidate->set_comment("note");
    const auto snapshot = rime::MakeRemoteContext(proto, client).value();
    Check(snapshot.select_keys == "abcdefghij" && snapshot.page_size == 12 &&
              snapshot.page_no == 2 && snapshot.is_last_page &&
              snapshot.highlighted_candidate_index == 1,
          "V-mode hints are capped, page metadata is not");
    client.SetVModeRegex("^x");
    Check(rime::MakeRemoteContext(proto, client).value().select_keys == "1234567890",
          "use the client's current pattern");
    menu->set_page_size(0);
    Check(rime::MakeRemoteContext(proto, client).value().select_keys.empty(), "zero page size");
    menu->set_page_size(3);
    menu->set_select_keys("xyz");
    Check(rime::MakeRemoteContext(proto, client).value().select_keys == "xyz", "backend hints win");
    proto.clear_composition();
    menu->clear_select_keys();
    Check(rime::MakeRemoteContext(proto, client).value().select_keys.empty(),
          "menu-only state is renderable without inferred hints");
    proto.Clear();
    Check(snapshot.candidates.size() == 2 && snapshot.candidates[0].text == "first" &&
              snapshot.candidates[1].text == "second" && snapshot.candidates[1].comment == "note",
          "snapshot owns candidate data in page order");
}

}  // namespace

int main() try {
    TestReleasePairing();
    TestConfig();
    TestSnapshot();
    return 0;
} catch (const std::exception& error) {
    std::cerr << error.what() << '\n';
    return 1;
}
