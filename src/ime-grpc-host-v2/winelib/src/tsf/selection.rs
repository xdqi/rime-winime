//! Choose exactly one confirmation route before mutating the TIP.
use super::*;
use com::ITfCandidateListUIElementBehavior as Behavior;
const WETYPE: u128 = 0x86598fb9_66a2_463e_b9c2_aeb906d477ad;

impl Session {
    pub fn select(&mut self, index: u32) -> Result<bool, String> {
        self.pump_edits();
        self.collect();
        let ui = &self.host.state.ui;
        let preparing = ui.activity.revision();
        let watch = ui.watch();
        let Some(page) = self.page() else {
            return Ok(false);
        };
        if self.pending.is_some()
            || index as usize >= page.menu.candidates.len()
            || self.editor.pending()
        {
            return Ok(false);
        }
        let before = self.editor.text();
        // The Windows adapter also excludes WeType: Finalize can leave the
        // external engine composing even after a successful text insertion.
        let behavior = if self.host.state.tip == WETYPE {
            None
        } else {
            match page.list.cast::<Behavior>() {
                Ok(b) => Some(b),
                Err(e) if e == 0x80004002u32 as i32 => None,
                Err(e) => return Err(format!("QI(candidate behavior): {e:#x}")),
            }
        };
        if !unsafe { self.focused_document() } || preparing != ui.activity.revision() {
            return Ok(false);
        }
        let result = if let Some(behavior) = behavior {
            let watch = watch.filter(|_| {
                self.readiness.is_some() && self.editor.is_composing() && page.complete()
            });
            let capture = self.paste.as_ref().filter(|_| self.editor.is_composing());
            if capture.is_some_and(|edit| !edit.begin())
                || !unsafe { self.focused_document() }
                || preparing != ui.activity.revision()
            {
                return Ok(false);
            }
            let advanced =
                unsafe { self.native_selection(&page, &behavior, index, &before, watch) };
            let edit = if !self.editor.is_composing()
                && !self.editor.pending()
                && unsafe { self.focused_document() }
            {
                capture.map(paste::Target::take).transpose()?.flatten()
            } else {
                None
            };
            self.collect_with_edit(edit);
            self.pending.is_some() || advanced
        } else {
            self.select_by_key(index, page.menu, before)?
        };
        if result {
            self.pages = Default::default();
        }
        Ok(result)
    }

    unsafe fn native_selection(
        &self,
        page: &candidates::Snapshot,
        behavior: &Behavior,
        index: u32,
        before: &str,
        watch: Option<ui::Watch>,
    ) -> bool {
        let ui = &self.host.state.ui;
        let prior = ui.activity.revision();
        let hr = w::ITfCandidateListUIElementBehavior_SetSelection(
            behavior.as_raw(),
            page.offset + index,
        );
        let written = ui.activity.revision();
        // Some TIPs close the sole registration synchronously on SetSelection.
        // A missing menu alone is not proof of either selection or commit.
        let ended = watch.is_some_and(|w| ui.ended(w));
        let verified = if ended {
            hr == 0
                && written.wrote_without_ending_since(prior)
                && self.editor.is_composing()
                && page.retains(index)
        } else if hr == 0 && watch.is_none_or(|w| ui.live(w)) {
            // A successful SetSelection may only enqueue the highlight edit.
            // Give that edit one bounded turn, then verify the same registration,
            // canonical object, page, focus and selection before finalizing once.
            self.pump_edits();
            if self.editor.pending() || page.menu.highlighted_candidate_index != index as i32 {
                std::thread::sleep(readiness::FULL_WAIT);
                self.pump_edits();
            }
            let settled = ui.activity.revision();
            self.page().is_some_and(|next| {
                let identity = |p: &candidates::Snapshot| p.list.cast::<com::IUnknown>();
                let (Ok(first), Ok(now)) = (identity(page), identity(&next)) else {
                    return false;
                };
                first.as_raw() == now.as_raw()
                    && page.same_page(&next)
                    && next.menu.highlighted_candidate_index == index as i32
                    && self.focused_document()
                    && watch.is_none_or(|w| ui.live(w))
                    && settled == ui.activity.revision()
                    && self.editor.is_composing()
                    && !self.editor.pending()
                    && w::ITfCandidateListUIElementBehavior_Finalize(behavior.as_raw()) == 0
            })
        } else {
            false
        };
        self.pump_edits();
        std::thread::sleep(readiness::FULL_WAIT);
        self.pump_edits();
        if !verified || !self.focused_document() || self.editor.pending() {
            return false;
        }
        if ended {
            return watch.is_some_and(|w| ui.ended(w))
                && written == ui.activity.revision()
                && page.retains(index)
                && written == ui.activity.revision()
                && self.editor.is_composing()
                && !self.editor.text().is_empty();
        }
        let after = self.editor.text();
        !after.is_empty()
            && (before != after || self.page().is_some_and(|next| !page.same_page(&next)))
    }
}
