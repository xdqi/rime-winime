//! A deliberately narrow, synchronous, read-only store for the built-in TSF control.
//! The caller keeps the last reference; this is not a general COM server.
use super::{assert_same_identity, equal, guid, mem, ok, w, Obj, GUID, UNKNOWN};
use std::{cell::Cell, ffi::c_void, ptr};
use winelib::{wow64::Handle32, ConstPtr32, Ptr32};

const STORE: GUID = guid(0x28888fe3_c2a0_483a_a3ea_8cb1ce51ff3d);
const SINK: GUID = guid(0x22d44c94_a419_4542_a272_ae26093ececf);
const EDIT: GUID = guid(0xaa80e803_2021_11d2_93e0_0060b067b86e);
const SYNC_READ: u32 = 3;
const NO_LOCK: i32 = 0x80040201u32 as i32;
const DISCONNECTED: i32 = 0x80040504u32 as i32;
const NOT_IMPL: i32 = 0x80004001u32 as i32;

// Each object exposes exactly one interface plus its IUnknown prefix. Both
// objects and their vtables remain at stable guest addresses until disconnect.
#[repr(C)]
struct Header {
    vtable: ConstPtr32<c_void>,
    iid: GUID,
    tid: u32,
    refs: Cell<u32>,
}
impl Header {
    fn new<T>(table: &T, iid: GUID, tid: u32) -> Self {
        Self {
            vtable: ConstPtr32::try_from_ptr(ptr::from_ref(table).cast()).unwrap(),
            iid,
            tid,
            refs: Cell::new(1),
        }
    }
    unsafe fn get<'a>(this: Obj) -> &'a Self {
        let h = &*this.cast::<Self>();
        assert_eq!(w::GetCurrentThreadId(), h.tid);
        h
    }
    fn retain(&self) -> u32 {
        let n = self.refs.get() + 1;
        self.refs.set(n);
        n
    }
}
#[winelib::callback]
unsafe fn query(this: Obj, iid: *const GUID, out: *mut Ptr32<c_void>) -> i32 {
    let h = Header::get(this);
    if out.is_null() {
        return 0x80004003u32 as i32;
    }
    *out = Ptr32::null();
    if iid.is_null() || !(equal(&*iid, &UNKNOWN) || equal(&*iid, &h.iid)) {
        return 0x80004002u32 as i32;
    }
    *out = Ptr32::try_from_ptr(this).unwrap();
    h.retain();
    0
}
#[winelib::callback]
unsafe fn retain(this: Obj) -> u32 {
    Header::get(this).retain()
}
#[winelib::callback]
unsafe fn release(this: Obj) -> u32 {
    let h = Header::get(this);
    let n = h.refs.get();
    assert!(n > 1);
    h.refs.set(n - 1);
    n - 1
}
fn unknown() -> w::IUnknown_Vtbl {
    winelib::abi!(w::IUnknown_Vtbl {
        QueryInterface: query,
        AddRef: retain,
        Release: release
    })
}

