//! Bounded, one-document TSF control. Text comes exclusively from caller-supplied UTF-16.
use super::*;
use std::rc::Rc;
unsafe fn native(this: Obj) -> Obj {
    editor(this).native.get()
}
delegate::delegates!(context_api, unknown, native, editor);
use w::{POINT, RECT, TF_HALTCOND, TF_SELECTION, TS_STATUS};
const CTX: u128 = 0xaa80e7fd_2021_11d2_93e0_0060b067b86e;
const DOC: u128 = 0xaa80e7f4_2021_11d2_93e0_0060b067b86e;
const INSERT: u128 = 0x55ce16ba_3014_41c1_9ceb_fade1446ac6c;
const COMPOSE: u128 = 0xd40c8aae_ac92_4fc7_9a11_0ee0e23aa39b;
const COMPOSITION: u128 = 0x20168d64_5a8f_4a5a_b7bd_cfa29f4d0fd9;
const VIEW: u128 = 0x2433bf8e_0f9b_435c_ba2c_180611978c30;
const RANGE: u128 = 0xaa80e7ff_2021_11d2_93e0_0060b067b86e;
const INVALID: i32 = 0x80070057u32 as i32;
const NO_INTERFACE: i32 = 0x80004002u32 as i32;
const COOKIE: u32 = 1;
#[repr(C)]
struct Object {
    vt: ConstSlot<c_void>,
    doc: *const Editor,
    id: u128,
    refs: Cell<u32>,
    span: Cell<(usize, usize)>,
}
impl Object {
    fn address(&self) -> Obj {
        ptr::from_ref(self).cast_mut().cast()
    }
}
// Objects are stable guest allocations. Hold their storage until the service
// has deactivated, including any released ranges in this short session.
pub(super) struct Editor {
    subscriptions: delegate::Subscriptions,
    layout_dirty: Cell<bool>,
    tid: u32,
    // Publish pointers only after registration. Growing the registry moves
    // shared handles, never an exclusive owner of a live face.
    objects: RefCell<Vec<SharedFace<Object>>>,
    range_vt: mem::Box<w::ITfRange_Vtbl>,
    text: RefCell<Vec<u16>>,
    selection: Cell<(usize, usize)>,
    composition: Cell<Option<(usize, usize)>>,
    lock: Cell<u32>,
    pub(super) committed: RefCell<Option<String>>,
    native: Cell<Obj>,
    delegates: Delegates,
    _doc: mem::Box<w::ITfDocumentMgr_Vtbl>,
    _ctx: mem::Box<w::ITfContext_Vtbl>,
    _compose: mem::Box<w::ITfContextComposition_Vtbl>,
    _comp: mem::Box<w::ITfComposition_Vtbl>,
    _ins: mem::Box<w::ITfInsertAtSelection_Vtbl>,
    _view: mem::Box<w::ITfContextView_Vtbl>,
}
impl Editor {
    pub(super) fn new(local_layout: bool) -> Rc<Self> {
        let ed = Rc::new(Self {
            subscriptions: delegate::Subscriptions::context(local_layout),
            layout_dirty: Cell::default(),
            tid: unsafe { w::GetCurrentThreadId() },
            objects: RefCell::default(),
            range_vt: mem::new(range_table()).unwrap(),
            text: RefCell::default(),
            selection: Cell::default(),
            composition: Cell::default(),
            lock: Cell::default(),
            committed: RefCell::default(),
            native: Cell::default(),
            delegates: context_api::tables(),
            _doc: mem::new(doc_table()).unwrap(),
            _ctx: mem::new(ctx_table()).unwrap(),
            _compose: mem::new(compose_table()).unwrap(),
            _comp: mem::new(comp_table()).unwrap(),
            _ins: mem::new(insert_table()).unwrap(),
            _view: mem::new(view_table()).unwrap(),
        });
        ed.register(DOC, &*ed._doc);
        ed.register(SOURCE, &*ed.delegates.source);
        ed.register(COMPARTMENTS, &*ed.delegates.compartments);
        ed.register(CTX, &*ed._ctx);
        ed.register(COMPOSE, &*ed._compose);
        ed.register(COMPOSITION, &*ed._comp);
        ed.register(INSERT, &*ed._ins);
        ed.register(VIEW, &*ed._view);
        ed
    }
    fn register<T>(&self, id: u128, vt: &T) -> Obj {
        let o = shared_face(Object {
            vt: winelib::abi(ptr::from_ref(vt).cast::<c_void>()),
            doc: self,
            id,
            refs: 1.into(),
            span: Cell::default(),
        });
        let mut objects = self.objects.borrow_mut();
        objects.push(o);
        objects.last().unwrap().address()
    }
    fn get(&self, id: u128) -> Obj {
        let objects = self.objects.borrow();
        let o = objects.iter().find(|o| o.id == id).unwrap();
        o.address()
    }
    pub(super) fn document(&self) -> Obj {
        self.get(DOC)
    }
    pub(super) fn context(&self, native: Obj) -> Obj {
        self.native.set(native);
        self.get(CTX)
    }
    pub(super) fn detach(&self) {
        self.native.set(ptr::null_mut());
    }
    pub(super) fn text(&self) -> String {
        String::from_utf16(&self.text.borrow()).unwrap()
    }
    pub(super) fn check_refs(&self) {
        self.subscriptions.check();
        for o in self.objects.borrow().iter() {
            assert_eq!(o.refs.get(), 1, "outstanding {:x}", o.id);
        }
    }
    unsafe fn range(&self, span: (usize, usize), out: Out) -> i32 {
        let p = self.register(RANGE, &*self.range_vt);
        object(p).span.set(span);
        give(p, out)
    }
    fn span(&self, p: Obj) -> Option<(usize, usize)> {
        self.objects
            .borrow()
            .iter()
            .find(|o| o.id == RANGE && o.address() == p)
            .map(|o| o.span.get())
    }
    fn writable(&self, cookie: u32) -> bool {
        cookie == COOKIE && self.lock.get() & 4 != 0
    }
}
unsafe fn object<'a>(this: Obj) -> &'a Object {
    &*this.cast::<Object>()
}
unsafe fn editor<'a>(this: Obj) -> &'a Editor {
    let ed = &*object(this).doc;
    assert_eq!(w::GetCurrentThreadId(), ed.tid);
    ed
}
unsafe fn canonical(this: Obj) -> Obj {
    match object(this).id {
        COMPOSE | INSERT | SOURCE | COMPARTMENTS => editor(this).get(CTX),
        _ => this,
    }
}
unsafe fn retain_obj(this: Obj) -> u32 {
    let refs = &object(canonical(this)).refs;
    let n = refs.get() + 1;
    refs.set(n);
    n
}
unsafe fn give(p: Obj, out: Out) -> i32 {
    if out.is_null() {
        return INVALID;
    }
    *out = winelib::abi(p);
    retain_obj(p);
    0
}
#[winelib::callback]
unsafe fn obj_query(this: Obj, iid: *const GUID, out: Out) -> i32 {
    let ed = editor(this);
    let requested = value(&*iid);
    *out = Slot::default();
    let root = canonical(this);
    let id = object(root).id;
    if requested == UNKNOWN || requested == id {
        return give(root, out);
    }
    if id == CTX && matches!(requested, COMPOSE | INSERT | SOURCE | COMPARTMENTS) {
        return give(ed.get(requested), out);
    }
    eprintln!("EDITOR QI {id:x} -> {requested:032x}");

    NO_INTERFACE
}
#[winelib::callback]
unsafe fn obj_add(this: Obj) -> u32 {
    retain_obj(this)
}
#[winelib::callback]
unsafe fn obj_release(this: Obj) -> u32 {
    let refs = &object(canonical(this)).refs;
    let n = refs.get();
    assert!(n > 1);
    refs.set(n - 1);
    n - 1
}
fn unknown() -> w::IUnknown_Vtbl {
    winelib::abi!(w::IUnknown_Vtbl {
        QueryInterface: obj_query,
        AddRef: obj_add,
        Release: obj_release
    })
}
#[winelib::callback]
unsafe fn top(this: Obj, out: Out) -> i32 {
    give(editor(this).get(CTX), out)
}
#[winelib::callback]
unsafe fn doc(this: Obj, out: Out) -> i32 {
    give(editor(this).get(DOC), out)
}
#[winelib::callback]
unsafe fn view(this: Obj, out: Out) -> i32 {
    give(editor(this).get(VIEW), out)
}
#[winelib::callback]
unsafe fn status(_: Obj, out: *mut TS_STATUS) -> i32 {
    *out = TS_STATUS::default();
    0
}
#[winelib::callback]
unsafe fn edit(this: Obj, client: u32, session: Obj, mode: u32, result: *mut i32) -> i32 {
    let ed = editor(this);
    let old = ed.lock.get();
    eprintln!("EDIT client={client} flags={mode:#x} old={old:#x}");
    if mode & 8 != 0 || (old != 0 && old & 4 == 0 && mode & 4 != 0) {
        *result = 0x80040208u32 as i32;
        return 0;
    }
    assert!(!session.is_null());
    ed.lock.set(mode);
    let hr = w::ITfEditSession_DoEditSession(session, COOKIE);
    ed.lock.set(old);
    // Coalesce nested writes. Notify once, after releasing the outer lock.
    if old == 0 && ed.layout_dirty.replace(false) {
        ed.subscriptions.changed(this, ed.get(VIEW));
    }
    *result = hr;
    eprintln!("EDIT result={hr:#x}");
    0
}
#[winelib::callback]
unsafe fn in_write(this: Obj, _: u32, out: *mut i32) -> i32 {
    *out = i32::from(editor(this).writable(COOKIE));
    0
}
#[winelib::callback]
unsafe fn select(
    this: Obj,
    _: u32,
    index: u32,
    count: u32,
    out: *mut TF_SELECTION,
    n: *mut u32,
) -> i32 {
    let ed = editor(this);
    *n = 0;
    if count == 0 || (index != 0 && index != u32::MAX) {
        return 1;
    }
    *out = TF_SELECTION::default();
    (*out).style.ase = 2;
    *n = 1;
    ed.range(ed.selection.get(), ptr::addr_of_mut!((*out).range))
}
#[winelib::callback]
unsafe fn set_select(this: Obj, ec: u32, n: u32, sel: *const TF_SELECTION) -> i32 {
    let ed = editor(this);
    if !ed.writable(ec) || n != 1 {
        return INVALID;
    }
    let Some(span) = ed.span(unpack((*sel).range)) else {
        return INVALID;
    };
    ed.selection.set(span);
    eprintln!("EDIT selection={span:?}");
    0
}
#[winelib::callback]
unsafe fn insert(this: Obj, ec: u32, mode: u32, _: *const u16, len: i32, out: Out) -> i32 {
    let ed = editor(this);
    eprintln!("EDIT insert flags={mode} len={len}");
    if ec != COOKIE || mode & 2 == 0 {
        return NOT_IMPL;
    }
    ed.range(ed.selection.get(), out)
}
#[winelib::callback]
unsafe fn start(this: Obj, ec: u32, range: Obj, _: Obj, out: Out) -> i32 {
    let ed = editor(this);
    let Some(span) = ed.span(range) else {
        return INVALID;
    };
    if !ed.writable(ec) || ed.composition.get().is_some() {
        return INVALID;
    }
    ed.composition.set(Some(span));
    eprintln!("TEXT start={span:?}");
    give(ed.get(COMPOSITION), out)
}
#[winelib::callback]
unsafe fn comp_range(this: Obj, out: Out) -> i32 {
    let ed = editor(this);
    let Some(span) = ed.composition.get() else {
        return INVALID;
    };
    ed.range(span, out)
}
#[winelib::callback]
unsafe fn finish(this: Obj, ec: u32) -> i32 {
    let ed = editor(this);
    if !ed.writable(ec) || ed.composition.take().is_none() {
        return INVALID;
    }
    assert!(ed.committed.borrow().is_none());
    let text = ed.text();
    eprintln!("TEXT end={text:?}");
    *ed.committed.borrow_mut() = Some(text);
    0
}
#[winelib::callback]
unsafe fn copy_range(this: Obj, out: Out) -> i32 {
    editor(this).range(object(this).span.get(), out)
}
#[winelib::callback]
unsafe fn collapse(this: Obj, _: u32, which: i32) -> i32 {
    let o = object(this);
    let (a, b) = o.span.get();
    let p = if which == 0 { a } else { b };
    o.span.set((p, p));
    0
}
#[winelib::callback]
unsafe fn empty(this: Obj, _: u32, out: *mut i32) -> i32 {
    let (a, b) = object(this).span.get();
    *out = i32::from(a == b);
    0
}
#[winelib::callback]
unsafe fn set_text(this: Obj, ec: u32, _: u32, p: *const u16, n: i32) -> i32 {
    let ed = editor(this);
    if !ed.writable(ec) || !(0..=1024).contains(&n) {
        return INVALID;
    }
    let units = if n == 0 {
        Vec::new()
    } else {
        with_units(p, n as u32, |s| s.to_vec()).unwrap()
    };
    let (a, b) = object(this).span.get();
    let end = a + units.len();
    if a > b || b > ed.text.borrow().len() {
        return INVALID;
    }
    ed.text.borrow_mut().splice(a..b, units);
    ed.layout_dirty.set(true);
    object(this).span.set((a, end));
    ed.selection.set((end, end));
    if ed.composition.get().is_some() {
        ed.composition.set(Some((0, ed.text.borrow().len())));
    }
    eprintln!("TEXT write={a}..{b} len={n} document={:?}", ed.text());
    0
}
#[winelib::callback]
unsafe fn ext(_: Obj, _: u32, _: Obj, rect: *mut RECT, clipped: *mut i32) -> i32 {
    *rect = RECT {
        left: 0,
        top: 0,
        right: 1,
        bottom: 20,
    };
    *clipped = 0;
    0
}
#[winelib::callback]
unsafe fn screen(_: Obj, rect: *mut RECT) -> i32 {
    *rect = RECT {
        left: 0,
        top: 0,
        right: 800,
        bottom: 600,
    };
    0
}

