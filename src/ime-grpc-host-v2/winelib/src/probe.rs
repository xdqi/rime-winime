//! Explicit fixture probe, never run automatically.
use crate::loader::Companion;
use crate::receive::{Owned, Receiver};
use crate::{receive, sys, win_model::KeyEvent};
use ime_companion_abi as abi;

fn read(engine: &Companion, id: u64, op: u32, accept: bool) -> Owned {
    let mut receiver = Receiver {
        op,
        accept: &|| accept,
        value: None,
    };
    let status = unsafe {
        engine.read(
            op,
            id,
            receive::observe,
            std::ptr::from_mut(&mut receiver).cast(),
        )
    };
    assert_eq!(status, if accept { 1 } else { i64::from(abi::REJECTED) });
    receiver.value.expect("missing callback")
}

fn multiline(engine: &Companion, a: u64, b: u64) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut preparations = 0;
    loop {
        for ch in b"banben" {
            for id in [a, b] {
                assert_eq!(engine.scalar(abi::KEY, id, (*ch).into(), 0), 1);
            }
        }
        let ready = |id| {
            let Owned::Context(context) = read(engine, id, abi::CONTEXT, true) else {
                unreachable!()
            };
            context
                .menu
                .and_then(|m| m.candidates.into_iter().nth(1))
                .is_some_and(|c| c.text == "16.11.0.6387…")
        };
        if ready(a) && ready(b) {
            break;
        }
        assert!(Instant::now() < deadline, "version phrase not ready");
        // Only retype while preparing the dictionary, never repeat a confirmation.
        for id in [a, b] {
            assert_eq!(engine.scalar(abi::KEY, id, 0xff1b, 0), 1);
            assert_eq!(read(engine, id, abi::COMMIT, true), Owned::Commit(None));
        }
        preparations += 1;
        std::thread::sleep(Duration::from_millis(100));
    }
    let phrase = "16.11.0.6387\r\n系统词频: 630211129\r\n编译时间: Nov 19 2026 23:29:22";
    let expected = Owned::Commit(Some(phrase.into()));
    let before = read(engine, b, abi::CONTEXT, true);
    assert_eq!(engine.scalar(abi::KEY, a, b'2'.into(), 0), 1);
    assert_eq!(read(engine, a, abi::COMMIT, false), expected);
    assert_eq!(read(engine, b, abi::CONTEXT, true), before);
    assert_eq!(read(engine, b, abi::COMMIT, true), Owned::Commit(None));
    assert_eq!(engine.scalar(abi::SELECT, b, 1, 0), 1);
    for id in [b, a] {
        assert_eq!(read(engine, id, abi::COMMIT, true), expected);
        assert_eq!(read(engine, id, abi::COMMIT, true), Owned::Commit(None));
    }
    println!(
        "multiline: {} bytes per session; preparations={preparations}",
        phrase.len()
    );
}

fn probe(engine: &Companion, tsf: bool) {
    let call = |op, id, arg| engine.scalar(op, id, arg, 0);
    assert_eq!(call(abi::OPEN, 1, 0), i64::from(abi::INVALID));
    assert_eq!(call(abi::COMMIT, 1, 0), i64::from(abi::INVALID));
    let a = call(abi::OPEN, 0, 0);
    let b = call(abi::OPEN, 0, 0);
    assert!(a > 0 && b > 0 && a != b);
    let (a, b) = (a as u64, b as u64);
    for bad in [0, u64::MAX, (1u64 << 32) + a] {
        assert_eq!(
            call(abi::KEY, bad, b'n'.into()),
            i64::from(abi::UNKNOWN_SESSION)
        );
    }
    let type_word = |id, text: &str| {
        for ch in text.bytes() {
            let key = KeyEvent {
                keycode: ch.into(),
                modifier: 0,
            };
            assert_eq!(engine.scalar(abi::KEY, id, key.keycode, key.modifier), 1);
        }
    };
    type_word(a, "nihao");
    let Owned::Context(context) = read(engine, a, abi::CONTEXT, true) else {
        unreachable!()
    };
    let page = context.menu.expect("missing candidate page");
    assert_eq!(page.candidates[0].text, "你好");
    assert_eq!(call(abi::SELECT, a, page.candidates.len() as u32), 0);
    assert_eq!(call(abi::SELECT, a, 0), 1);
    let expected = Owned::Commit(Some("你好".into()));
    assert_eq!(read(engine, a, abi::COMMIT, false), expected);
    assert_eq!(call(abi::KEY, a, 32), i64::from(abi::UNACKED));
    assert_eq!(call(abi::SELECT, a, 0), i64::from(abi::UNACKED));
    let _ = read(engine, a, abi::CONTEXT, true);
    type_word(b, "shijie ");
    assert_eq!(
        read(engine, b, abi::COMMIT, true),
        Owned::Commit(Some("世界".into()))
    );
    assert_eq!(read(engine, b, abi::COMMIT, true), Owned::Commit(None));
    assert_eq!(read(engine, a, abi::COMMIT, false), expected);
    assert_eq!(read(engine, a, abi::COMMIT, true), expected);
    assert_eq!(read(engine, a, abi::COMMIT, true), Owned::Commit(None));
    assert_eq!(call(abi::CLOSE, a, 0), 1);
    assert_eq!(call(abi::CLOSE, a, 0), i64::from(abi::UNKNOWN_SESSION));
    let c = call(abi::OPEN, 0, 0);
    assert!(c > 0 && c as u64 != a && c as u64 != b);
    if tsf {
        multiline(engine, b, c as u64);
    }
    type_word(b, "nihao ");
    assert_eq!(read(engine, b, abi::COMMIT, false), expected);
    assert_eq!(call(abi::CLOSE, b, 0), 1);
    assert_eq!(
        read(engine, c as u64, abi::COMMIT, true),
        Owned::Commit(None)
    );
    // Leave C open for ordered shutdown of the last live session.
    println!("probe: sessions={a},{b},{c} selection=你好 peer=世界 rejection=retained");
}

