//! Snapshot the public HIMC buffers while they still belong to this STA.

use super::{allocation, Session};
use super::w::{self, mem};
use crate::win_model::{Candidate, Composition, Context, Menu};
use std::ptr;

pub(super) const GCS_COMPSTR: u32 = 0x0008;
pub(super) const GCS_RESULTSTR: u32 = 0x0800;
const GCS_COMPATTR: u32 = 0x0010;
const GCS_CURSORPOS: u32 = 0x0080;
const ATTR_TARGET_CONVERTED: u8 = 1;
const ATTR_TARGET_NOTCONVERTED: u8 = 3;
// Bound individual foreign size reports before reserving scarce PE32 space.
const MAX_BUFFER_BYTES: u32 = 16 * 1024 * 1024;

// Window callbacks can re-enter while Session is mutably borrowed by a DDI
// call. Snapshot using the copied handle, never a pointer back to Session.
pub(super) fn read_text(himc: w::HIMC, index: u32) -> Result<Option<mem::Vec<u16>>, String> {
    let size = unsafe { w::ImmGetCompositionStringW(himc, index, ptr::null_mut(), 0) };
    if size <= 0 {
        return Ok(None);
    }
    if size as u32 > MAX_BUFFER_BYTES || size & 1 != 0 {
        return Err(format!("invalid IMM string size: {size}"));
    }
    let mut units = mem::vec![0u16; size as usize / 2].map_err(allocation)?;
    let copied =
        unsafe { w::ImmGetCompositionStringW(himc, index, units.as_mut_ptr().cast(), size as u32) };
    if copied <= 0 {
        return Ok(None);
    }
    if copied > size || copied & 1 != 0 {
        return Err(format!("invalid IMM string length: {copied}"));
    }
    units.truncate(copied as usize / 2);
    Ok(Some(units))
}

impl Session {
    pub(crate) fn context(&mut self) -> Result<Context, String> {
        self.pump()?;
        let composition = self.composition()?;
        let mut menu = self.menu()?;
        if let Some(menu) = &mut menu {
            self.pages.apply(menu);
        }
        Ok(Context {
            composition,
            menu,
            ..Default::default()
        })
    }

    pub(super) fn text(&self, index: u32) -> Result<Option<mem::Vec<u16>>, String> {
        read_text(self.himc, index)
    }

    fn composition(&self) -> Result<Option<Composition>, String> {
        let Some(units) = self.text(GCS_COMPSTR)? else {
            return Ok(None);
        };
        let cursor =
            unsafe { w::ImmGetCompositionStringW(self.himc, GCS_CURSORPOS, ptr::null_mut(), 0) };
        // GCS_COMPATTR has one byte per UTF-16 unit, not per UTF-8 byte.
        let mut attrs = mem::vec![0u8; units.len()].map_err(allocation)?;
        let n = unsafe {
            w::ImmGetCompositionStringW(
                self.himc,
                GCS_COMPATTR,
                attrs.as_mut_ptr().cast(),
                attrs.len() as u32,
            )
        };
        let attrs = attrs.get(..n.max(0) as usize).unwrap_or_default();
        let target = |attr: &u8| matches!(*attr, ATTR_TARGET_CONVERTED | ATTR_TARGET_NOTCONVERTED);
        let start = attrs.iter().position(target).unwrap_or(0);
        let end = attrs
            .iter()
            .rposition(target)
            .map_or(units.len(), |i| i + 1);
        let preedit = String::from_utf16_lossy(&units);
        Ok(Some(Composition {
            length: preedit.len() as i32,
            cursor_pos: byte_offset(&units, usize::try_from(cursor).unwrap_or(units.len())),
            sel_start: byte_offset(&units, start),
            sel_end: byte_offset(&units, end),
            preedit,
        }))
    }

