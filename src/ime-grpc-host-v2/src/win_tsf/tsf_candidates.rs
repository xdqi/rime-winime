//! Native TSF candidate snapshots. RPC indices are relative to the visible page;
//! TSF selection and Behavior indices are absolute within the UI element.
use windows::core::{Interface, HRESULT};
use windows::Win32::Foundation::{E_INVALIDARG, S_OK};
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
///
/// # Safety
/// Use live interfaces on their owning COM apartment with the thread
/// manager active for the duration of the call.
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
    // A single viewport cannot identify a page once the UI has ended.
    layout: Option<(u32, Box<[u32]>)>,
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
    // Keep the existing display fallbacks, but only trust S_OK for proving
    // identity after dismissal. The generated Result wrappers erase S_FALSE.
    let vt = list.vtable();
    let ptr = list.as_raw();
    let (mut count, mut current, mut n) = (0, 0, 0);
    let count_status = (vt.GetCount)(ptr, &mut count);
    if count_status.is_err() || count == 0 || count > i32::MAX as u32 {
        return None;
    }
    let current_status = (vt.GetCurrentPage)(ptr, &mut current);
    if current_status.is_err() {
        current = 0;
    }
    let mut starts = [0u32; 256];
    let page_status = (vt.GetPageIndex)(ptr, starts.as_mut_ptr(), starts.len() as u32, &mut n);
    let pages = if page_status.is_ok() {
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
    let (candidates, labels_ok) = read_candidates(&list, offset..end)?;
    let complete = pages.len() > 1
        && count_status == S_OK
        && current_status == S_OK
        && page_status == S_OK
        && labels_ok;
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
        layout: complete.then(|| (count, pages.into())),
    })
}

unsafe fn read_candidates(
    list: &ITfCandidateListUIElement,
    range: std::ops::Range<u32>,
) -> Option<(Vec<Candidate>, bool)> {
    let mut candidates = Vec::new();
    let mut labels_ok = true;
    for i in range {
        // Like GetString, start with a null BSTR and take ownership only on
        // success. A failed read must never compress the candidate indices.
        let mut text = std::mem::MaybeUninit::new(windows::core::BSTR::default());
        let status = (list.vtable().GetString)(list.as_raw(), i, &mut text);
        if status.is_err() {
            return None;
        }
        let text = text.assume_init().to_string();
        labels_ok &= status == S_OK && !text.is_empty();
        candidates.push(Candidate {
            text,
            ..Default::default()
        });
    }
    remove_display_padding(&mut candidates);
    Some((candidates, labels_ok))
}

#[cfg(not(ime_companion))]
pub(crate) unsafe fn native_menu(
    thread_mgr: &ITfThreadMgr,
    doc: Option<&ITfDocumentMgr>,
) -> Option<Menu> {
    Some(snapshot(thread_mgr, doc)?.menu)
}

/// Read the highlighted candidate on the current page.
///
/// # Safety
/// Use live interfaces on their owning COM apartment with the thread
/// manager active for the duration of the call.
pub unsafe fn highlighted_candidate_text(
    thread_mgr: &ITfThreadMgr,
    doc: Option<&ITfDocumentMgr>,
) -> Option<String> {
    let page = snapshot(thread_mgr, doc)?;
    Some(page.menu.candidates[page.selection?].text.clone())
}

/// Read a candidate by page-relative index.
///
/// # Safety
/// Use live interfaces on their owning COM apartment with the thread
/// manager active for the duration of the call.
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

/// Select and finalize a candidate by page-relative index.
///
/// # Safety
/// Use live interfaces on their owning COM apartment with the thread
/// manager active for the duration of the call.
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
    page.set_selection(&behavior, index as usize).is_ok()
        && page.finalize_current(&behavior, index as usize, snapshot(thread_mgr, doc))
}

impl Snapshot {
    pub(super) unsafe fn set_selection(
        &self,
        behavior: &ITfCandidateListUIElementBehavior,
        index: usize,
    ) -> HRESULT {
        if index >= self.menu.candidates.len() {
            return E_INVALIDARG;
        }
        // The generated Result<()> wrapper erases the difference between
        // S_OK and S_FALSE. Only S_OK can attest to a self-closing choice.
        (behavior.vtable().SetSelection)(behavior.as_raw(), self.offset + index as u32)
    }