// Unused slots still need correctly typed callback entries.
stubs! {
no_doc_create_context(u32, u32, Obj, Out, *mut u32);
no_doc_push(Obj);
no_doc_pop(u32);
no_doc_enum_contexts(Out);
no_ctx_get_start(u32, Out);
no_ctx_get_end(u32, Out);
no_ctx_enum_views(Out);
no_ctx_get_property(*const GUID, Out);
no_ctx_get_app_property(*const GUID, Out);
no_ctx_track_properties(*mut ConstSlot<GUID>, u32, *mut ConstSlot<GUID>, u32, Out);
no_ctx_enum_properties(Out);
no_ctx_create_range_backup(u32, Obj, Out);
no_compose_enum_compositions(Out);
no_compose_find_composition(u32, Obj, Out);
no_compose_take_ownership(u32, Obj, Obj, Out);
no_insert_insert_embedded_at_selection(u32, u32, Obj, Out);
no_range_get_text(u32, u32, *mut u16, u32, *mut u32);
no_range_get_formatted_text(u32, Out);
no_range_get_embedded(u32, *const GUID, *const GUID, Out);
no_range_insert_embedded(u32, u32, Obj);
no_range_shift_start_to_range(u32, Obj, i32);
no_range_shift_end_to_range(u32, Obj, i32);
no_range_shift_start_region(u32, i32, *mut i32);
no_range_shift_end_region(u32, i32, *mut i32);
no_range_is_equal_start(u32, Obj, i32, *mut i32);
no_range_is_equal_end(u32, Obj, i32, *mut i32);


no_range_adjust_for_insert(u32, u32, *mut i32);
no_range_get_gravity(*mut i32, *mut i32);
no_range_set_gravity(u32, i32, i32);
no_comp_shift_start(u32, Obj);
no_comp_shift_end(u32, Obj);
no_view_get_range_from_point(u32, *const POINT, u32, Out);
no_view_get_wnd(*mut StoredWindow);
}
fn doc_table() -> w::ITfDocumentMgr_Vtbl {
    winelib::abi!(w::ITfDocumentMgr_Vtbl {
        base__: unknown(),
        CreateContext: no_doc_create_context,
        Push: no_doc_push,
        Pop: no_doc_pop,
        GetTop: top,
        GetBase: top,
        EnumContexts: no_doc_enum_contexts,
    })
}
fn ctx_table() -> w::ITfContext_Vtbl {
    winelib::abi!(w::ITfContext_Vtbl {
        base__: unknown(),
        RequestEditSession: edit,
        InWriteSession: in_write,
        GetSelection: select,
        SetSelection: set_select,
        GetStart: no_ctx_get_start,
        GetEnd: no_ctx_get_end,
        GetActiveView: view,
        EnumViews: no_ctx_enum_views,
        GetStatus: status,
        GetProperty: no_ctx_get_property,
        GetAppProperty: no_ctx_get_app_property,
        TrackProperties: no_ctx_track_properties,
        EnumProperties: no_ctx_enum_properties,
        GetDocumentMgr: doc,
        CreateRangeBackup: no_ctx_create_range_backup,
    })
}
fn compose_table() -> w::ITfContextComposition_Vtbl {
    winelib::abi!(w::ITfContextComposition_Vtbl {
        base__: unknown(),
        StartComposition: start,
        EnumCompositions: no_compose_enum_compositions,
        FindComposition: no_compose_find_composition,
        TakeOwnership: no_compose_take_ownership,
    })
}
fn insert_table() -> w::ITfInsertAtSelection_Vtbl {
    winelib::abi!(w::ITfInsertAtSelection_Vtbl {
        base__: unknown(),
        InsertTextAtSelection: insert,
        InsertEmbeddedAtSelection: no_insert_insert_embedded_at_selection,
    })
}
fn range_table() -> w::ITfRange_Vtbl {
    winelib::abi!(w::ITfRange_Vtbl {
        base__: unknown(),
        GetText: no_range_get_text,
        SetText: set_text,
        GetFormattedText: no_range_get_formatted_text,
        GetEmbedded: no_range_get_embedded,
        InsertEmbedded: no_range_insert_embedded,
        ShiftStart: shift_start,
        ShiftEnd: shift_end,
        ShiftStartToRange: no_range_shift_start_to_range,
        ShiftEndToRange: no_range_shift_end_to_range,
        ShiftStartRegion: no_range_shift_start_region,
        ShiftEndRegion: no_range_shift_end_region,
        IsEmpty: empty,
        Collapse: collapse,
        IsEqualStart: no_range_is_equal_start,
        IsEqualEnd: no_range_is_equal_end,
        CompareStart: compare_start,
        CompareEnd: compare_end,
        AdjustForInsert: no_range_adjust_for_insert,
        GetGravity: no_range_get_gravity,
        SetGravity: no_range_set_gravity,
        Clone: copy_range,
        GetContext: top,
    })
}
fn comp_table() -> w::ITfComposition_Vtbl {
    winelib::abi!(w::ITfComposition_Vtbl {
        base__: unknown(),
        GetRange: comp_range,
        ShiftStart: no_comp_shift_start,
        ShiftEnd: no_comp_shift_end,
        EndComposition: finish,
    })
}
fn view_table() -> w::ITfContextView_Vtbl {
    winelib::abi!(w::ITfContextView_Vtbl {
        base__: unknown(),
        GetRangeFromPoint: no_view_get_range_from_point,
        GetTextExt: ext,
        GetScreenExt: screen,
        GetWnd: no_view_get_wnd,
    })
}

