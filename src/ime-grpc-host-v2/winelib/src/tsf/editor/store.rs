//! The native context sees one ACP store and its composition sink. Both use
//! the adapter's document, but neither shares the adapter's COM identity.
use super::*;
use std::collections::VecDeque;
use w::TS_TEXTCHANGE;

pub(super) const ACP: u128 = 0x28888fe3_c2a0_483a_a3ea_8cb1ce51ff3d;
pub(super) const OWNER: u128 = 0x5f20aa40_b57a_4f34_96ab_3576f377cc79;
const WRONG_THREAD: i32 = 0x8001010eu32 as i32;
const INVALID_POS: i32 = 0x80040200u32 as i32;
const NO_LOCK: i32 = 0x80040201u32 as i32;
const READWRITE: u32 = 6;
const VIEW_COOKIE: u32 = 0;

struct StoreTables {
    acp: w::ITextStoreACP_Vtbl,
    owner: w::ITfContextOwnerCompositionSink_Vtbl,
}

struct StoreFaces {
    acp: Object,
    owner: Object,
    // OnTextChange needs a target-readable record, not a host stack address.
    notice: Cell<TS_TEXTCHANGE>,
}

pub(super) struct Store {
    faces: SharedFace<StoreFaces>,
    _tables: SharedFace<StoreTables>,
    closed: Cell<bool>,
    sink: RefCell<Option<Rc<grants::Subscription>>>,
    queue: RefCell<VecDeque<grants::Request>>,
    draining: Cell<bool>,
    // Native locks exclude adapter grants, but never authorize a TF cookie.
    native_lock: Cell<u32>,
    change: Cell<Option<TS_TEXTCHANGE>>,
    composition: RefCell<Option<Rc<composition::Active>>>,
    attribute: Cell<Option<w::TS_ATTRVAL>>,
}

impl Store {
    pub(super) fn new(doc: *const Editor) -> Self {
        let tables = shared_face(StoreTables {
            acp: text::table(),
            owner: composition::table(),
        });
        Self {
            faces: shared_face(StoreFaces {
                acp: Object::new(doc, ACP, &tables.acp),
                owner: Object::new(doc, OWNER, &tables.owner),
                notice: Cell::default(),
            }),
            _tables: tables,
            closed: Cell::default(),
            sink: RefCell::default(),
            queue: RefCell::default(),
            draining: Cell::default(),
            native_lock: Cell::default(),
            change: Cell::default(),
            composition: RefCell::default(),
            attribute: Cell::default(),
        }
    }

    pub(super) fn address(&self) -> Obj {
        self.root().address()
    }

    pub(super) fn root(&self) -> &Object {
        &self.faces.acp
    }

    pub(super) unsafe fn query(&self, requested: u128, out: Out) -> i32 {
        match requested {
            OWNER => give(&self.faces.owner, out),
            _ => NO_INTERFACE,
        }
    }

    pub(super) fn view(&self) -> Option<Rc<com::ITfCompositionView>> {
        Some(self.composition.borrow().as_ref()?.view.clone())
    }
    pub(super) fn is_composing(&self) -> bool {
        self.composition.borrow().is_some()
    }

    pub(super) fn pending(&self) -> bool {
        self.native_lock.get() != 0 || self.draining.get() || !self.queue.borrow().is_empty()
    }

    pub(super) fn balanced(&self) -> bool {
        self.root().refs.get() == 1
            && !self.pending()
            && !self.is_composing()
            && self.sink.borrow().is_none()
    }

    pub(super) fn detach(&self) {
        // Pop need not unadvise. Break the native cycle before releasing the
        // context; Release can reenter, so close first and hold no borrows.
        self.closed.set(true);
        drop(self.queue.take());
        drop(self.composition.take());
        drop(self.sink.take());
    }

    pub(super) fn replaced(&self, span: Span, end: usize) {
        if let Some(active) = self.composition.borrow().as_ref() {
            if let Some(old) = active.span.get() {
                active.span.set(Some(anchors::adjusted(old, span, end)));
            }
        }
        if self.native_lock.get() == 0 {
            self.change.set(Some(merge(self.change.get(), span, end)));
        }
    }
}

// Each successive replacement is expressed in the *current* coordinates.
// Report a single enclosing change in the initial and final documents.
fn merge(prior: Option<TS_TEXTCHANGE>, (start, old): Span, end: usize) -> TS_TEXTCHANGE {
    let mut next = TS_TEXTCHANGE {
        acpStart: start as i32,
        acpOldEnd: old as i32,
        acpNewEnd: end as i32,
    };
    if let Some(prev) = prior {
        let gap = next.acpOldEnd - prev.acpNewEnd;
        next.acpStart = next.acpStart.min(prev.acpStart);
        next.acpOldEnd = prev.acpOldEnd + gap.max(0);
        next.acpNewEnd -= gap.min(0);
    }
    next
}

macro_rules! document {
    ($this:expr) => {{
        let ed = editor($this);
        if w::GetCurrentThreadId() != ed.tid {
            return WRONG_THREAD;
        }
        if ed.store.closed.get() {
            return DISCONNECTED;
        }
        ed
    }};
    ($this:expr, $write:expr) => {{
        let ed = document!($this);
        let held = ed.store.native_lock.get();
        if held == 0 || ($write && held & READWRITE != READWRITE) {
            return NO_LOCK;
        }
        ed
    }};
}

mod attrs;
mod composition;
mod grants;
mod text;

pub(super) use attrs::composing;
pub(super) use grants::request_edit;
