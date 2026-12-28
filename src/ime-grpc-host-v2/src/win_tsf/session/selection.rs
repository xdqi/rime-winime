//! Confirm a candidate on the observed page using one native selection path.

use super::TsfSession;
use crate::win_model::KeyEvent;
use crate::win_tsf::{tip_policy, tsf_candidates};
use windows::core::Interface;
use windows::Win32::Foundation::S_OK;
use windows::Win32::UI::TextServices::ITfCandidateListUIElementBehavior;
use xkeysym::key;

#[derive(PartialEq, Eq)]
enum ListState {
    Live,
    Ended,
    Unknown,
}

#[derive(Clone, Copy)]
struct ListWatch {
    id: u32,
    next: u32,
}

impl TsfSession {
    // EnumUIElements snapshots this registry on our STA. Capture the sole ID
    // before any COM reads, without calling QueryInterface or AddRef under lock.
    fn watch_list(&self) -> Option<ListWatch> {
        if !self.sta.ui_less || !self.text.is_composing() {
            return None;
        }
        let state = &self.sta.state;
        let next = *state.next_ui_element_id.try_lock().ok()?;
        let entries = state.ui_elements.try_lock().ok()?;
        let [(id, _)] = entries.as_slice() else {
            return None;
        };
        (next != u32::MAX).then_some(ListWatch { id: *id, next })
    }

    fn list_state(&self, watch: ListWatch) -> ListState {
        let state = &self.sta.state;
        let Ok(next) = state.next_ui_element_id.try_lock() else {
            return ListState::Unknown;
        };
        let Ok(entries) = state.ui_elements.try_lock() else {
            return ListState::Unknown;
        };
        if entries.iter().any(|(id, _)| *id == watch.id) {
            // An auxiliary element does not invalidate a still-live list.
            ListState::Live
        } else if entries.is_empty() && *next == watch.next {
            // No replacement, even a transient one, since the original snapshot.
            ListState::Ended
        } else {
            ListState::Unknown
        }
    }

    fn select_with_behavior(
        &mut self,
        page: &tsf_candidates::Snapshot,
        behavior: &ITfCandidateListUIElementBehavior,
        index: usize,
        before: &str,
        watch: Option<ListWatch>,
    ) -> bool {
        let prior = self.sta.state.activity.revision();
        let status = unsafe { page.set_selection(behavior, index) };
        let dispatched = self.sta.state.activity.revision();
        // Check the registry before refreshing. A failed snapshot is not closure.
        let state = watch.map(|next| self.list_state(next));
        let verified = match state {
            Some(ListState::Ended) => {
                status == S_OK
                    && dispatched.wrote_without_ending_since(prior)
                    && self.text.is_composing()
                    && unsafe { page.retains_choice(index) }
            }
            Some(ListState::Unknown) => false,
            _ if status.is_err() => false,
            _ => {
                let current = self.snapshot();
                watch.is_none_or(|next| self.list_state(next) == ListState::Live)
                    && unsafe { page.finalize_current(behavior, index, current) }
            }
        };
        self.sta.settle_focus_async("select_candidate_post");
        if !verified {
            return false;
        }
        if let (Some(ListState::Ended), Some(next)) = (state, watch) {
            // A click on the highlight can rewrite identical composing text.
            // Require the same choice and no further edits through settling.
            return self.list_state(next) == ListState::Ended
                && self.sta.state.activity.revision() == dispatched
                && unsafe { page.retains_choice(index) }
                && self.sta.state.activity.revision() == dispatched
                && self.text.is_composing()
                && !self.text.snapshot_utf8().is_empty();
        }
        self.advanced(page, before)
    }

    fn advanced(&self, page: &tsf_candidates::Snapshot, before: &str) -> bool {
        let after = self.text.snapshot_utf8();
        !after.is_empty()
            && (before != after || self.snapshot().is_some_and(|next| !page.same_page(&next)))
    }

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
        self.sta.pump_thread_messages("select_candidate_pre");
        self.collect_commit(None);
        let watch = self.watch_list();
        let preparing = self.sta.state.activity.revision();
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
        let advanced = match behavior {
            Some(behavior) => {
                let watch = watch.filter(|_| page.has_full_layout());
                // Page reads and QueryInterface may have reentered the document.
                if watch.is_some_and(|w| {
                    self.list_state(w) != ListState::Live
                        || self.sta.state.activity.revision() != preparing
                }) {
                    return false;
                }
                let advanced = self.select_with_behavior(&page, &behavior, index, &before, watch);
                // Retained list reads can also invoke edit callbacks.
                self.collect_commit(None);
                advanced
            }
            None => {
                if !self.move_highlight(&mut page, index, &before) {
                    return false;
                }
                self.tap(key::space) && self.advanced(&page, &before)
            }
        };
        // Actual native output takes precedence even if verification failed.
        if self.pending_commit.is_some() || advanced {
            self.pages = Default::default();
            true
        } else {
            false
        }
    }
}
