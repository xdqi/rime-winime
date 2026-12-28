//! Collect each window or direct-translation batch before choosing its commit.

use super::imm_ops::{self, ImeFunctions};
use super::session::WinImmSession;
use windows::Win32::UI::Input::Ime::GCS_RESULTSTR;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, SendMessageW, TranslateMessage, MSG, PM_REMOVE, WM_CHAR,
    WM_IME_CHAR, WM_IME_COMPOSITION,
};

const MAX_PUMP_MESSAGES: usize = 256;

#[derive(Debug, PartialEq, Eq)]
enum CommitSource {
    Result,
    Character,
}

pub(super) enum KeyBatch {
    Window,
    Direct,
    PostDirect,
    KeyUp,
}

#[derive(Default)]
pub(super) struct PumpResult {
    result_text: String,
    char_text: String,
    saw_result_message: bool,
}

impl PumpResult {
    // A batch can report the same input through both channels. Prefer the
    // result string here, but never suppress equal text from a later batch.
    fn commit(&self) -> Option<(CommitSource, &str)> {
        if !self.result_text.is_empty() {
            Some((CommitSource::Result, &self.result_text))
        } else if !self.char_text.is_empty() {
            Some((CommitSource::Character, &self.char_text))
        } else {
            None
        }
    }
}

fn append_commit(session: &mut WinImmSession, text: &str) {
    if text.is_empty() {
        return;
    }
    let mut s = session.pending_commit.take().unwrap_or_default();
    s.push_str(text);
    session.pending_commit = Some(s);
}

pub(super) fn apply_key_batch(session: &mut WinImmSession, batch: &PumpResult, stage: KeyBatch) {
    if let Some((source, text)) = batch.commit() {
        let label = match (stage, source) {
            (KeyBatch::Window | KeyBatch::Direct, CommitSource::Result) => "commit",
            (KeyBatch::Window | KeyBatch::Direct, CommitSource::Character) => "commit(char)",
            (KeyBatch::PostDirect, CommitSource::Result) => "commit(post-direct)",
            (KeyBatch::PostDirect, CommitSource::Character) => "commit(post-direct-char)",
            (KeyBatch::KeyUp, CommitSource::Result) => "commit(keyup)",
            (KeyBatch::KeyUp, CommitSource::Character) => "commit(keyup-char)",
        };
        tracing::info!("{label}: '{text}'");
        append_commit(session, text);
    } else if batch.saw_result_message {
        match stage {
            KeyBatch::Window => tracing::warn!(
                "WM_IME_COMPOSITION(GCS_RESULTSTR) observed but ImmGetCompositionStringW returned empty"
            ),
            KeyBatch::Direct => tracing::warn!(
                "ImeToAsciiEx signaled GCS_RESULTSTR but ImmGetCompositionStringW returned empty"
            ),
            KeyBatch::PostDirect | KeyBatch::KeyUp => {}
        }
    }
}

pub(super) fn pump_window_messages(session: &mut WinImmSession) -> PumpResult {
    let mut out = PumpResult::default();

    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        let mut count = 0usize;
        // A thread owns many sessions. Filtering on the parent also covers
        // its EDIT child, without consuming a sibling's pending result.
        let hwnd_filter = session.hwnd;

        while count < MAX_PUMP_MESSAGES
            && PeekMessageW(&mut msg, hwnd_filter, 0, 0, PM_REMOVE).as_bool()
        {
            count += 1;
            tracing::debug!(
                "pump_messages: hwnd=0x{:X} msg=0x{:X} wp=0x{:X} lp=0x{:X}",
                msg.hwnd.0 as usize,
                msg.message,
                msg.wParam.0,
                msg.lParam.0 as usize,
            );

            if msg.message == WM_IME_COMPOSITION
                && (msg.lParam.0 as u32 & GCS_RESULTSTR.0 as u32) != 0
            {
                out.saw_result_message = true;
                if let Some(rstr) = imm_ops::get_result_string(session.himc) {
                    out.result_text.push_str(&rstr);
                }
            } else if msg.message == WM_IME_CHAR || msg.message == WM_CHAR {
                if let Some(ch) = std::char::from_u32(msg.wParam.0 as u32) {
                    out.char_text.push(ch);
                }
            }

            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }

    out
}

