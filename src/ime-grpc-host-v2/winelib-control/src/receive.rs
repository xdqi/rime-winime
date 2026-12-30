//! Copy while PE storage is still valid. A failed copy is not an acceptance.
use crate::abi;
use crate::guest::{Candidate as Row, ConstPtr32, Snapshot, Text};
use crate::win_model::{Candidate, Composition, Context, Menu};
use std::cell::{Cell, OnceCell};
use std::ffi::c_void;

#[cfg(test)]
mod tests;

impl Text {
    // Only the owned copy may escape the scoped PE32 borrow. The provider's
    // isize limit is stricter than the ELF64 reader's array layout limit.
    unsafe fn copy_text(&self) -> Result<String, i32> {
        if self.len > i32::MAX as u32 {
            return Err(abi::INVALID);
        }
        unsafe {
            self.data.try_with_slice(self.len, |bytes| {
                std::str::from_utf8(bytes)
                    .map(str::to_owned)
                    .map_err(|_| abi::INVALID)
            })
        }
        .map_err(|_| abi::INVALID)?
    }
}

#[derive(Debug, PartialEq)]
pub enum Owned {
    Context(Context),
    Commit(Option<String>),
}

unsafe fn copy(view: &Snapshot, op: u32) -> Result<Owned, i32> {
    if op == abi::COMMIT {
        // A null, zero-length view is absent; a non-null empty string is present.
        return match (view.flags, view.commit.data.is_null()) {
            (0, true) if view.commit.len == 0 => Ok(Owned::Commit(None)),
            (abi::HAS_COMMIT, false) => {
                Ok(Owned::Commit(Some(unsafe { view.commit.copy_text()? })))
            }
            _ => Err(abi::INVALID),
        };
    }
    let text = |s: &Text| unsafe { s.copy_text() };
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
        let copy_rows = |source: &[Row]| {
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
            Ok::<_, i32>(candidates)
        };
        let candidates = unsafe { view.items.try_with_slice(view.count, copy_rows) }
            .map_err(|_| abi::INVALID)??;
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

struct Receiver<'a> {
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
    unsafe fn observe(&self, view: *const Snapshot) -> i32 {
        if self.called.replace(true) {
            return 0;
        }
        let Ok(snapshot) = ConstPtr32::try_from_ptr(view) else {
            return 0;
        };
        let Ok(Ok(owned)) = (unsafe { snapshot.try_with_ref(|view| copy(view, self.op)) }) else {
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

// Only a low token crosses the ABI. The borrowed predicate and response stay
// on this thread, scoped to one synchronous call through the static callback.
thread_local! {
    static ACTIVE: Cell<Option<(*mut c_void, *const Receiver<'static>)>> = const { Cell::new(None) };
}

pub fn dispatch(
    op: u32,
    accept: &dyn Fn() -> bool,
    token: *mut c_void,
    call: impl FnOnce() -> i64,
) -> (i64, Option<Owned>) {
    if token.is_null() || ACTIVE.get().is_some() {
        return (i64::from(abi::TERMINAL), None);
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE.set(None);
        }
    }
    let receiver = Receiver::new(op, accept);
    let status = {
        // Erase the borrow only until Reset runs, before moving or dropping receiver.
        ACTIVE.set(Some((token, std::ptr::from_ref(&receiver).cast())));
        let _reset = Reset;
        call()
    };
    receiver.finish(status)
}

/// # Safety
/// The matching provider must lend the snapshot and nested data only for this call.
pub unsafe fn observe(token: *mut c_void, view: *const Snapshot) -> i32 {
    let Some((expected, receiver)) = ACTIVE.get() else {
        return abi::TERMINAL;
    };
    if token != expected {
        return abi::TERMINAL;
    }
    // SAFETY: only dispatch sets ACTIVE, on this thread with a live receiver.
    // The echoed token is never dereferenced or treated as a host pointer.
    unsafe { (*receiver).observe(view) }
}