#[repr(C)]
struct Store {
    header: Header,
    sink: Cell<Obj>,
    locked: Cell<bool>,
    locks: Cell<u32>,
    selections: Cell<u32>,
    statuses: Cell<u32>,
}
impl Store {
    unsafe fn get<'a>(this: Obj) -> &'a Self {
        assert!(equal(&Header::get(this).iid, &STORE));
        &*this.cast::<Self>()
    }
}
#[winelib::callback]
unsafe fn advise(this: Obj, iid: *const GUID, sink: Obj, _: u32) -> i32 {
    let store = Store::get(this);
    assert!(equal(&*iid, &SINK) && !sink.is_null() && store.sink.get().is_null());
    // The QI output must be a low four-byte slot even during a callback.
    let mut slot = mem::new(Ptr32::<c_void>::null()).unwrap();
    ok(
        w::IUnknown_QueryInterface(sink, iid, &mut *slot),
        "QI store sink",
    );
    assert_same_identity(slot.as_ptr(), sink);
    store.sink.set(slot.as_ptr());
    0
}
#[winelib::callback]
unsafe fn unadvise(this: Obj, sink: Obj) -> i32 {
    let store = Store::get(this);
    let held = store.sink.get();
    assert!(!store.locked.get());
    assert_same_identity(held, sink);
    store.sink.set(ptr::null_mut());
    w::IUnknown_Release(held);
    0
}
#[winelib::callback]
unsafe fn status(this: Obj, out: *mut w::TS_STATUS) -> i32 {
    let store = Store::get(this);
    store.statuses.set(store.statuses.get() + 1);
    out.write(w::TS_STATUS {
        dwDynamicFlags: 1,
        dwStaticFlags: 8,
    }); // read-only, no hidden text
    0
}
#[winelib::callback]
unsafe fn request(this: Obj, flags: u32, result: *mut i32) -> i32 {
    let store = Store::get(this);
    assert_eq!(flags, SYNC_READ);
    assert!(!store.sink.get().is_null() && !store.locked.replace(true));
    store.locks.set(store.locks.get() + 1);
    // OnLockGranted synchronously re-enters the edit session and then this
    // store. Never hold an exclusive borrow of the store across that call.
    *result = w::ITextStoreACPSink_OnLockGranted(store.sink.get(), flags);
    assert!(store.locked.replace(false));
    0
}
#[winelib::callback]
unsafe fn selection(
    this: Obj,
    index: u32,
    count: u32,
    out: *mut w::TS_SELECTION_ACP,
    fetched: *mut u32,
) -> i32 {
    let store = Store::get(this);
    *fetched = 0;
    if !store.locked.get() {
        return NO_LOCK;
    }
    assert_eq!((index, count), (0, 1));
    out.write(w::TS_SELECTION_ACP {
        acpStart: 1,
        acpEnd: 3,
        style: w::TS_SELECTIONSTYLE {
            ase: 2,
            fInterimChar: 0,
        },
    });
    *fetched = 1;
    store.selections.set(store.selections.get() + 1);
    0
}

// Direct round trip through the PE32 vtable. Do not infer ITfRange::GetText
// support from this: the Wine range implementation may return E_NOTIMPL.
#[winelib::callback]
#[expect(clippy::too_many_arguments, reason = "ITextStoreACP::GetText ABI")]
unsafe fn get_text(
    this: Obj,
    start: i32,
    end_acp: i32,
    text: *mut u16,
    capacity: u32,
    written: *mut u32,
    runs: *mut w::TS_RUNINFO,
    run_capacity: u32,
    run_count: *mut u32,
    next_acp: *mut i32,
) -> i32 {
    if !Store::get(this).locked.get() {
        return NO_LOCK;
    }
    // This fixture requests the selected two code units in one plain run.
    if (start, end_acp, capacity, run_capacity) != (1, 3, 2, 1) {
        return NOT_IMPL;
    }
    let units = ['你' as u16, '好' as u16];
    ptr::copy_nonoverlapping(units.as_ptr(), text, units.len());
    *written = 2;
    runs.write(w::TS_RUNINFO {
        uCount: 2,
        r#type: 0,
    });
    *run_count = 1;
    *next_acp = end_acp;
    0
}

#[winelib::callback]
#[expect(
    clippy::too_many_arguments,
    reason = "ITextStoreACP::FindNextAttrTransition ABI"
)]
unsafe fn next(
    _: Obj,
    _: i32,
    _: i32,
    _: u32,
    _: *const GUID,
    _: u32,
    _: *mut i32,
    _: *mut i32,
    _: *mut i32,
) -> i32 {
    NOT_IMPL
}

