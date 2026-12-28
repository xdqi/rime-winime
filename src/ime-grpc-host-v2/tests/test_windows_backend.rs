//! Run each ignored test in a separate isolated Windows process. No runtime or RPC.
#![cfg(windows)]

use ime_grpc_host_v2::{
    win_backend::WindowsBackend,
    win_model::{Context, KeyEvent},
    win_tsf::TsfRimeAdapter,
};

// The public query helpers still return v2 menus, unlike the native backend.
#[cfg(feature = "imm-backend")]
const _: fn(
    windows::Win32::UI::Input::Ime::HIMC,
) -> Option<ime_grpc_host_v2::proto::rime_service_v2::MenuProto> =
    ime_grpc_host_v2::win_imm::imm_ops::get_candidate_list;
const _: unsafe fn(
    &windows::Win32::UI::TextServices::ITfThreadMgr,
    Option<&windows::Win32::UI::TextServices::ITfDocumentMgr>,
) -> Option<ime_grpc_host_v2::proto::rime_service_v2::MenuProto> =
    ime_grpc_host_v2::win_tsf::tsf_candidates::menu_from_ui_element_mgr;

fn ime_path() -> String {
    std::env::var("IME_PATH")
        .ok()
        .filter(|path| !path.is_empty())
        .expect("set IME_PATH to the Windows path of the isolated test IME")
}

fn type_word(backend: &mut dyn WindowsBackend, id: usize, word: &str) {
    for key in word.bytes() {
        let event = KeyEvent {
            keycode: key.into(),
            modifier: 0,
        };
        assert!(backend.key(id, &event), "rejected {key} on session {id}");
        assert_eq!(backend.take_commit(id), None);
    }
}

fn check_pinyin(backend: &mut dyn WindowsBackend) {
    let a = backend.open().expect("first session");
    let b = backend.open().expect("second session");
    assert_ne!(a, b);
    type_word(backend, a, "nihao");
    type_word(backend, b, "shijie");
    let before = backend.context(b);
    assert!(!before.composition.as_ref().unwrap().preedit.is_empty());
    let page = backend.context(a).menu.expect("nihao menu");
    assert_eq!(page.candidates[0].text, "你好");
    assert!(!backend.select(a, page.candidates.len()));
    assert!(backend.select(a, 0));
    assert_eq!(backend.take_commit(b), None);
    assert_eq!(backend.take_commit(a).as_deref(), Some("你好"));
    assert_eq!(backend.take_commit(a), None);
    backend.close(a);
    assert_eq!(backend.context(a), Context::default());
    assert!(!backend.key(
        a,
        &KeyEvent {
            keycode: 32,
            modifier: 0
        }
    ));
    let c = backend.open().expect("replacement session");
    assert_ne!(c, a);
    assert_ne!(c, b);
    assert_eq!(backend.context(b), before);
    assert!(backend.key(
        b,
        &KeyEvent {
            keycode: 32,
            modifier: 0
        }
    ));
    assert_eq!(backend.take_commit(b).as_deref(), Some("世界"));
    assert_eq!(backend.take_commit(b), None);
    assert_eq!(backend.take_commit(c), None);
    backend.close(b);
    backend.close(c);
}

#[cfg(feature = "imm-backend")]
#[test]
#[ignore = "requires isolated QQ Pinyin x86 or Sogou 16.3 x64 IMM"]
fn blocking_imm_sessions() {
    check_pinyin(&mut ime_grpc_host_v2::win_imm::ImmRimeAdapter::new(
        &ime_path(),
        false,
    ));
}

#[test]
#[ignore = "requires isolated Sogou 16.11 TSF x64"]
fn blocking_tsf_sessions() {
    let mut backend = unsafe {
        TsfRimeAdapter::from_options_with_ui_mode(
            Some("{E7EA138E-69F8-11D7-A6EA-00065B844310}"),
            None,
            Some(&ime_path()),
            true,
        )
    }
    .expect("TSF startup");
    check_pinyin(&mut backend);
}
