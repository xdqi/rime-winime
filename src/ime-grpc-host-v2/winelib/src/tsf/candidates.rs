//! Document-aware lookup and visible menu from tsf_candidates.rs (709ed4a).
use super::*;
use crate::{
    win_menu::{page_bounds, remove_display_padding},
    win_model::{Candidate, Menu},
};
use com::{ITfCandidateListUIElement, ITfDocumentMgr, ITfThreadMgrEx, ITfUIElementMgr, IUnknown};
const LIMIT: u32 = 256;

pub(super) fn same_document(a: &ITfDocumentMgr, b: &ITfDocumentMgr) -> com::Result<bool> {
    let left = a.cast::<IUnknown>()?;
    let right = b.cast::<IUnknown>()?;
    Ok(left.as_raw() == right.as_raw())
}

/// Each worker owns exactly one document. Some TIPs do not implement
/// GetDocumentMgr. Accept a unique unbound list, never a foreign document.
///
/// # Safety
/// Use live interfaces on their owning COM apartment with the thread
/// manager active for the duration of the call.
pub(super) unsafe fn find_candidate_list_ui_element(
    thread_mgr: &ITfThreadMgrEx,
    doc_mgr: &ITfDocumentMgr,
) -> com::Result<Option<ITfCandidateListUIElement>> {
    let uiem = thread_mgr.cast::<ITfUIElementMgr>()?;
    let elements = uiem.EnumUIElements()?;
    let mut fallback = None;
    let mut ambiguous = false;
    while let Some(element) = ui::next(&elements)? {
        let list = match element.cast::<ITfCandidateListUIElement>() {
            Ok(list) => list,
            Err(e) if e == 0x80004002u32 as i32 => continue,
            Err(e) => return Err(e),
        };
        if list.GetCount()? == 0 {
            continue;
        }
        match list.GetDocumentMgr() {
            Ok(owner) if same_document(&owner, doc_mgr)? => return Ok(Some(list)),
            Ok(_) => continue,
            Err(NOT_IMPL) => (),
            Err(hr) => return Err(hr),
        }
        if fallback.replace(list).is_some() {
            ambiguous = true;
        }
    }
    if ambiguous {
        return Ok(None);
    }
    Ok(fallback)
}

unsafe fn read_candidates(
    list: &ITfCandidateListUIElement,
    range: std::ops::Range<u32>,
) -> Option<Vec<Candidate>> {
    let mut candidates = Vec::new();
    for i in range {
        let label = list.GetString(i).ok()?;
        if !(1..=4096).contains(&label.len()) {
            return None;
        }
        let text = String::from_utf16(label.as_wide()).ok()?;
        candidates.push(Candidate {
            text,
            ..Default::default()
        });
    }
    remove_display_padding(&mut candidates);
    Some(candidates)
}

pub(super) struct Snapshot {
    pub list: ITfCandidateListUIElement,
    pub menu: Menu,
    count: u32,
    pages: Vec<u32>,
    pub offset: u32,
}
impl Snapshot {
    pub fn complete(&self) -> bool {
        self.pages.len() > 1
    }
    pub fn same_page(&self, other: &Self) -> bool {
        self.count == other.count
            && self.pages == other.pages
            && self.offset == other.offset
            && self.menu.page_no == other.menu.page_no
            && self.menu.candidates == other.menu.candidates
    }
    pub unsafe fn retains(&self, index: u32) -> bool {
        self.complete()
            && read(self.list.clone()).is_some_and(|now| {
                self.same_page(&now) && now.menu.highlighted_candidate_index == index as i32
            })
    }
}
pub(super) unsafe fn snapshot(manager: &ITfThreadMgrEx, doc: &ITfDocumentMgr) -> Option<Snapshot> {
    let list = find_candidate_list_ui_element(manager, doc).ok()??;
    read(list)
}
unsafe fn read(list: ITfCandidateListUIElement) -> Option<Snapshot> {
    let count = list.GetCount().ok()?;
    if !(1..=4096).contains(&count) {
        return None;
    }
    let current = list.GetCurrentPage().ok()?;
    let mut n = mem::new(0u32).ok()?;
    let mut starts = mem::vec![u32::MAX; LIMIT as usize].ok()?;
    if w::ITfCandidateListUIElement_GetPageIndex(list.as_raw(), starts.as_mut_ptr(), LIMIT, &mut *n)
        != 0
    {
        return None;
    }
    let pages = starts.get(..*n as usize)?;
    let (offset, end) = page_bounds(pages, current, count)?;
    let selection = list.GetSelection().ok()?.checked_sub(offset)?;
    if selection >= end - offset {
        return None;
    }
    let candidates = read_candidates(&list, offset..end)?;
    let size = (end - offset) as i32;
    let menu = Menu {
        candidates,
        page_size: size,
        page_no: i32::try_from(current).ok()?,
        is_last_page: pages.len() > 1 && end == count,
        highlighted_candidate_index: selection as i32,
        num_candidates: size,
        select_keys: String::new(),
    };
    Some(Snapshot {
        list,
        menu,
        count,
        pages: pages.to_vec(),
        offset,
    })
}