// COM can activate the registered TIP instead of using the requested fallback
// path. Verify the actual fixture before issuing any key or declaring success.
fn check_tsf_fixture(expected: &str) -> Result<(), String> {
    let name: Vec<_> = "SogouTSF.ime".encode_utf16().chain([0]).collect();
    let module = unsafe { sys::GetModuleHandleW(name.as_ptr()) };
    if module.is_null() {
        return Err("TSF fixture is not loaded".into());
    }
    let mut path = vec![0u16; 32768];
    let n =
        unsafe { sys::GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) } as usize;
    if n == 0 || n >= path.len() {
        return Err("cannot resolve the loaded TSF fixture".into());
    }
    let actual = String::from_utf16(&path[..n]).map_err(|e| e.to_string())?;
    if !actual.eq_ignore_ascii_case(&expected.replace('/', "\\")) {
        return Err(format!(
            "TSF fixture mismatch: loaded {actual}, expected {expected}"
        ));
    }
    println!("TSF fixture: {actual}");
    Ok(())
}

pub(super) fn run(args: &[&str]) -> Result<(), String> {
    let ["--probe", dll, kind, path] = args else {
        return Err("usage: --probe DLL imm|tsf IME_PATH (isolated Pinyin fixtures only)".into());
    };
    let text = abi::Text::borrowed(path);
    let options = match *kind {
        "imm" => abi::Options {
            backend: abi::IMM,
            ime_path: text,
            ..Default::default()
        },
        "tsf" => abi::Options {
            backend: abi::TSF,
            flags: abi::UI_LESS,
            tip_clsid: abi::Text::borrowed("{E7EA138E-69F8-11D7-A6EA-00065B844310}"),
            tip_dll: text,
            ..Default::default()
        },
        _ => return Err("expected imm or tsf".into()),
    };
    let engine = unsafe { Companion::load(dll)? };
    println!("ABI={:#x} Wine thread={}", abi::SIGNATURE, unsafe {
        sys::GetCurrentThreadId()
    });
    let started = unsafe { engine.start(&options) };
    if started != 1 {
        return Err(format!("companion startup failed: {started}"));
    }
    let result = std::panic::catch_unwind(|| -> Result<(), String> {
        let tsf = options.backend == abi::TSF;
        if tsf {
            check_tsf_fixture(path)?;
        }
        probe(&engine, tsf);
        Ok(())
    });
    let stopped = engine.scalar(abi::STOP, 0, 0, 0);
    if stopped != 1 {
        return Err(format!("companion stop failed: {stopped}"));
    }
    assert_eq!(engine.scalar(abi::OPEN, 0, 0, 0), i64::from(abi::FAILED));
    assert_eq!(unsafe { engine.start(&options) }, abi::FAILED);
    result.unwrap_or_else(|payload| std::panic::resume_unwind(payload))?;
    println!("probe: PASS");
    Ok(())
}
