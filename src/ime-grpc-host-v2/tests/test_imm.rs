//! Direct IMM checks require a fresh, isolated test process and an explicit IME_PATH.
//! Run one case per process: the loaded DLL is cached for the process lifetime.
#![cfg(all(windows, feature = "imm-backend"))]

mod pinyin;

use ime_grpc_host_v2::{
    backend::RimeBackend, proto::rime_service_v2::KeyEvent, win_imm::ImmRimeAdapter,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

fn adapter() -> ImmRimeAdapter {
    let path = std::env::var("IME_PATH")
        .ok()
        .filter(|path| !path.trim().is_empty())
        .expect("set IME_PATH to the Windows path of the isolated test IME");
    ImmRimeAdapter::new(&path, false)
}

#[tokio::test]
async fn test_basic_nihao_commit() {
    let mut adapter = adapter();
    let id = adapter
        .open_session()
        .await
        .expect("failed to open IMM session");
    // Match the Rime processor: key-down only, then GetCommit and GetContext.
    // process_vk already sends the window's key-up message.
    for &byte in b"nihao " {
        let event = KeyEvent {
            keycode: u32::from(byte),
            modifier: 0,
        };
        let accepted = adapter.process_key(id, &event).await;
        let commit = adapter.get_commit(id).await;
        let context = adapter.get_context(id).await;
        let preedit = context.composition.map(|c| c.preedit).unwrap_or_default();
        pinyin::check_nihao_step(byte, accepted, commit.as_deref(), &preedit);
    }
    let repeated = adapter.get_commit(id).await;
    adapter.destroy_session(id).await;
    assert_eq!(repeated, None, "GetCommit replayed the conversion");
}

// Preserve the old raw-VK sequence, extra release and delay for comparison only.
async fn probe_sequence(historical_output: &str, keys: &[(VIRTUAL_KEY, u32, char)]) {
    let mut adapter = adapter();
    let id = adapter
        .open_session()
        .await
        .expect("failed to open IMM probe session");
    let mut accumulated_commit = String::new();
    println!("Historical observation (not asserted): {historical_output:?}");

    for (vk, modifier, label) in keys {
        let t0 = std::time::Instant::now();
        println!(
            "--- Injecting key '{}' (VK: {:X}, Mod: {}) ---",
            label, vk.0, modifier
        );

        let consumed = adapter.process_vk(id, *vk, *modifier, false).await;
        println!("   ... took {:?}", t0.elapsed());
        if !consumed {
            println!("  [Unconsumed by IME] Host should output: '{}'", label);
        }

        adapter.process_vk(id, *vk, *modifier, true).await;

        // Optional tiny sleep
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let ctx = adapter.get_context(id).await;
        if let Some(comp) = ctx.composition {
            if !comp.preedit.is_empty() {
                println!("  Composition: {}", comp.preedit);
            } else {
                println!("  Composition: <None>");
            }
        } else {
            println!("  Composition: <None>");
        }

        if let Some(menu) = ctx.menu {
            if menu.num_candidates > 0 {
                print!("  Candidates: ");
                for (i, cand) in menu.candidates.iter().enumerate() {
                    print!("{}.{} ", i + 1, cand.text);
                }
                println!("(total: {})", menu.num_candidates);
            }
        }

        if let Some(commit) = adapter.get_commit(id).await {
            println!("  >>> Commit text: {}", commit);
            accumulated_commit.push_str(&commit);
        }
    }

    println!("Destroying session {}...", id);
    adapter.destroy_session(id).await;
    println!("Observed output: {accumulated_commit:?}");
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_basic_nihao_commit() {
    let keys = [
        (VK_N, 0, 'n'),
        (VK_I, 0, 'i'),
        (VK_H, 0, 'h'),
        (VK_A, 0, 'a'),
        (VK_O, 0, 'o'),
        (VK_SPACE, 0, ' '),
    ];
    probe_sequence("你好", &keys).await;
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_multi_round_nihaoshijie_1() {
    let keys = [
        (VK_N, 0, 'n'),
        (VK_I, 0, 'i'),
        (VK_H, 0, 'h'),
        (VK_A, 0, 'a'),
        (VK_O, 0, 'o'),
        (VK_S, 0, 's'),
        (VK_H, 0, 'h'),
        (VK_I, 0, 'i'),
        (VK_J, 0, 'j'),
        (VK_I, 0, 'i'),
        (VK_E, 0, 'e'),
        (VK_1, 0, '1'),
        (VK_SPACE, 0, ' '),
    ];
    probe_sequence("你好世界", &keys).await;
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_multi_round_nihaoshijie_2_partial() {
    let keys = [
        (VK_N, 0, 'n'),
        (VK_I, 0, 'i'),
        (VK_H, 0, 'h'),
        (VK_A, 0, 'a'),
        (VK_O, 0, 'o'),
        (VK_S, 0, 's'),
        (VK_H, 0, 'h'),
        (VK_I, 0, 'i'),
        (VK_J, 0, 'j'),
        (VK_I, 0, 'i'),
        (VK_E, 0, 'e'),
        (VK_2, 0, '2'),
        (VK_OEM_COMMA, 0, ','),
    ];
    probe_sequence("你好世界，", &keys).await;
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_uppercase_upan() {
    let keys = [
        (VK_U, 1, 'U'),
        (VK_P, 0, 'p'),
        (VK_A, 0, 'a'),
        (VK_N, 0, 'n'),
        (VK_SPACE, 0, ' '),
    ];
    probe_sequence("U盘", &keys).await;
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_punctuations_and_numbers() {
    let keys = [
        (VK_1, 0, '1'),
        (VK_2, 0, '2'),
        (VK_3, 0, '3'),
        (VK_OEM_COMMA, 0, ','),
    ];
    probe_sequence("，", &keys).await;
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_complex_time_format() {
    let keys = [
        (VK_2, 0, '2'),
        (VK_3, 0, '3'),
        (VK_OEM_1, 1, ':'),
        (VK_5, 0, '5'),
        (VK_9, 0, '9'),
    ];
    probe_sequence("：", &keys).await;
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_meizi_commit() {
    let keys = [
        (VK_M, 0, 'm'),
        (VK_I, 0, 'i'),
        (VK_Z, 0, 'z'),
        (VK_I, 0, 'i'),
        (VK_1, 0, '1'),
    ];
    probe_sequence("糜子", &keys).await;
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_mp3() {
    let keys = [(VK_M, 0, 'm'), (VK_P, 0, 'p'), (VK_3, 0, '3')];
    probe_sequence("MP3", &keys).await;
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_shift() {
    let keys = [(VK_S, 0, 's'), (VK_SHIFT, (VK_RSHIFT.0 as u32) << 16, 'S')];
    probe_sequence("s", &keys).await;
}

#[tokio::test]
#[ignore = "diagnostic only: legacy raw-VK sequence with extra key-up"]
async fn probe_return() {
    let keys = [(VK_S, 0, 's'), (VK_RETURN, 0, '\n')]; // s then return
    probe_sequence("s", &keys).await;
}