    pub(super) unsafe fn finalize_current(
        &self,
        behavior: &ITfCandidateListUIElementBehavior,
        index: usize,
        next: Option<Snapshot>,
    ) -> bool {
        let Some(next) = next else { return false };
        self.same_page(&next) && next.selection == Some(index) && behavior.Finalize().is_ok()
    }

    pub(super) fn has_full_layout(&self) -> bool {
        self.layout.is_some()
    }

    // A retained COM reference is not an immutable snapshot. Some TIPs reuse
    // its contents on cancellation and even report selection 0 on an empty list.
    pub(super) unsafe fn retains_choice(&self, index: usize) -> bool {
        let Some((count, pages)) = &self.layout else {
            return false;
        };
        let list = &self.list;
        let vt = list.vtable();
        let ptr = list.as_raw();
        let mut starts = [0u32; 256];
        let (mut total, mut current, mut n, mut selected) = (0, u32::MAX, 0, u32::MAX);
        let end = self.offset + self.menu.candidates.len() as u32;
        index < self.menu.candidates.len()
            && (vt.GetCount)(ptr, &mut total) == S_OK
            && total == *count
            && (vt.GetCurrentPage)(ptr, &mut current) == S_OK
            && current == self.menu.page_no as u32
            && (vt.GetPageIndex)(ptr, starts.as_mut_ptr(), starts.len() as u32, &mut n) == S_OK
            && starts.get(..n as usize) == Some(pages.as_ref())
            && (vt.GetSelection)(ptr, &mut selected) == S_OK
            && selected == self.offset + index as u32
            && read_candidates(list, self.offset..end)
                .is_some_and(|(labels, ok)| ok && labels == self.menu.candidates)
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

    use windows::core::{implement, Result, BSTR, GUID};
    use windows::Win32::Foundation::{BOOL, E_NOTIMPL};
    use windows::Win32::UI::TextServices::{ITfCandidateListUIElement_Impl, ITfUIElement_Impl};

    #[implement(ITfCandidateListUIElement)]
    struct RetainedList;

    impl ITfUIElement_Impl for RetainedList_Impl {
        fn GetDescription(&self) -> Result<BSTR> {
            Err(E_NOTIMPL.into())
        }
        fn GetGUID(&self) -> Result<GUID> {
            Err(E_NOTIMPL.into())
        }
        fn Show(&self, _: BOOL) -> Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn IsShown(&self) -> Result<BOOL> {
            Ok(false.into())
        }
    }

    impl ITfCandidateListUIElement_Impl for RetainedList_Impl {
        fn GetUpdatedFlags(&self) -> Result<u32> {
            Err(E_NOTIMPL.into())
        }
        fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
            Err(E_NOTIMPL.into())
        }
        fn GetCount(&self) -> Result<u32> {
            Ok(5)
        }
        fn GetSelection(&self) -> Result<u32> {
            Ok(3)
        }
        fn GetString(&self, index: u32) -> Result<BSTR> {
            match index {
                2 => Ok("c".into()),
                3 => Ok("d".into()),
                _ => Err(E_INVALIDARG.into()),
            }
        }
        fn GetPageIndex(&self, dest: *mut u32, size: u32, count: *mut u32) -> Result<()> {
            if size < 3 || dest.is_null() || count.is_null() {
                return Err(E_INVALIDARG.into());
            }
            unsafe {
                dest.copy_from_nonoverlapping([0, 2, 4].as_ptr(), 3);
                *count = 3;
            }
            Ok(())
        }
        fn SetPageIndex(&self, _: *const u32, _: u32) -> Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn GetCurrentPage(&self) -> Result<u32> {
            Ok(1)
        }
    }

    #[test]
    fn retained_choice_requires_the_original_layout_labels_and_absolute_index() {
        let mut page = Snapshot {
            list: RetainedList.into(),
            menu: Menu {
                page_no: 1,
                ..menu(&["c", "d"])
            },
            offset: 2,
            selection: Some(0),
            layout: Some((5, Box::new([0, 2, 4]))),
        };
        unsafe {
            assert!(page.retains_choice(1));
            assert!(!page.retains_choice(0));
            page.menu.candidates[0].text = "different".into();
            assert!(!page.retains_choice(1));
            page.menu.candidates[0].text = "c".into();
            page.layout = Some((5, Box::new([0, 2, 3])));
            assert!(!page.retains_choice(1));
            page.layout = None;
            assert!(!page.retains_choice(1));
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