// Give every unused slot a correctly typed non-null callback. A table with
// null entries would make even an unexpected capability probe unsafe.
macro_rules! unused {
    ($($name:ident($($arg:ty),*);)*) => {$(
        #[winelib::callback]
        unsafe fn $name(_:Obj, $(_: $arg),*) -> i32 { NOT_IMPL }
    )*};
}
unused! {
    query_insert(i32,i32,u32,*mut i32,*mut i32);
    set_selection(u32,*const w::TS_SELECTION_ACP);
    set_text(u32,i32,i32,*const u16,u32,*mut w::TS_TEXTCHANGE);
    formatted(i32,i32,*mut Ptr32<c_void>);
    embedded(i32,*const GUID,*const GUID,*mut Ptr32<c_void>);
    can_embed(*const GUID,*const w::FORMATETC,*mut i32);
    insert(u32,i32,i32,Obj,*mut w::TS_TEXTCHANGE);
    insert_text(u32,*const u16,u32,*mut i32,*mut i32,*mut w::TS_TEXTCHANGE);
    insert_object(u32,Obj,*mut i32,*mut i32,*mut w::TS_TEXTCHANGE);
    supported(u32,u32,*const GUID);
    attrs(i32,u32,*const GUID,u32);
    retrieve(u32,*mut w::TS_ATTRVAL,*mut u32);
    end(*mut i32);
    view(*mut u32);
    point(u32,*const w::POINT,u32,*mut i32);
    extent(u32,i32,i32,*mut w::RECT,*mut i32);
    screen(u32,*mut w::RECT);
    window(u32,*mut Handle32);
}
fn store_vtable() -> w::ITextStoreACP_Vtbl {
    winelib::abi!(w::ITextStoreACP_Vtbl {
        base__: unknown(),
        AdviseSink: advise,
        UnadviseSink: unadvise,
        RequestLock: request,
        GetStatus: status,
        QueryInsert: query_insert,
        GetSelection: selection,
        SetSelection: set_selection,
        GetText: get_text,
        SetText: set_text,
        GetFormattedText: formatted,
        GetEmbedded: embedded,
        QueryInsertEmbedded: can_embed,
        InsertEmbedded: insert,
        InsertTextAtSelection: insert_text,
        InsertEmbeddedAtSelection: insert_object,
        RequestSupportedAttrs: supported,
        RequestAttrsAtPosition: attrs,
        RequestAttrsTransitioningAtPosition: attrs,
        FindNextAttrTransition: next,
        RetrieveRequestedAttrs: retrieve,
        GetEndACP: end,
        GetActiveView: view,
        GetACPFromPoint: point,
        GetTextExt: extent,
        GetScreenExt: screen,
        GetWnd: window,
    })
}

