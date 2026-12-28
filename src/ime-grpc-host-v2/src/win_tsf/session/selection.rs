//! Confirm a candidate on the observed page using one native selection path.

use super::TsfSession;
use crate::proto::rime_service_v2::KeyEvent;
use crate::win_tsf::{tip_policy, tsf_candidates};
use windows::core::Interface;
use xkeysym::key;

impl TsfSession {
    fn tap(&mut self, keycode: u32) -> bool {
        let handled = self.process_key(&KeyEvent {
            keycode,
            modifier: 0,
        });
        self.process_key(&KeyEvent {
            keycode,
            modifier: 1 << 30,
        });
        handled
    }

    // Numeric keys may extend the composition (e.g. V mode). Move the native
    // highlight one step at a time. Never confirm an unknown or changed page.
    fn move_highlight(
        &mut self,
        page: &mut tsf_candidates::Snapshot,
        index: usize,
        preedit: &str,
    ) -> bool {
        while page.selection != Some(index) {
            let Some(current) = page.selection else {
                return false;
            };
            let (horizontal, vertical, expected) = if current < index {
                (key::Right, key::Down, current + 1)
            } else {
                (key::Left, key::Up, current - 1)
            };
            for arrow in [horizontal, vertical] {
                self.tap(arrow);
                let Some(next) = self.snapshot() else {
                    return false;
                };
                if !page.same_page(&next)
                    || self.text.snapshot_utf8() != preedit
                    || self.pending_commit.is_some()
                {
                    return false;
                }
                if next.selection == Some(expected) {
                    *page = next;
                    break;
                }
                if next.selection != Some(current) || arrow == vertical {
                    return false;
                }
            }
        }
        true
    }

    pub(in crate::win_tsf) fn select_candidate(&mut self, index: usize) -> bool {
        use windows::Win32::UI::TextServices::ITfCandidateListUIElementBehavior;
        self.sta.pump_thread_messages("select_candidate_pre");
        self.collect_commit(None);
        let Some(mut page) = self.snapshot() else {
            return false;
        };
        if index >= page.menu.candidates.len() || self.pending_commit.is_some() {
            return false;
        }
        let before = self.text.snapshot_utf8();
        // Choose keyboard confirmation up front, never as a retry after Finalize.
        let behavior = if tip_policy::prefers_keyboard_confirmation(self.sta.state.tip_clsid) {
            None
        } else {
            match page.list.cast::<ITfCandidateListUIElementBehavior>() {
                Ok(behavior) => Some(behavior),
                Err(e) if e.code() == windows::Win32::Foundation::E_NOINTERFACE => None,
                Err(_) => return false,
            }
        };
        let accepted = match behavior {
            Some(behavior) => {
                // Do not retry with keys if a Behavior operation fails: the TIP
                // could already have changed state during SetSelection.
                let ok = unsafe { page.finalize(&behavior, index, || self.snapshot()) };
                self.sta.settle_focus_async("select_candidate_post");
                self.collect_commit(None);
                ok
            }
            None => {
                if !self.move_highlight(&mut page, index, &before) {
                    return false;
                }
                self.tap(key::space)
            }
        };
        // A dismissed UI by itself is not a commit. Partial selection must
        // actually advance the native composition; keep it available to Rime.
        let after = self.text.snapshot_utf8();
        let advanced = accepted
            && !after.is_empty()
            && (before != after || self.snapshot().is_some_and(|next| !page.same_page(&next)));
        if self.pending_commit.is_some() || advanced {
            self.pages = Default::default();
            true
        } else {
            false
        }
    }
}
