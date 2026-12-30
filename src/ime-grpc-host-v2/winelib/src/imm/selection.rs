//! Select by the IME's current highlight, never by typing a candidate number.

use super::context::GCS_COMPSTR;
use super::Session;
use crate::win_model::KeyEvent;
use xkeysym::key as xk;

impl Session {
    fn press(&mut self, keycode: u32) -> Result<bool, String> {
        self.key(KeyEvent {
            keycode,
            modifier: 0,
        })
    }

    pub(crate) fn select(&mut self, index: u32) -> Result<bool, String> {
        self.pump()?;
        let Some(mut menu) = self.menu()? else {
            return Ok(false);
        };
        if index as usize >= menu.candidates.len() || self.pending.is_some() {
            return Ok(false);
        }
        let target = index as i32;
        while menu.highlighted_candidate_index != target {
            let current = menu.highlighted_candidate_index;
            let (horizontal, vertical, step) = if current < target {
                (xk::Right, xk::Down, 1)
            } else {
                (xk::Left, xk::Up, -1)
            };
            // Only try the other axis when the first left the highlight in
            // place. A page change or unexpected movement invalidates index.
            for arrow in [horizontal, vertical] {
                self.press(arrow)?;
                let Some(next) = self.menu()? else {
                    return Ok(false);
                };
                if next.page_no != menu.page_no
                    || next.candidates != menu.candidates
                    || self.pending.is_some()
                {
                    return Ok(false);
                }
                if next.highlighted_candidate_index == current + step {
                    menu = next;
                    break;
                }
                if next.highlighted_candidate_index != current || arrow == vertical {
                    return Ok(false);
                }
            }
        }

        let before = self.text(GCS_COMPSTR)?;
        let accepted = self.press(xk::space)?;
        if self.pending.is_some() {
            return Ok(true);
        }
        let after = self.text(GCS_COMPSTR)?;
        if !accepted || after.is_none() {
            // A dismissed list is not proof of a commit.
            return Ok(false);
        }
        if before != after || self.menu()?.as_ref() != Some(&menu) {
            // A partial selection advanced composition. Do not submit it.
            return Ok(true);
        }
        // Only an accepted Space with exactly unchanged state permits Return.
        self.press(xk::Return)?;
        Ok(self.pending.is_some())
    }
}
