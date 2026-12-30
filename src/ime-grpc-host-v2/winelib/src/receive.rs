//! Copy while PE storage is still valid. A failed copy is not an acceptance.
use crate::abi;
use crate::guest::{Candidate as Row, Snapshot, Text};
use crate::win_model::{Candidate, Composition, Context, Menu};
use std::{
    cell::{Cell, OnceCell},
    mem::size_of,
    str,
};
use winelib::Ptr32;

#[cfg(test)]
mod tests;

// Check the guest extent *before* widening. A valid ELF64 extent may wrap
// at the PE32 boundary. Numeric checks cannot prove a pointer is readable.
unsafe fn slice<'a, T>(ptr: Ptr32<T>, count: u32) -> Result<&'a [T], i32> {
    let bytes = (count as usize)
        .checked_mul(size_of::<T>())
        .ok_or(abi::INVALID)?;
    if bytes > i32::MAX as usize || ptr.addr().checked_add(bytes as u32).is_none() {
        return Err(abi::INVALID);
    }
    unsafe { abi::checked_slice(ptr.as_ptr(), count as usize) }
}

impl Text {
    unsafe fn read(&self) -> Result<Option<&str>, i32> {
        if self.data.is_null() && self.len == 0 {
            return Ok(None);
        }
        let data = unsafe { slice(self.data, self.len)? };
        str::from_utf8(data).map(Some).map_err(|_| abi::INVALID)
    }
}

#[derive(Debug, PartialEq)]
pub enum Owned {
    Context(Context),
    Commit(Option<String>),
}

unsafe fn copy(view: &Snapshot, op: u32) -> Result<Owned, i32> {
    if op == abi::COMMIT {
        return match (view.flags, unsafe { view.commit.read()? }) {
            (0, None) => Ok(Owned::Commit(None)),
            (abi::HAS_COMMIT, Some(s)) => Ok(Owned::Commit(Some(s.to_owned()))),
            _ => Err(abi::INVALID),
        };
    }
    let text = |s: &Text| unsafe { s.read() }.map(|s| s.unwrap_or_default().to_owned());
    if op != abi::CONTEXT
        || view.flags & !(abi::HAS_COMPOSITION | abi::HAS_MENU | abi::LAST_PAGE) != 0
    {
        return Err(abi::INVALID);
    }
    let mut context = Context {
        commit_text_preview: text(&view.preview)?,
        ..Default::default()
    };
    if view.flags & abi::HAS_COMPOSITION != 0 {
        context.composition = Some(Composition {
            preedit: text(&view.preedit)?,
            length: view.length,
            cursor_pos: view.cursor,
            sel_start: view.start,
            sel_end: view.end,
        });
    }
    if view.flags & abi::HAS_MENU != 0 {
        if view.count > 4096 {
            return Err(abi::INVALID);
        }
        let source: &[Row] = unsafe { slice(view.items, view.count)? };
        let mut candidates = Vec::new();
        candidates
            .try_reserve_exact(source.len())
            .map_err(|_| abi::INVALID)?;
        for c in source {
            candidates.push(Candidate {
                text: text(&c.text)?,
                comment: text(&c.comment)?,
                quality: c.quality,
            });
        }
        context.menu = Some(Menu {
            candidates,
            page_size: view.page_size,
            page_no: view.page,
            is_last_page: view.flags & abi::LAST_PAGE != 0,
            highlighted_candidate_index: view.highlight,
            num_candidates: view.total,
            select_keys: text(&view.select_keys)?,
        });
    } else if view.count != 0 || view.flags & abi::LAST_PAGE != 0 {
        return Err(abi::INVALID);
    }
    Ok(Owned::Context(context))
}

pub struct Receiver<'a> {
    op: u32,
    accept: &'a dyn Fn() -> bool,
    called: Cell<bool>,
    accepted: Cell<bool>,
    value: OnceCell<Owned>,
}

impl<'a> Receiver<'a> {
    pub fn new(op: u32, accept: &'a dyn Fn() -> bool) -> Self {
        Self {
            op,
            accept,
            called: Cell::new(false),
            accepted: Cell::new(false),
            value: OnceCell::new(),
        }
    }

    /// # Safety
    /// All in-range pointers must refer to initialized, immutable PE32 data
    /// for this callback only, including nested strings and candidate rows.
    pub unsafe fn observe(&self, snapshot: Ptr32<Snapshot>) -> i32 {
        if self.called.replace(true) {
            return 0;
        }
        let Ok([view]) = (unsafe { slice(snapshot, 1) }) else {
            return 0;
        };
        let Ok(owned) = (unsafe { copy(view, self.op) }) else {
            return 0;
        };
        if self.value.set(owned).is_err() {
            return 0;
        }
        self.accepted.set((self.accept)());
        self.accepted.get() as i32
    }

    pub fn finish(self, status: i64) -> (i64, Option<Owned>) {
        // A rejected copy is visible only to the probe. RPC requires status 1.
        match (status, self.accepted.get()) {
            (1, true) => (status, self.value.into_inner()),
            (n, false) if n == i64::from(abi::REJECTED) => (status, self.value.into_inner()),
            (n, false) if n < 0 => (status, None),
            _ => (i64::from(abi::TERMINAL), None),
        }
    }
}
