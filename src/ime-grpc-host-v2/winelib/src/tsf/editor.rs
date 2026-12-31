//! One scratch document on the session STA. Wine owns the native context;
//! only the TIP sees these adapters. The host keeps the editor until balanced.
use super::*;
use crate::win_model::Composition;
use std::rc::Rc;

const CTX: u128 = 0xaa80e7fd_2021_11d2_93e0_0060b067b86e;
const DOC: u128 = 0xaa80e7f4_2021_11d2_93e0_0060b067b86e;
const INSERT: u128 = 0x55ce16ba_3014_41c1_9ceb_fade1446ac6c;
const COMPOSE: u128 = 0xd40c8aae_ac92_4fc7_9a11_0ee0e23aa39b;
const COMPOSITION: u128 = 0x20168d64_5a8f_4a5a_b7bd_cfa29f4d0fd9;
const VIEW: u128 = 0x2433bf8e_0f9b_435c_ba2c_180611978c30;
const RANGE: u128 = 0xaa80e7ff_2021_11d2_93e0_0060b067b86e;
const INVALID: i32 = 0x80070057u32 as i32;
const NO_INTERFACE: i32 = 0x80004002u32 as i32;
const OUT_OF_MEMORY: i32 = 0x8007000eu32 as i32;
const DISCONNECTED: i32 = 0x80040504u32 as i32;
const COOKIE: u32 = 1;

mod anchors;
use anchors::Span;

#[derive(Clone, Copy)]
struct Grant {
    client: u32,
    write: bool,
}

// Only the first slot is read by the guest. Keep the host pointer at host width.
#[repr(C)]
struct Object {
    vt: ConstSlot<c_void>,
    doc: *const Editor,
    id: u128,
    refs: Cell<u32>,
    span: Cell<Span>,
    extra: extra::Data,
}

impl Object {
    fn new<T>(doc: *const Editor, id: u128, vt: &T) -> Self {
        Self {
            vt: winelib::abi(ptr::from_ref(vt).cast::<c_void>()),
            doc,
            id,
            refs: Cell::new(1),
            span: Cell::default(),
            extra: extra::Data::new(doc, id),
        }
    }

    fn address(&self) -> Obj {
        ptr::from_ref(self).cast_mut().cast()
    }
}

struct Tables {
    doc: w::ITfDocumentMgr_Vtbl,
    ctx: w::ITfContext_Vtbl,
    compose: w::ITfContextComposition_Vtbl,
    insert: w::ITfInsertAtSelection_Vtbl,
    view: w::ITfContextView_Vtbl,
    composition: w::ITfComposition_Vtbl,
    range: w::ITfRangeACP_Vtbl,
    extra: extra::Tables,
}

struct Faces {
    doc: Object,
    ctx: Object,
    compose: Object,
    insert: Object,
    view: Object,
    source: Object,
    compartments: Object,
}

pub(super) struct Editor {
    activity: Rc<readiness::Activity>,
    tid: u32,
    owner: u128,
    hwnd: Cell<Window>,
    properties: extra::Properties,
    store: store::Store,
    native_edits: bool,
    edit_observers: events::Observers,
    native: Cell<Obj>,
    subscriptions: delegate::Subscriptions,
    faces: SharedFace<Faces>,
    tables: SharedFace<Tables>,
    _delegates: Rc<Delegates>,
    // Moving shared handles never relocates or exclusively borrows a published
    // face. Only live ranges and individual composition identities go here.
    live: RefCell<Vec<SharedFace<Object>>>,
    bad_refs: Cell<bool>,
    active: Cell<Obj>,
    sink: Cell<Option<com::ITfCompositionSink>>,
    // Break the last reference on the final foreign Release, even after close.
    detached: Cell<Option<Rc<Editor>>>,
    lock: Cell<Option<Grant>>,
    layout_dirty: Cell<bool>,
    notifying: Cell<bool>,
    text: RefCell<Vec<u16>>,
    selection: Cell<Span>,
    style: Cell<w::TF_SELECTIONSTYLE>,
}

