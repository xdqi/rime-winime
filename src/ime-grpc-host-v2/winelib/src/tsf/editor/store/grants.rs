//! One FIFO on the document STA. No caller-owned result slots survive a call.
use super::*;

const SYNC: u32 = 1;
const READ: u32 = 2;
const ASYNC: u32 = 8; // TF_ES_ASYNC only; TS_LF has no force-async bit.
const QUEUED: i32 = 0x40300; // TF_S_ASYNC / TS_S_ASYNC
const BUSY: i32 = 0x80040208u32 as i32; // TF_E_SYNCHRONOUS / TS_E_SYNCHRONOUS
const NO_CONNECTION: i32 = 0x80040200u32 as i32;
const ADVISE_LIMIT: i32 = 0x80040201u32 as i32;

pub(super) struct Subscription {
    identity: com::IUnknown,
    sink: com::ITextStoreACPSink,
    mask: Cell<u32>,
}

pub(super) enum Request {
    Edit(Grant, com::ITfEditSession),
    // Unadvise cancels all pending locks before another sink can subscribe.
    Lock(u32),
}

unsafe fn identity(p: Obj) -> com::Result<com::IUnknown> {
    if p.is_null() {
        return Err(INVALID);
    }
    com::IUnknown::from_raw(qi(p, UNKNOWN)?)
}

#[winelib::callback]
pub(super) unsafe fn advise(this: Obj, iid: *const GUID, p: Obj, mask: u32) -> i32 {
    let store = &document!(this).store;
    if invalid(iid) || p.is_null() {
        return INVALID;
    }
    if value(&*iid) != value(&com::ITextStoreACPSink::IID) {
        return NO_INTERFACE;
    }
    let id = match identity(p) {
        Ok(id) => id,
        Err(hr) => return hr,
    };
    let sink = match id.cast::<com::ITextStoreACPSink>() {
        Ok(sink) => sink,
        Err(hr) => return hr,
    };
    // Either QI could have reentered this object. Only now inspect the slot.
    if store.closed.get() {
        return DISCONNECTED;
    }
    let mut slot = store.sink.borrow_mut();
    if let Some(old) = &*slot {
        if old.identity.as_raw() != id.as_raw() {
            return ADVISE_LIMIT;
        }
        old.mask.set(mask);
    } else {
        *slot = Some(Rc::new(Subscription {
            identity: id,
            sink,
            mask: Cell::new(mask),
        }));
    }
    0
}

#[winelib::callback]
pub(super) unsafe fn unadvise(this: Obj, p: Obj) -> i32 {
    let store = &document!(this).store;
    let id = match identity(p) {
        Ok(id) => id,
        Err(hr) => return hr,
    };
    if store
        .sink
        .borrow()
        .as_ref()
        .is_none_or(|s| s.identity.as_raw() != id.as_raw())
    {
        return NO_CONNECTION;
    }
    store
        .queue
        .borrow_mut()
        .retain(|r| matches!(r, Request::Edit(..)));
    drop(store.sink.take());
    0
}

impl Store {
    fn enqueue(&self, request: Request) -> i32 {
        if self.closed.get() {
            return DISCONNECTED;
        }
        let mut queue = self.queue.borrow_mut();
        if queue.len() >= 256 || queue.try_reserve(1).is_err() {
            return OUT_OF_MEMORY;
        }
        queue.push_back(request);
        QUEUED
    }

    pub(in super::super) fn drain(&self, ed: &Editor) -> bool {
        if self.closed.get()
            || self.queue.borrow().is_empty()
            || self.draining.get()
            || self.native_lock.get() != 0
            || ed.lock.get().is_some()
            || ed.notifying.get()
            || unsafe { w::GetCurrentThreadId() } != ed.tid
        {
            return self.pending();
        }
        self.draining.set(true);
        // A callback may request another async session unconditionally. Yield
        // to the message pump rather than spinning or losing the next grant.
        for _ in 0..64 {
            let Some(request) = self.queue.borrow_mut().pop_front() else {
                break;
            };
            match request {
                Request::Edit(grant, session) => unsafe {
                    run_edit(ed, grant, session.as_raw());
                },
                Request::Lock(flags) => unsafe {
                    self.run_lock(ed, flags);
                },
            }
        }
        self.draining.set(false);
        self.pending()
    }

    unsafe fn run_lock(&self, ed: &Editor, flags: u32) -> i32 {
        let Some(subscription) = self.sink.borrow().clone() else {
            return NO_CONNECTION;
        };
        let before = selection(ed);
        self.native_lock.set(flags);
        let hr = w::ITextStoreACPSink_OnLockGranted(subscription.sink.as_raw(), flags);
        self.native_lock.set(0);
        if flags & READWRITE == READWRITE {
            // TSF already knows the edits it made through ACP. Echoing text or
            // selection back to that sink would apply the same delta twice.
            self.after_write(ed, selection(ed) != before, true);
        }
        hr
    }