pub(super) fn harvest_window_messages(session: &mut WinImmSession, reason: &str) {
    let pumped = pump_window_messages(session);
    let target_text = imm_ops::get_window_text(session.target_hwnd);
    if let Some((source, text)) = pumped.commit() {
        let label = match source {
            CommitSource::Result => "commit",
            CommitSource::Character => "commit(char)",
        };
        tracing::info!(
            "harvest_window_messages({reason}): {label}={text:?} target_text={target_text:?}"
        );
        append_commit(session, text);
    } else if pumped.saw_result_message {
        tracing::warn!(
            "harvest_window_messages({reason}): saw GCS_RESULTSTR message but result text was empty; target_text={:?}",
            target_text
        );
    } else if !target_text.is_empty() {
        tracing::info!(
            "harvest_window_messages({reason}): no message-derived commit; target_text={:?}",
            target_text
        );
    }
}

pub(super) fn dispatch_ime_transmsgs(
    session: &mut WinImmSession,
    ime: &ImeFunctions,
    ime_uvirt: u32,
    key_state: &[u8; 256],
) -> PumpResult {
    use windows::Win32::UI::Input::Ime::{TRANSMSG, TRANSMSGLIST};

    const MAX_TRANS_MSGS: usize = 256;
    let header_size = std::mem::offset_of!(TRANSMSGLIST, TransMsg);
    let transmsg_size = std::mem::size_of::<TRANSMSG>();
    let total_bytes = header_size + transmsg_size * MAX_TRANS_MSGS;

    let mut out = PumpResult::default();

    let mut trans_buf = vec![0u64; (total_bytes + 7) / 8];
    let list_ptr = trans_buf.as_mut_ptr() as *mut TRANSMSGLIST;
    unsafe {
        (*list_ptr).uMsgCount = MAX_TRANS_MSGS as u32;
    }

    let msg_count =
        unsafe { (ime.to_ascii_ex)(ime_uvirt, 0, key_state.as_ptr(), list_ptr, 0, session.himc) }
            as i32;
    tracing::debug!("ImeToAsciiEx => {}", msg_count);

    let actual_count = if msg_count > 0 {
        std::cmp::min(msg_count as usize, MAX_TRANS_MSGS)
    } else {
        0
    };
    let msgs_ptr = unsafe { (*list_ptr).TransMsg.as_ptr() };

    for i in 0..actual_count {
        let msg = unsafe { &*msgs_ptr.add(i) };
        if msg.message == 0 {
            continue;
        }
        tracing::debug!(
            "TRANSMSG[{}]: msg=0x{:X} wp=0x{:X} lp=0x{:X}",
            i,
            msg.message,
            msg.wParam.0 as u32,
            msg.lParam.0 as u32
        );
        if msg.message == WM_IME_COMPOSITION && (msg.lParam.0 as u32 & GCS_RESULTSTR.0 as u32) != 0
        {
            out.saw_result_message = true;
            if out.result_text.is_empty() {
                if let Some(rstr) = imm_ops::get_result_string(session.himc) {
                    out.result_text.push_str(&rstr);
                }
            }
        }
        if msg.message == WM_IME_CHAR || msg.message == WM_CHAR {
            if let Some(ch) = std::char::from_u32(msg.wParam.0 as u32) {
                out.char_text.push(ch);
            }
        }
        unsafe {
            let _ = SendMessageW(session.target_hwnd, msg.message, msg.wParam, msg.lParam);
        }
    }

    let pumped = pump_window_messages(session);
    if out.result_text.is_empty() {
        out.result_text.push_str(&pumped.result_text);
    }
    if out.result_text.is_empty() {
        out.char_text.push_str(&pumped.char_text);
    }
    out.saw_result_message |= pumped.saw_result_message;

    // GCS_RESULTSTR can still contain the previous commit. Only a new
    // result notification authorizes reading it, not just a consumed key.
    out
}

#[cfg(test)]
mod tests {
    use super::{CommitSource, PumpResult};

    #[test]
    fn result_text_takes_precedence_within_one_batch() {
        let mut batch = PumpResult {
            result_text: "你好".into(),
            saw_result_message: true,
            ..PumpResult::default()
        };
        assert_eq!(batch.commit(), Some((CommitSource::Result, "你好")));
        batch.char_text.push('你');
        assert_eq!(batch.commit(), Some((CommitSource::Result, "你好")));
    }

    #[test]
    fn an_empty_result_notification_does_not_mask_character_text() {
        for saw_result_message in [false, true] {
            let mut batch = PumpResult {
                saw_result_message,
                ..PumpResult::default()
            };
            assert_eq!(batch.commit(), None);
            batch.char_text.push_str("，，");
            assert_eq!(batch.commit(), Some((CommitSource::Character, "，，")));
        }
    }
}