    pub(super) fn menu(&self) -> Result<Option<Menu>, String> {
        let size = unsafe { w::ImmGetCandidateListW(self.himc, 0, ptr::null_mut(), 0) };
        if (size as usize) < size_of::<w::CANDIDATELIST>() {
            return Ok(None);
        }
        if size > MAX_BUFFER_BYTES {
            return Err(format!("invalid IMM candidate buffer size: {size}"));
        }
        // DWORD alignment is required by both the header and the offset table.
        let mut words = mem::vec![0u32; size.div_ceil(4) as usize].map_err(allocation)?;
        let copied =
            unsafe { w::ImmGetCandidateListW(self.himc, 0, words.as_mut_ptr().cast(), size) };
        if copied == 0 || copied > size {
            return Ok(None);
        }
        Ok(decode(&words, copied as usize))
    }
}

fn byte_offset(units: &[u16], index: usize) -> i32 {
    let mut end = index.min(units.len());
    // An offset between surrogate halves is not a UTF-8 boundary.
    if end > 0
        && end < units.len()
        && matches!(units[end - 1], 0xd800..=0xdbff)
        && matches!(units[end], 0xdc00..=0xdfff)
    {
        end -= 1;
    }
    String::from_utf16_lossy(&units[..end]).len() as i32
}

fn decode(words: &[u32], copied: usize) -> Option<Menu> {
    const HEADER: usize = std::mem::offset_of!(w::CANDIDATELIST, dwOffset) / 4;
    if copied > std::mem::size_of_val(words) {
        return None;
    }
    let header = &words[..copied / 4];
    let count = *header.get(2)? as usize;
    let selection = *header.get(3)? as usize;
    let start = *header.get(4)? as usize;
    let size = *header.get(5)? as usize;
    if count == 0 {
        return None;
    }
    let size = if size == 0 { count } else { size };
    // Some IMEs expose the full list; others expose a zero-padded table
    // containing only the current page, even for a nonzero page start.
    let first = if start < count { start } else { 0 };
    let end = first + size.min(count - first);
    let base = HEADER + header.get(HEADER..)?.iter().position(|&word| word != 0)?;
    let offsets = header.get(base..base.checked_add(count)?)?;
    // SAFETY: all words are initialized, DWORD alignment suffices for u16,
    // and the view cannot include the rounded allocation's unused last bytes.
    let units = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u16>(), copied / 2) };
    let mut candidates = Vec::new();
    for &offset in &offsets[first..end] {
        let offset = offset as usize;
        if offset < (base + count) * 4 || offset & 1 != 0 {
            // Never compact a broken list: it would change selection indices.
            return None;
        }
        let text = units.get(offset / 2..)?;
        let len = text.iter().position(|&ch| ch == 0)?;
        candidates.push(Candidate {
            text: String::from_utf16_lossy(&text[..len]),
            ..Default::default()
        });
    }
    let selected = selection.checked_sub(start).unwrap_or(selection);
    Some(Menu {
        page_size: size.try_into().ok()?,
        page_no: (start / size).try_into().ok()?,
        is_last_page: end == count && (start != 0 || count < size),
        highlighted_candidate_index: if selected < candidates.len() {
            selected as i32
        } else {
            0
        },
        num_candidates: candidates.len().try_into().ok()?,
        candidates,
        ..Default::default()
    })
}

// A page-only IME may always report dwPageStart = 0. Count observed page
// transitions, not presses or snapshot polls, and prefer explicit offsets.
#[derive(Default)]
pub(super) struct PageState {
    number: i32,
    last: Option<i32>,
}

impl PageState {
    pub(super) fn navigate(&mut self, before: &Menu, after: Option<&Menu>, delta: i32) {
        let Some(after) = after else {
            *self = Self::default();
            return;
        };
        if before.page_no != 0 || after.page_no != 0 {
            self.number = after.page_no;
            self.last = after.is_last_page.then_some(after.page_no);
        } else if before.candidates != after.candidates {
            self.number = self.number.saturating_add(delta).max(0);
            if after.is_last_page || after.num_candidates < before.page_size && delta > 0 {
                self.last = Some(self.number);
            } else if self.last.is_some_and(|n| n < self.number) {
                self.last = None;
            }
        } else if delta > 0 {
            self.last = Some(self.number);
        }
    }

    fn apply(&self, menu: &mut Menu) {
        if menu.page_no == 0 {
            menu.page_no = self.number;
            menu.is_last_page |= self.last == Some(self.number);
        }
    }
}