    unsafe fn after_write(&self, ed: &Editor, changed: bool, native: bool) {
        let layout = ed.layout_dirty.replace(false);
        let change = self.change.take();
        ed.notifying.set(true);
        self.notify(change, !native && changed, layout);
        ed.edit_observers.notify(ed, changed);
        if layout {
            ed.subscriptions
                .changed(ed.faces.ctx.address(), ed.faces.view.address());
        }
        ed.notifying.set(false);
    }

    pub(in super::super) fn cleared(&self, ed: &Editor, old_len: usize) {
        if self.closed.get() || old_len == 0 {
            return;
        }
        ed.notifying.set(true);
        unsafe { self.notify(Some(merge(None, (0, old_len), 0)), true, true) };
        ed.notifying.set(false);
    }

    unsafe fn notify(&self, change: Option<TS_TEXTCHANGE>, selection: bool, layout: bool) {
        let Some(s) = self.sink.borrow().clone() else {
            return;
        };
        // Each callback can replace its mask, unadvise, or register a new
        // subscription. Never deliver the rest of this batch to a new sink.
        let wants = |bit: u32| {
            s.mask.get() & bit != 0
                && self
                    .sink
                    .borrow()
                    .as_ref()
                    .is_some_and(|live| Rc::ptr_eq(live, &s))
        };
        if let Some(change) = change.filter(|_| wants(1)) {
            // The notification guard excludes reentrant writers. Use the
            // reserved target slot so a completed edit never needs allocation.
            self.faces.notice.set(change);
            w::ITextStoreACPSink_OnTextChange(s.sink.as_raw(), 0, self.faces.notice.as_ptr());
        }
        if selection && wants(2) {
            w::ITextStoreACPSink_OnSelectionChange(s.sink.as_raw());
        }
        if layout && wants(4) {
            w::ITextStoreACPSink_OnLayoutChange(s.sink.as_raw(), 1, VIEW_COOKIE);
        }
    }
}

fn selection(ed: &Editor) -> (Span, i32, i32) {
    let style = ed.style.get();
    (ed.selection.get(), style.ase, style.fInterimChar)
}

unsafe fn run_edit(ed: &Editor, grant: Grant, session: Obj) -> i32 {
    let before = selection(ed);
    let old = ed.lock.replace(Some(grant));
    let hr = w::ITfEditSession_DoEditSession(session, COOKIE);
    ed.lock.set(old);
    if old.is_none() && grant.write {
        ed.store.after_write(ed, selection(ed) != before, false);
    }
    hr
}

// Synchronous readers may reenter an observer. A writer must wait until
// observers have seen a stable document and released any read cookie.
fn blocked(ed: &Editor, write: bool) -> bool {
    ed.store.native_lock.get() != 0 || (write && ed.notifying.get())
}

pub(in super::super) unsafe fn request_edit(
    this: Obj,
    client: u32,
    session: Obj,
    mode: u32,
    result: *mut i32,
) -> i32 {
    let ed = document!(this);
    if invalid(result)
        || session.is_null()
        || mode & READ == 0
        || mode & !(SYNC | READWRITE | ASYNC) != 0
        || mode & (SYNC | ASYNC) == SYNC | ASYNC
    {
        return INVALID;
    }
    let write = mode & READWRITE == READWRITE;
    let grant = Grant { client, write };
    let conflict = blocked(ed, write)
        || ed
            .lock
            .get()
            .is_some_and(|g| client != g.client || (write && !g.write));
    *result = if conflict && mode & SYNC != 0 {
        BUSY
    } else if conflict || mode & ASYNC != 0 {
        let owned = match com::ITfEditSession::from_borrowed(session) {
            Ok(owned) => owned,
            Err(hr) => return hr,
        };
        ed.store.enqueue(Request::Edit(grant, owned))
    } else {
        run_edit(ed, grant, session)
    };
    0
}

#[winelib::callback]
pub(super) unsafe fn request_lock(this: Obj, flags: u32, result: *mut i32) -> i32 {
    let ed = document!(this);
    if invalid(result) || flags & READ == 0 || flags & !(SYNC | READWRITE) != 0 {
        return INVALID;
    }
    if ed.store.sink.borrow().is_none() {
        return 0x8000ffffu32 as i32; // E_UNEXPECTED
    }
    let conflict = blocked(ed, flags & READWRITE == READWRITE) || ed.lock.get().is_some();
    *result = if conflict && flags & SYNC != 0 {
        BUSY
    } else if conflict {
        ed.store.enqueue(Request::Lock(flags))
    } else {
        ed.store.run_lock(ed, flags)
    };
    0
}