#[repr(C)]
struct Editor {
    header: Header,
    context: Obj,
    store: Obj,
    edits: Cell<u32>,
}
#[winelib::callback]
unsafe fn edit(this: Obj, cookie: u32) -> i32 {
    assert!(equal(&Header::get(this).iid, &EDIT));
    let editor = &*this.cast::<Editor>();
    let mut selected = mem::new(w::TF_SELECTION::default()).unwrap();
    let mut fetched = mem::new(0u32).unwrap();
    ok(
        w::ITfContext_GetSelection(editor.context, cookie, 0, 1, &mut *selected, &mut *fetched),
        "GetSelection",
    );
    assert_eq!(*fetched, 1);
    assert_eq!((selected.style.ase, selected.style.fInterimChar), (2, 0));
    assert!(!selected.range.is_null());
    w::IUnknown_Release(selected.range.as_ptr());
    // Check the selected UTF-16 range via the store's PE32 interface. The
    // surrounding code units must not be touched by the foreign callback.
    let mut text = mem::vec![0xffffu16;4].unwrap();
    let mut run = mem::new(w::TS_RUNINFO {
        uCount: 0,
        r#type: -1,
    })
    .unwrap();
    let mut written = mem::new(0u32).unwrap();
    let mut count = mem::new(0u32).unwrap();
    let mut next_pos = mem::new(-1i32).unwrap();
    ok(
        w::ITextStoreACP_GetText(
            editor.store,
            1,
            3,
            text.as_mut_ptr().add(1),
            2,
            &mut *written,
            &mut *run,
            1,
            &mut *count,
            &mut *next_pos,
        ),
        "ITextStoreACP::GetText",
    );
    assert_eq!((text[0], text[3]), (0xffff, 0xffff));
    assert_eq!(String::from_utf16(&text[1..3]).unwrap(), "你好");
    assert_eq!(
        (*written, *count, *next_pos, run.uCount, run.r#type),
        (2, 1, 3, 2, 0)
    );
    editor.edits.set(editor.edits.get() + 1);
    0
}

pub(super) unsafe fn exercise(doc: Obj, client: u32, tid: u32) {
    let vt = mem::new(store_vtable()).unwrap();
    let store = mem::new(Store {
        header: Header::new(&*vt, STORE, tid),
        sink: Cell::new(ptr::null_mut()),
        locked: false.into(),
        locks: 0.into(),
        selections: 0.into(),
        statuses: 0.into(),
    })
    .unwrap();
    let mut output = mem::new(Ptr32::<c_void>::null()).unwrap();
    let mut cookie = mem::new(0u32).unwrap();
    let mut state = mem::new(w::TS_STATUS::default()).unwrap();
    let this = ptr::from_ref(&*store).cast_mut().cast();
    ok(
        w::ITfDocumentMgr_CreateContext(doc, client, 0, this, &mut *output, &mut *cookie),
        "CreateContext",
    );
    let context = output.as_ptr();
    assert!(!context.is_null() && store.header.refs.get() > 1);
    ok(w::ITfDocumentMgr_Push(doc, context), "Push");
    assert!(!store.sink.get().is_null());
    ok(w::ITfContext_GetStatus(context, &mut *state), "GetStatus");
    assert_eq!((state.dwDynamicFlags, state.dwStaticFlags), (1, 8));
    assert_ne!(store.statuses.get(), 0);
    let vt_edit = mem::new(winelib::abi!(w::ITfEditSession_Vtbl {
        base__: unknown(),
        DoEditSession: edit
    }))
    .unwrap();
    let editor = mem::new(Editor {
        header: Header::new(&*vt_edit, EDIT, tid),
        context,
        store: this,
        edits: 0.into(),
    })
    .unwrap();
    let mut result = mem::new(NOT_IMPL).unwrap();
    for n in 1..=4 {
        *result = NOT_IMPL;
        ok(
            w::ITfContext_RequestEditSession(
                context,
                client,
                ptr::from_ref(&*editor).cast_mut().cast(),
                SYNC_READ,
                &mut *result,
            ),
            "RequestEditSession",
        );
        assert_eq!(*result, 0);
        assert_eq!(
            (
                store.locks.get(),
                editor.edits.get(),
                store.selections.get()
            ),
            (n, n, n)
        );
        assert_eq!(editor.header.refs.get(), 1);
        assert!(!store.locked.get());
    }
    // After the edit returns the same store must no longer allow reads.
    let mut denied = mem::new(w::TS_SELECTION_ACP::default()).unwrap();
    let mut fetched = mem::new(1u32).unwrap();
    assert_eq!(
        w::ITextStoreACP_GetSelection(this, 0, 1, &mut *denied, &mut *fetched),
        NO_LOCK
    );
    assert_eq!(*fetched, 0);
    ok(w::ITfDocumentMgr_Pop(doc, 1), "Pop");
    assert!(store.sink.get().is_null());
    assert_eq!(w::ITfContext_GetStatus(context, &mut *state), DISCONNECTED);
    w::IUnknown_Release(context);
    assert_eq!(store.header.refs.get(), 1);
    println!("TextStore tid={tid} locks=4 edits=4 selections=4 utf16=你好 unlocked=denied disconnected refs=1");
}
