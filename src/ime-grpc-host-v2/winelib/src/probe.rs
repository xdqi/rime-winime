//! Explicit fixture probe, never run automatically.
use crate::abi;
use crate::loader::{Companion, Startup};
use crate::receive::Owned;

fn read(engine: &Companion, id: u64, op: u32, accept: bool) -> Owned {
    let (status, value) = engine.read(op, id, &|| accept);
    assert_eq!(status, if accept { 1 } else { i64::from(abi::REJECTED) });
    value.expect("missing callback")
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
    let phrase = "16.11.0.6387\r\n系统词频: 630211129\r\n编译时间: Nov 19 2026 23:17:58";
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
    assert!(a > 0, "first open failed: {a}");
    let b = call(abi::OPEN, 0, 0);
    assert!(b > 0 && a != b, "invalid second open: {b}");
    let (a, b) = (a as u64, b as u64);
    for bad in [0, u64::MAX, (1u64 << 32) + a] {
        assert_eq!(
            call(abi::KEY, bad, b'n'.into()),
            i64::from(abi::UNKNOWN_SESSION)
        );
    }
    let type_word = |id, text: &str| {
        for ch in text.bytes() {
            // Exercise the same optional key export (or v1 fallback) as RPC.
            assert_eq!(engine.key(id, ch.into(), 0), 1);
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
    assert_eq!(engine.key(a, 32, 0), i64::from(abi::UNACKED));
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

// Only the two pre-verified PE32 test images exist in this private prefix.
pub fn fixture(engine: &Companion, tsf: bool, multiline_ready: bool) -> Result<(), String> {
    let options = if tsf {
        Startup::Tsf {
            clsid: Some("{E7EA138E-69F8-11D7-A6EA-00065B844310}"),
            name: None,
            dll: Some(r"C:\windows\syswow64\SogouTSF.ime"),
            ui_less: true,
            wine_compat: false,
        }
    } else {
        Startup::Imm(r"C:\windows\syswow64\QQPinyin.ime")
    };
    let result = unsafe { engine.start(options, false) };
    if result != 1 {
        return Err(format!("startup: {result}"));
    }
    probe(engine, tsf && multiline_ready);
    let stopped = engine.scalar(abi::STOP, 0, 0, 0);
    if stopped != 1 {
        return Err(format!("stop: {stopped}"));
    }
    println!("probe: PASS");
    Ok(())
}
