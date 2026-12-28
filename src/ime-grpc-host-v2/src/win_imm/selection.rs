//! Move the native highlight and confirm only while the same page remains active.

use super::{imm_ops, messages, ImmRimeAdapter};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};

impl ImmRimeAdapter {
    pub(super) async fn select_on_page(&mut self, session_id: usize, index: usize) -> bool {
        let Some(session) = self.active_session_mut(session_id) else {
            return false;
        };
        messages::harvest_window_messages(session, "before_selection");
        let Some(mut menu) = imm_ops::get_candidate_list(session.himc) else {
            return false;
        };
        if index >= menu.candidates.len() || session.pending_commit.is_some() {
            return false;
        }
        let target = index as i32;
        tracing::info!(session_id, index, "select_candidate");

        // Numeric keys can extend the input (e.g. a calculator), and Return
        // can commit raw input. Move the *IME's* highlight and verify every
        // step before confirming. Some lists use vertical navigation only.
        while menu.highlighted_candidate_index != target {
            let current = menu.highlighted_candidate_index;
            let (horizontal, vertical, step) = if current < target {
                (VK_RIGHT, VK_DOWN, 1)
            } else {
                (VK_LEFT, VK_UP, -1)
            };
            for arrow in [horizontal, vertical] {
                self.process_vk(session_id, arrow, 0, false).await;
                let session = &self.sessions[&session_id];
                let Some(next) = imm_ops::get_candidate_list(session.himc) else {
                    return false;
                };
                if next.candidates != menu.candidates || session.pending_commit.is_some() {
                    return false;
                }
                if next.highlighted_candidate_index == current + step {
                    menu = next;
                    break;
                }
                if next.highlighted_candidate_index != current || arrow == vertical {
                    return false;
                }
            }
        }

        let before =
            imm_ops::get_composition_string(self.sessions[&session_id].himc).map(|c| c.text);
        let accepted = self.process_vk(session_id, VK_SPACE, 0, false).await;
        let session = &self.sessions[&session_id];
        if session.pending_commit.is_some() {
            return true;
        }
        let after = imm_ops::get_composition_string(session.himc).map(|c| c.text);
        let remaining = imm_ops::get_candidate_list(session.himc);
        if !accepted || after.is_none() {
            // A dismissed list is not proof of a commit (nor is stale GCS_RESULTSTR).
            return false;
        }
        if before != after || remaining.as_ref() != Some(&menu) {
            // A partial selection advanced composition. Let the user finish it.
            return true;
        }
        // Two-stage confirmation: Space was consumed but left exactly the
        // same composition, candidates and selected item in place.
        self.process_vk(session_id, VK_RETURN, 0, false).await;
        self.sessions[&session_id].pending_commit.is_some()
    }
}