unsafe fn compare(this: Obj, other: Obj, which: i32, out: *mut i32, end: bool) -> i32 {
    let Some((left, right)) = editor(this).span(other) else {
        return INVALID;
    };
    let (a, b) = object(this).span.get();
    let anchor = if which == 0 { left } else { right };
    *out = (if end { b } else { a }).cmp(&anchor) as i32;
    0
}
#[winelib::callback]
unsafe fn compare_start(this: Obj, _: u32, other: Obj, which: i32, out: *mut i32) -> i32 {
    compare(this, other, which, out, false)
}
#[winelib::callback]
unsafe fn compare_end(this: Obj, _: u32, other: Obj, which: i32, out: *mut i32) -> i32 {
    compare(this, other, which, out, true)
}

#[winelib::callback]
unsafe fn shift_start(
    this: Obj,
    ec: u32,
    by: i32,
    moved: *mut i32,
    halt: *const TF_HALTCOND,
) -> i32 {
    if !halt.is_null() {
        return NOT_IMPL;
    }
    if ec != COOKIE || editor(this).lock.get() == 0 || moved.is_null() {
        return INVALID;
    }
    let o = object(this);
    let (a, b) = o.span.get();
    let new = a.saturating_add_signed(by as isize).min(b);
    *moved = new as i32 - a as i32;
    o.span.set((new, b));
    0
}
#[winelib::callback]
unsafe fn shift_end(this: Obj, ec: u32, by: i32, moved: *mut i32, halt: *const TF_HALTCOND) -> i32 {
    if !halt.is_null() {
        return NOT_IMPL;
    }
    let ed = editor(this);
    if ec != COOKIE || ed.lock.get() == 0 || moved.is_null() {
        return INVALID;
    }
    let o = object(this);
    let (a, b) = o.span.get();
    let new = b
        .saturating_add_signed(by as isize)
        .min(ed.text.borrow().len())
        .max(a);
    *moved = new as i32 - b as i32;
    o.span.set((a, new));
    0
}