impl Editor {
    pub(super) fn new(activity: Rc<readiness::Activity>, tip: u128, wine_compat: bool) -> Rc<Self> {
        let tables = shared_face(context::tables());
        let delegates = Rc::new(context_api::tables());
        Rc::new_cyclic(|owner| {
            let doc = owner.as_ptr();
            Self {
                tid: unsafe { w::GetCurrentThreadId() },
                native: Cell::default(),
                activity,
                owner: tip,
                native_edits: tip == SOGOU || (wine_compat && tip == GOOGLE_JA),
                hwnd: Cell::default(),
                properties: Default::default(),
                edit_observers: Default::default(),
                store: store::Store::new(doc),
                subscriptions: delegate::Subscriptions::context(true),
                faces: shared_face(Faces {
                    doc: Object::new(doc, DOC, &tables.doc),
                    ctx: Object::new(doc, CTX, &tables.ctx),
                    compose: Object::new(doc, COMPOSE, &tables.compose),
                    insert: Object::new(doc, INSERT, &tables.insert),
                    view: Object::new(doc, VIEW, &tables.view),
                    source: Object::new(doc, SOURCE, &*delegates.source),
                    compartments: Object::new(doc, COMPARTMENTS, &*delegates.compartments),
                }),
                tables,
                _delegates: delegates,
                live: RefCell::default(),
                bad_refs: Cell::default(),
                active: Cell::default(),
                sink: Cell::default(),
                detached: Cell::default(),
                lock: Cell::default(),
                layout_dirty: Cell::default(),
                notifying: Cell::default(),
                text: RefCell::default(),
                selection: Cell::default(),
                style: Cell::new(caret_style()),
            }
        })
    }

    pub(super) fn store(&self, hwnd: Window) -> Obj {
        self.hwnd.set(hwnd);
        self.store.address()
    }
    pub(super) fn drain(&self) -> bool {
        self.store.drain(self)
    }
    pub(super) fn pending(&self) -> bool {
        self.store.pending()
    }
    pub(super) fn context_face(&self) -> Obj {
        self.faces.ctx.address()
    }
    pub(super) fn document(&self) -> Obj {
        self.faces.doc.address()
    }

    pub(super) fn context(&self, native: Obj) -> Obj {
        self.native.set(native);
        self.faces.ctx.address()
    }

    // Notify the owner before removing document focus. The sink can reenter
    // EndComposition, release the last TIP reference or start a different edit.
    pub(super) unsafe fn terminate(&self, client: u32) -> bool {
        let active = self.active.get();
        if active.is_null() {
            return !self.store.is_composing();
        }
        if self.lock.get().is_some() {
            return false;
        }
        retain(active);
        self.lock.set(Some(Grant {
            client,
            write: true,
        }));
        let notified = self.sink.take().is_some_and(|sink| {
            w::ITfCompositionSink_OnCompositionTerminated(sink.as_raw(), COOKIE, active) == 0
        });
        if self.active.get() == active {
            self.end_active();
        }
        self.lock.set(None);
        release(active);
        notified && !self.is_composing()
    }

    pub(super) fn defer_release(self: &Rc<Self>) {
        let ranges = self.live.borrow().iter().filter(|o| o.id == RANGE).count();
        tracing::warn!(ranges, "TSF retained document references after deactivation");
        self.detached.set(Some(self.clone()));
    }

    pub(super) fn detach(&self) {
        self.store.detach();
        self.edit_observers.clear();
        self.hwnd.set(Default::default());
        self.native.set(ptr::null_mut());
        self.end_active();
        self.clear();
        api::on_win64! {
            if self.owner == GOOGLE_JA && self.native_edits {
                // Dropping internal anchors disconnects the independent public
                // handles without consuming any of the TIP's references.
                let mut live = self.live.borrow_mut();
                let before = live.len();
                live.retain(|o| o.extra.selection().is_none());
                let count = before - live.len();
                if count != 0 {
                    tracing::info!(
                        count,
                        "TSF disconnected selection anchors at document close"
                    );
                }
            }
        }
    }

    pub(super) fn balanced(&self) -> bool {
        !self.bad_refs.get()
            && self.store.balanced()
            && self.faces.doc.refs.get() == 1
            && self.faces.ctx.refs.get() == 1
            && self.live.borrow().is_empty()
            && self.lock.get().is_none()
            && !self.notifying.get()
            && self.subscriptions.balanced()
    }

