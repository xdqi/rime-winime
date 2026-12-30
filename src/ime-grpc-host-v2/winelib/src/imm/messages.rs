//! Gather each window or DDI batch before choosing its commit channel.

use super::context::{read_text, GCS_RESULTSTR};
use super::Session;
use crate::{ime, w};
use std::cell::RefCell;

const WM_CHAR: u32 = 0x0102;
const WM_IME_COMPOSITION: u32 = 0x010f;
const WM_IME_CHAR: u32 = 0x0286;
const PM_REMOVE: u32 = 1;
const MAX_PUMP_MESSAGES: usize = 256;

// The ELF caller is 64-bit in both cases. Check the PE record, including the
// alignment gap before the first TRANSMSG in a PE32+ TRANSMSGLIST.
const _: () = {
    let word = if cfg!(winelib_target = "wow64") { 4 } else { 8 };
    assert!(size_of::<ime::ImeInfo>() == 28);
    assert!(size_of::<ime::TransMsg>() == 3 * word);
    assert!(std::mem::offset_of!(ime::TransMsg, wparam) == word);
    assert!(std::mem::offset_of!(ime::TransMsg, lparam) == 2 * word);
    assert!(std::mem::offset_of!(ime::TransMsgList, messages) == word);
    assert!(size_of::<ime::TransMsgList>() == (1 + 256 * 3) * word);
};

#[cfg(winelib_target = "wow64")]
fn params(wp: u32, lp: i32) -> (usize, isize) {
    (wp as usize, lp as isize)
}
#[cfg(not(winelib_target = "wow64"))]
fn params(wp: usize, lp: isize) -> (usize, isize) {
    (wp, lp)
}

use super::batch::Batch;

// One window per STA. Neither the callback nor the TLS slot borrows Session:
// ImeProcessKey, ImeToAsciiEx and even PeekMessage can synchronously re-enter.
struct Capture {
    window: w::HWND,
    himc: w::HIMC,
    batch: Batch,
}

thread_local! {
    static CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

pub(super) fn attach(window: w::HWND, himc: w::HIMC) -> Result<(), String> {
    CAPTURE.with_borrow_mut(|slot| {
        if slot.is_some() {
            return Err("an IMM window already owns this thread".into());
        }
        *slot = Some(Capture {
            window,
            himc,
            batch: Batch::default(),
        });
        Ok(())
    })
}

pub(super) fn detach(window: w::HWND) {
    CAPTURE.with_borrow_mut(|slot| {
        if slot.as_ref().is_some_and(|c| c.window == window) {
            *slot = None;
        }
    });
}

// The window procedure is the sole observer, including for forwarded
// TRANSMSGs and DispatchMessage. Only consume characters handled here:
// DefWindowProc would otherwise translate WM_IME_CHAR into another WM_CHAR.
pub(super) fn observe(window: w::HWND, msg: u32, wp: usize, lp: isize) -> bool {
    if matches!(msg, WM_CHAR | WM_IME_CHAR) {
        return CAPTURE.with_borrow_mut(|slot| {
            let Some(c) = slot.as_mut().filter(|c| c.window == window) else {
                return false;
            };
            if let Ok(unit) = u16::try_from(wp) {
                c.batch.characters.push(unit);
            }
            true
        });
    }
    if msg != WM_IME_COMPOSITION || lp as u32 & GCS_RESULTSTR == 0 {
        return false;
    }
    // Reserve the notification's position before crossing into IMM, but
    // never hold a RefCell borrow during a call that may send another message.
    let target = CAPTURE.with_borrow_mut(|slot| {
        let c = slot.as_mut().filter(|c| c.window == window)?;
        let index = c.batch.results.len();
        c.batch.results.push(String::new());
        Some((c.himc, index))
    });
    if let Some((himc, index)) = target {
        let text = read_text(himc, GCS_RESULTSTR);
        CAPTURE.with_borrow_mut(|slot| {
            let Some(c) = slot
                .as_mut()
                .filter(|c| c.window == window && c.himc == himc)
            else {
                return;
            };
            match text {
                Ok(Some(units)) => c.batch.results[index] = String::from_utf16_lossy(&units),
                Ok(None) => (),
                Err(error) => c.batch.error = Some(error),
            }
        });
    }
    false
}

impl Batch {
    fn take() -> Self {
        CAPTURE.with_borrow_mut(|slot| {
            let capture = slot.as_mut().expect("active IMM window");
            std::mem::take(&mut capture.batch)
        })
    }
}

impl Session {
    fn drain_window(&mut self) {
        for _ in 0..MAX_PUMP_MESSAGES {
            if unsafe { w::PeekMessageW(&mut *self.message, self.window, 0, 0, PM_REMOVE) } == 0 {
                break;
            }
            unsafe {
                w::TranslateMessage(&*self.message);
                w::DispatchMessageW(&*self.message);
            }
        }
    }

    pub(super) fn pump(&mut self) -> Result<(), String> {
        self.drain_window();
        Batch::take().append(&mut self.pending)
    }

    pub(super) fn finish_process(&mut self) -> Result<(), String> {
        let mut batch = Batch::take();
        self.drain_window();
        batch.merge_delivery(Batch::take());
        batch.append(&mut self.pending)
    }

    pub(super) fn translate(&mut self, uvirt: u32) -> Result<(), String> {
        self.translated.messages.fill(ime::TransMsg::default());
        self.translated.count = self.translated.messages.len() as u32;
        let id = self.id();
        let count = unsafe {
            self.api
                .ImeToAsciiEx(uvirt, 0, self.state.as_ptr(), &mut *self.translated, 0, id)
        } as usize;
        let mut batch = Batch::take();
        let Some(messages) = self.translated.messages.get(..count) else {
            batch.append(&mut self.pending)?;
            return Err(format!(
                "ImeToAsciiEx exceeded TRANSMSGLIST capacity: {count}"
            ));
        };
        for msg in messages {
            if msg.message != 0 {
                let (wp, lp) = params(msg.wparam, msg.lparam);
                unsafe { w::SendMessageW(self.window, msg.message, wp, lp) };
            }
        }
        batch.merge_delivery(Batch::take());
        self.drain_window();
        batch.merge_delivery(Batch::take());
        batch.append(&mut self.pending)?;
        self.pump()
    }
}
