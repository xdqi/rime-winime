//! Native TSF candidate snapshots. RPC indices are relative to the visible page;
//! TSF selection and Behavior indices are absolute within the UI element.
use windows::core::Interface;
use windows::Win32::UI::TextServices::{
    ITfCandidateListUIElement, ITfCandidateListUIElementBehavior, ITfDocumentMgr, ITfThreadMgr,
    ITfUIElement, ITfUIElementMgr,
};
use xkeysym::key;

#[cfg(not(ime_companion))]
pub use crate::backend::windows::menu_from_ui_element_mgr;
use crate::win_model::{Candidate, Menu};

/// Each worker owns exactly one document. Some TIPs do not implement
/// GetDocumentMgr. Accept a unique unbound list, never a foreign document.
pub unsafe fn find_candidate_list_ui_element(
    thread_mgr: &ITfThreadMgr,
    doc_mgr: Option<&ITfDocumentMgr>,
) -> Option<ITfCandidateListUIElement> {
    let uiem: ITfUIElementMgr = thread_mgr.cast().ok()?;
    let elements = uiem.EnumUIElements().ok()?;
    let mut fallback = None;
    let mut ambiguous = false;
    loop {
        let mut buf = [None::<ITfUIElement>];
        let mut fetched = 0;
        elements.Next(&mut buf, &mut fetched).ok()?;
        if fetched == 0 {
            break;
        }
        let Some(list) = buf[0]
            .as_ref()
            .and_then(|el| el.cast::<ITfCandidateListUIElement>().ok())
        else {
            continue;
        };
        if list.GetCount().unwrap_or(0) == 0 {
            continue;
        }
        if let (Some(want), Ok(owner)) = (doc_mgr, list.GetDocumentMgr()) {
            if &owner == want {
                return Some(list);
            }
            continue;
        }
        if fallback.replace(list).is_some() {
            ambiguous = true;
        }
    }
    if ambiguous {
        None
    } else {
        fallback
    }
}

pub(super) struct Snapshot {
    pub list: ITfCandidateListUIElement,
    pub menu: Menu,
    offset: u32,
    pub selection: Option<usize>,
}

impl Snapshot {
    pub fn same_page(&self, other: &Self) -> bool {
        self.list == other.list
            && self.offset == other.offset
            && self.menu.page_no == other.menu.page_no
            && self.menu.candidates == other.menu.candidates
    }
}

// Do not remove arbitrary whitespace. Some TIPs append one ASCII layout
// space to every display label, including symbols and abbreviated labels.
fn remove_display_padding(labels: &mut [Candidate]) {
    if labels.iter().all(|c| {
        c.text
            .strip_suffix(' ')
            .is_some_and(|t| !t.is_empty() && !t.ends_with(' '))
    }) {
        for c in labels {
            c.text.pop();
        }
    }
}

// A one-page table can just be a viewport (Sogou). Only use a complete,
// strictly increasing multi-page table as proof of page boundaries.
fn page_bounds(starts: &[u32], current: u32, count: u32) -> Option<(u32, u32)> {
    if starts.len() <= 1 {
        return Some((0, count));
    }
    if starts[0] != 0 || *starts.last()? >= count || !starts.windows(2).all(|p| p[0] < p[1]) {
        return None;
    }
    let current = current as usize;
    let start = *starts.get(current)?;
    Some((start, starts.get(current + 1).copied().unwrap_or(count)))
}

pub(super) unsafe fn snapshot(
    thread_mgr: &ITfThreadMgr,
    doc: Option<&ITfDocumentMgr>,
) -> Option<Snapshot> {
    let list = find_candidate_list_ui_element(thread_mgr, doc)?;
    let count = list.GetCount().ok()?;
    if count == 0 || count > i32::MAX as u32 {
        return None;
    }
    let current = list.GetCurrentPage().unwrap_or(0);
    let mut starts = [0u32; 256];
    let mut n = 0;
    let pages = if list.GetPageIndex(&mut starts, &mut n).is_ok() {
        starts.get(..n as usize)?
    } else {
        &[]
    };
    let (offset, end) = page_bounds(pages, current, count)?;
    let selection = list
        .GetSelection()
        .ok()
        .filter(|i| (offset..end).contains(i))
        .map(|i| (i - offset) as usize);
    let mut candidates = Vec::new();
    for i in offset..end {
        // Never compress the indices if a string cannot be read.
        candidates.push(Candidate {
            text: list.GetString(i).ok()?.to_string(),
            ..Default::default()
        });
    }
    remove_display_padding(&mut candidates);
    let size = (end - offset) as i32;
    let menu = Menu {
        candidates,
        page_size: size,
        page_no: i32::try_from(current).ok()?,
        is_last_page: pages.len() > 1 && end == count,
        highlighted_candidate_index: selection.unwrap_or(0) as i32,
        num_candidates: size,
        select_keys: String::new(),
    };
    Some(Snapshot {
        list,
        menu,
        offset,
        selection,
    })
}

#[cfg(not(ime_companion))]
pub(crate) unsafe fn native_menu(
    thread_mgr: &ITfThreadMgr,
    doc: Option<&ITfDocumentMgr>,
) -> Option<Menu> {
    Some(snapshot(thread_mgr, doc)?.menu)
}