    pub(super) fn is_composing(&self) -> bool {
        !self.active.get().is_null() || self.store.is_composing()
    }

    pub(super) fn text(&self) -> String {
        String::from_utf16_lossy(&self.text.borrow())
    }

    // The host calls this after key dispatch and message settling. A TIP may
    // erase, rewrite and end within different nested grants of the same key.
    pub(super) fn take_commit(&self) -> Option<String> {
        if self.store.pending()
            || self.is_composing()
            || self.lock.get().is_some()
            || self.notifying.get()
        {
            return None;
        }
        if self.text.borrow().is_empty() {
            return None;
        }
        let text = self.text();
        self.clear();
        Some(text)
    }

    fn clear(&self) {
        let old_len = self.text.borrow().len();
        self.text.borrow_mut().clear();
        self.caret(0);
        for face in self.live.borrow().iter() {
            face.span.set((0, 0));
        }
        let retired = self.properties.retire();
        self.store.cleared(self, old_len);
        drop(retired);
    }

    fn caret(&self, at: usize) {
        self.selection.set((at, at));
        self.style.set(caret_style());
    }

    pub(super) fn context_snapshot(&self) -> Option<Composition> {
        if !self.is_composing() || self.text.borrow().is_empty() {
            return None;
        }
        let preedit = self.text();
        let (a, b) = self.selection.get();
        let sel_start = byte_offset(&preedit, a);
        let sel_end = byte_offset(&preedit, b);
        Some(Composition {
            length: preedit.len() as i32,
            cursor_pos: if self.style.get().ase == 1 {
                sel_start
            } else {
                sel_end
            },
            sel_start,
            sel_end,
            preedit,
        })
    }

    fn end_active(&self) {
        let active = self.active.replace(ptr::null_mut());
        if !active.is_null() {
            let _sink = self.sink.take();
            self.activity.ended();
            // StartComposition retained one document reference until this point.
            unsafe { release(active) };
        }
    }

    fn span(&self, range: Obj) -> Option<Span> {
        self.live
            .borrow()
            .iter()
            .find(|o| o.id == RANGE && o.extra.selection().unwrap_or_else(|| o.address()) == range)
            .map(|o| o.span.get())
    }

    unsafe fn publish(&self, mut face: Object, span: Span, out: Out) -> i32 {
        if invalid(out) {
            return INVALID;
        }
        *out = Slot::default();
        let composition = face.id == COMPOSITION;
        *face.span.get_mut() = span;
        if composition {
            *face.refs.get_mut() = 2; // Caller and document.
        }
        // Unlike session bootstrap, guest allocations here are TIP-driven and
        // must be fallible at the callback boundary.
        let face = api::select_abi! {
            win32 => match mem::new(face) {
                Ok(face) => face,
                Err(_) => return OUT_OF_MEMORY,
            },
            win64 => face,
        };
        let owned = Rc::new(face);
        let address = owned.address();
        let mut live = self.live.borrow_mut();
        if live.try_reserve(1).is_err() {
            return OUT_OF_MEMORY;
        }
        live.push(owned);
        if composition {
            self.active.set(address);
        }
        *out = winelib::abi(address);
        0
    }

    unsafe fn range(&self, span: Span, out: Out) -> i32 {
        self.publish(Object::new(self, RANGE, &self.tables.range), span, out)
    }
}

fn caret_style() -> w::TF_SELECTIONSTYLE {
    w::TF_SELECTIONSTYLE {
        ase: 2,
        fInterimChar: 0,
    }
}

// TSF positions are UTF-16 ACPs. Rime positions must be UTF-8 boundaries,
// even for a caret inside a surrogate pair or after lossy decoding.
fn byte_offset(text: &str, mut acp: usize) -> i32 {
    for (offset, ch) in text.char_indices() {
        if acp < ch.len_utf16() {
            return offset as i32;
        }
        acp -= ch.len_utf16();
    }
    text.len() as i32
}

