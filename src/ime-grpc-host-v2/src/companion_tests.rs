//! Exercise the PE export boundary without a native IME or RPC transport.
use super::*;
use std::ptr;

struct Fixture {
    slot: Option<String>,
    reads: u32,
}

impl Companion for Fixture {
    fn delivery(&mut self, id: usize) -> Option<&mut Option<String>> {
        (id == 1).then_some(&mut self.slot)
    }
}

impl WindowsBackend for Fixture {
    fn open(&mut self) -> Option<usize> {
        None
    }
    fn close(&mut self, _: usize) {}
    fn key(&mut self, _: usize, key: &win_model::KeyEvent) -> bool {
        match key.keycode {
            0 => panic!("simulated engine failure"),
            xkeysym::key::BackSpace => key.modifier == 0,
            _ => true,
        }
    }
    fn wants_key_up(&self, key: &win_model::KeyEvent) -> bool {
        key.keycode == xkeysym::key::BackSpace
    }
    fn select(&mut self, _: usize, _: usize) -> bool {
        false
    }
    fn context(&mut self, _: usize) -> win_model::Context {
        Default::default()
    }
    fn take_commit(&mut self, _: usize) -> Option<String> {
        self.reads += 1;
        match self.reads {
            1 => Some("first".into()),
            2 => Some("later".into()),
            _ => None,
        }
    }
}

fn scalar(op: u32, id: u64) -> i64 {
    unsafe { ime_call_v1(op, id, 0, 0, None, ptr::null_mut()) }
}

#[derive(Default)]
struct Record {
    calls: usize,
    reentry: i64,
    text: Option<String>,
}

// Do not panic inside this foreign callback. Assert on the recorded values instead.
macro_rules! define_recorder {
    ($cc:literal) => {
        unsafe extern $cc fn record(cookie: *mut c_void, snapshot: *const abi::Snapshot) -> i32 {
            unsafe { record_result(cookie, snapshot) }
        }
    };
}
#[cfg(target_arch = "x86")]
define_recorder!("stdcall");
#[cfg(target_arch = "x86_64")]
define_recorder!("win64");

unsafe fn record_result(cookie: *mut c_void, snapshot: *const abi::Snapshot) -> i32 {
    let result = unsafe { &mut *cookie.cast::<Record>() };
    result.calls += 1;
    result.reentry = scalar(abi::STOP, 0);
    let view = unsafe { &*snapshot };
    result.text = unsafe { view.commit.read() }
        .ok()
        .flatten()
        .map(str::to_owned);
    (result.calls > 1) as i32
}

// One process-wide fixture: deliberate terminal failure must run last.
#[test]
fn owner_reentry_delivery_and_terminal_failure() {
    assert_eq!(ime_abi_v1(), abi::SIGNATURE);
    assert_eq!(unsafe { ime_start_v1(ptr::null()) }, abi::INVALID);
    let malformed = abi::Options {
        backend: abi::TSF,
        tip_clsid: abi::Text::borrowed("{E7EA138E-69F8-11D7-世a-00065B844310}"),
        ..Default::default()
    };
    assert_eq!(unsafe { ime_start_v1(&malformed) }, abi::INVALID);
    assert_eq!(scalar(abi::OPEN, 0), i64::from(abi::FAILED));
    *STATE.lock().unwrap() = State::Live {
        owner: unsafe { GetCurrentThreadId() },
        backend: Box::new(Fixture {
            slot: None,
            reads: 0,
        }),
    };
    let foreign = std::thread::spawn(|| scalar(abi::STOP, 0)).join().unwrap();
    assert_eq!(foreign, i64::from(abi::BUSY));
    assert_eq!(scalar(abi::OPEN, 0), i64::from(abi::FAILED));
    assert_eq!(scalar(abi::OPEN, 1), i64::from(abi::INVALID));
    assert_eq!(scalar(abi::COMMIT, 1), i64::from(abi::INVALID));
    assert_eq!(scalar(abi::KEY, 0), i64::from(abi::UNKNOWN_SESSION));
    assert_eq!(
        scalar(abi::KEY, 0x1_0000_0001),
        i64::from(abi::UNKNOWN_SESSION)
    );
    let back = xkeysym::key::BackSpace;
    assert_eq!(ime_key_v1(1, back, 0), abi::ACCEPTED_WITH_RELEASE);
    assert_eq!(ime_key_v1(1, back, 1 << 30), 0);
    assert_eq!(ime_key_v1(1, xkeysym::key::n, 0), 1);
    assert_eq!(ime_key_v1(0, back, 0), i64::from(abi::UNKNOWN_SESSION));
    assert_eq!(
        unsafe { ime_call_v1(abi::KEY, 1, back, 0, None, ptr::null_mut()) },
        1
    );
    let mut result = Record::default();
    let read = |recording: &mut Record| unsafe {
        ime_call_v1(
            abi::COMMIT,
            1,
            0,
            0,
            Some(record),
            ptr::from_mut(recording).cast(),
        )
    };
    assert_eq!(read(&mut result), i64::from(abi::REJECTED));
    assert_eq!(result.reentry, i64::from(abi::BUSY));
    assert_eq!(result.text.as_deref(), Some("first"));
    assert_eq!(scalar(abi::KEY, 1), i64::from(abi::UNACKED));
    assert_eq!(ime_key_v1(1, back, 0), i64::from(abi::UNACKED));
    assert_eq!(scalar(abi::SELECT, 1), i64::from(abi::UNACKED));
    for text in [Some("first"), Some("later"), None] {
        assert_eq!(read(&mut result), 1);
        assert_eq!(result.text.as_deref(), text);
    }
    assert_eq!(result.calls, 4);
    assert_eq!(scalar(abi::KEY, 1), i64::from(abi::TERMINAL));
    assert_eq!(scalar(abi::SELECT, 1), i64::from(abi::TERMINAL));
}