pub unsafe fn highlighted_candidate_text(
    thread_mgr: &ITfThreadMgr,
    doc: Option<&ITfDocumentMgr>,
) -> Option<String> {
    let page = snapshot(thread_mgr, doc)?;
    Some(page.menu.candidates[page.selection?].text.clone())
}

pub unsafe fn candidate_text_at_index(
    thread_mgr: &ITfThreadMgr,
    doc: Option<&ITfDocumentMgr>,
    index: u32,
) -> Option<String> {
    Some(
        snapshot(thread_mgr, doc)?
            .menu
            .candidates
            .get(index as usize)?
            .text
            .clone(),
    )
}

pub unsafe fn select_candidate_by_index(
    thread_mgr: &ITfThreadMgr,
    doc: Option<&ITfDocumentMgr>,
    index: u32,
) -> bool {
    let Some(page) = snapshot(thread_mgr, doc) else {
        return false;
    };
    let Ok(behavior) = page.list.cast::<ITfCandidateListUIElementBehavior>() else {
        return false;
    };
    page.finalize(&behavior, index as usize, || snapshot(thread_mgr, doc))
}

impl Snapshot {
    pub(super) unsafe fn finalize(
        &self,
        behavior: &ITfCandidateListUIElementBehavior,
        index: usize,
        refresh: impl FnOnce() -> Option<Snapshot>,
    ) -> bool {
        if index >= self.menu.candidates.len()
            || behavior.SetSelection(self.offset + index as u32).is_err()
        {
            return false;
        }
        let Some(next) = refresh() else { return false };
        self.same_page(&next) && next.selection == Some(index) && behavior.Finalize().is_ok()
    }
}

/// Sogou publishes only the visible page and always reports GetCurrentPage=0.
/// Count observed changes once on key down, never on releases or context reads.
#[derive(Default)]
pub(super) struct PageState {
    number: i32,
    last: Option<i32>,
    capacity: i32,
}

impl PageState {
    pub fn observe(&mut self, code: u32, before: &Menu, after: &Menu) {
        let step = match code {
            key::Next | key::equal | key::Right | key::Down => 1,
            key::Prior | key::minus | key::Left | key::Up => -1,
            _ => return,
        };
        self.capacity = self.capacity.max(before.page_size).max(after.page_size);
        if before.page_no != 0 || after.page_no != 0 {
            self.number = after.page_no;
            self.last = after.is_last_page.then_some(after.page_no);
        } else if before.candidates != after.candidates {
            self.number = self.number.saturating_add(step).max(0);
            if step > 0 && after.num_candidates < self.capacity {
                self.last = Some(self.number);
            } else if self.last.is_some_and(|n| self.number > n) {
                self.last = None;
            }
        } else if matches!(code, key::Next | key::equal) {
            self.last = Some(self.number);
        }
    }

    pub fn apply(&self, menu: &mut Menu) {
        menu.page_size = menu.page_size.max(self.capacity);
        if menu.page_no == 0 {
            menu.page_no = self.number;
            menu.is_last_page |= self.last == Some(self.number);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(labels: &[&str]) -> Menu {
        let size = labels.len() as i32;
        Menu {
            page_size: size,
            num_candidates: size,
            candidates: labels
                .iter()
                .map(|s| Candidate {
                    text: (*s).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn full_list_offsets_are_not_local_selection_indices() {
        assert_eq!(page_bounds(&[0, 5, 10], 1, 13), Some((5, 10)));
        assert_eq!(page_bounds(&[0, 5, 10], 2, 13), Some((10, 13)));
        assert_eq!(page_bounds(&[0, 5, 10], 3, 13), None);
        assert_eq!(page_bounds(&[0, 4, 4], 1, 5), None);
        assert_eq!(page_bounds(&[0, 9], 0, 5), None);
        assert_eq!(page_bounds(&[0], 0, 5), Some((0, 5)));
    }

    #[test]
    fn only_uniform_single_display_padding_is_removed() {
        let mut page = menu(&["你 ", "👋 ", "a b "]);
        remove_display_padding(&mut page.candidates);
        assert_eq!(page, menu(&["你", "👋", "a b"]));
        for labels in [[" ", "ab "], ["ab ", "c"], ["a  ", "b "]] {
            let mut page = menu(&labels);
            remove_display_padding(&mut page.candidates);
            assert_eq!(page, menu(&labels));
        }
    }

    #[test]
    fn page_observation_distinguishes_arrow_from_failed_forward_navigation() {
        let mut pages = PageState::default();
        let first = menu(&["a", "b"]);
        let second = menu(&["c", "d"]);
        pages.observe(key::Right, &first, &first);
        let mut result = first.clone();
        pages.apply(&mut result);
        assert_eq!(result, first);
        pages.observe(key::equal, &first, &second);
        pages.observe(key::Next, &second, &second);
        let mut result = second.clone();
        pages.apply(&mut result);
        pages.apply(&mut result);
        assert_eq!(result.page_no, 1);
        assert!(result.is_last_page);
        pages.observe(key::minus, &second, &first);
        let mut result = first.clone();
        pages.apply(&mut result);
        assert_eq!(result, first);
        pages.observe(key::Next, &first, &second);
        let mut last = menu(&["e"]);
        pages.observe(key::Next, &second, &last);
        pages.apply(&mut last);
        assert_eq!(
            (last.page_no, last.page_size, last.num_candidates),
            (2, 2, 1)
        );
        assert!(last.is_last_page);
    }
}