fn invalid<T>(p: *const T) -> bool {
    p.is_null() || !p.is_aligned()
}

// `this` is always a live face on the owning STA. Never cast a foreign range
// argument this way: look it up by address in this document instead.
unsafe fn object<'a>(this: Obj) -> &'a Object {
    &*this.cast::<Object>()
}
unsafe fn editor<'a>(this: Obj) -> &'a Editor {
    &*object(this).doc
}
unsafe fn native(this: Obj) -> Obj {
    editor(this).native.get()
}
delegate::delegates!(context_api, unknown, native, editor);

unsafe fn canonical<'a>(this: Obj) -> &'a Object {
    let o = object(this);
    match o.id {
        store::OWNER => editor(this).store.root(),
        COMPOSE | INSERT | VIEW | SOURCE | COMPARTMENTS => &editor(this).faces.ctx,
        _ => o,
    }
}

unsafe fn retain(this: Obj) -> u32 {
    let o = canonical(this);
    let Some(n) = o.refs.get().checked_add(1) else {
        editor(this).bad_refs.set(true);
        return u32::MAX;
    };
    o.refs.set(n);
    n
}

unsafe fn release(this: Obj) -> u32 {
    let ed = editor(this);
    let o = canonical(this);
    let n = o.refs.get();
    let reserved =
        (!matches!(o.id, RANGE | COMPOSITION) && !extra::dynamic(o.id)) || ed.active.get() == this;
    if n <= u32::from(reserved) {
        ed.bad_refs.set(true);
        return n;
    }
    o.refs.set(n - 1);
    if n == 1 {
        extra::on_zero(o);
        // Do not touch `o` after removal or hold the registry during deallocation.
        let mut live = ed.live.borrow_mut();
        if let Some(i) = live.iter().position(|entry| entry.address() == this) {
            let last = live.swap_remove(i);
            drop(live);
            drop(last);
        } else {
            ed.bad_refs.set(true);
        }
    }
    if ed.native.get().is_null() && ed.balanced() {
        // No use of the document or its vtables after dropping this owner.
        drop(ed.detached.take());
    }
    n - 1
}

unsafe fn give(face: &Object, out: Out) -> i32 {
    if invalid(out) {
        return INVALID;
    }
    retain(face.address());
    *out = winelib::abi(face.address());
    0
}

#[api::callback]
unsafe fn obj_query(this: Obj, iid: *const GUID, out: Out) -> i32 {
    if invalid(out) {
        return INVALID;
    }
    *out = Slot::default();
    if invalid(iid) || this.is_null() {
        return INVALID;
    }
    let requested = value(&*iid);
    let root = canonical(this);
    if requested == UNKNOWN || requested == root.id {
        return give(root, out);
    }
    if root.id == store::ACP {
        return editor(this).store.query(requested, out);
    }
    if root.id != CTX {
        return extra::query(root, requested, out);
    }
    let faces = &editor(this).faces;
    let face = match requested {
        COMPOSE => &faces.compose,
        INSERT => &faces.insert,
        VIEW => &faces.view,
        SOURCE => &faces.source,
        COMPARTMENTS => &faces.compartments,
        _ => return NO_INTERFACE,
    };
    give(face, out)
}
#[api::callback]
unsafe fn obj_add(this: Obj) -> u32 {
    retain(this)
}
#[api::callback]
unsafe fn obj_release(this: Obj) -> u32 {
    release(this)
}
fn unknown() -> w::IUnknown_Vtbl {
    winelib::abi!(w::IUnknown_Vtbl {
        QueryInterface: obj_query,
        AddRef: obj_add,
        Release: obj_release
    })
}

macro_rules! check {
    ($ed:expr, $ec:expr, $write:expr) => {
        match ($ed.lock.get(), $ec, $write) {
            (Some(Grant { write: false, .. }), COOKIE, true) => {
                return 0x80040209u32 as i32; // TF_E_READONLY
            }
            (Some(_), COOKIE, _) => (),
            _ => return 0x80040201u32 as i32, // TF_E_NOLOCK
        }
    };
}

mod context;
mod extra;
mod observer;
mod range;
api::on_win64! {
    pub(super) mod selection;
}
mod store;
