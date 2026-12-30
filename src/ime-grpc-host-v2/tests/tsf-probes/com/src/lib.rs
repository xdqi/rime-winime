//! Live PE32 COM control. No IME, provider DLL or host snapshot ABI.
use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicU32, Ordering::SeqCst},
};
use w::{mem, GUID};
use winelib::{ConstPtr32, Ptr32};
mod store;
type Obj = *mut c_void;
const fn guid(id: u128) -> GUID {
    let b = id.to_be_bytes();
    GUID {
        data1: (id >> 96) as u32,
        data2: (id >> 80) as u16,
        data3: (id >> 64) as u16,
        data4: [b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]],
    }
}
const CLASS: GUID = guid(0x529a9e6b_6587_4f23_ab9e_9c7d683e3c50);
const MANAGER: GUID = guid(0xaa80e801_2021_11d2_93e0_0060b067b86e);
const MANAGER_EX: GUID = guid(0x3e90ade3_7594_4cb0_bb58_69628f5f458c);
const SOURCE: GUID = guid(0x4ea48a35_60ae_446f_8fd6_e6a8d82459f7);
const EVENTS: GUID = guid(0xaa80e80e_2021_11d2_93e0_0060b067b86e);
const UI: GUID = guid(0xea1ea136_19df_11d7_a6d2_00065b84435c);
const UNKNOWN: GUID = guid(0x00000000_0000_0000_c000_000000000046);
fn equal(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}
// The first interface is also the canonical IUnknown. The UI interface has
// a different address but shares the object's lifetime and reference count.
#[repr(C)]
struct Sink {
    vt: ConstPtr32<w::ITfThreadMgrEventSink_Vtbl>,
    ui: ConstPtr32<w::ITfUIElementSink_Vtbl>,
    refs: AtomicU32,
    tid: u32,
    queries: AtomicU32,
    focus: AtomicU32,
    prev: AtomicU32,
    calls: AtomicU32,
    other_events: AtomicU32,
    ui_stage: AtomicU32,
}
const UI_OFFSET: usize = std::mem::offset_of!(Sink, ui);
impl Sink {
    unsafe fn get<'a>(this: Obj) -> &'a Self {
        let s = &*this.cast::<Self>();
        assert_eq!(w::GetCurrentThreadId(), s.tid);
        s
    }
    fn retain(&self) -> u32 {
        let old = self.refs.fetch_add(1, SeqCst);
        assert!((1..100).contains(&old));
        old + 1
    }
}
unsafe fn lookup(this: Obj, id: *const GUID, out: *mut Ptr32<c_void>) -> i32 {
    let s = Sink::get(this);
    s.queries.fetch_add(1, SeqCst);
    if out.is_null() {
        return 0x80004003u32 as i32;
    }
    *out = Ptr32::null();
    let Some(id) = id.as_ref() else {
        return 0x80004003u32 as i32;
    };
    let interface = if equal(id, &UNKNOWN) || equal(id, &EVENTS) {
        this
    } else if equal(id, &UI) {
        this.byte_add(UI_OFFSET)
    } else {
        return 0x80004002u32 as i32;
    };
    *out = Ptr32::try_from_ptr(interface).unwrap();
    s.retain();
    0
}
unsafe fn drop_ref(this: Obj) -> u32 {
    let old = Sink::get(this).refs.fetch_sub(1, SeqCst);
    assert!(old > 1);
    old - 1
}
#[winelib::callback]
unsafe fn query(this: Obj, id: *const GUID, out: *mut Ptr32<c_void>) -> i32 {
    lookup(this, id, out)
}
#[winelib::callback]
unsafe fn retain(this: Obj) -> u32 {
    Sink::get(this).retain()
}
#[winelib::callback]
unsafe fn release(this: Obj) -> u32 {
    drop_ref(this)
}
#[winelib::callback]
unsafe fn ui_query(this: Obj, id: *const GUID, out: *mut Ptr32<c_void>) -> i32 {
    lookup(this.byte_sub(UI_OFFSET), id, out)
}
#[winelib::callback]
unsafe fn ui_retain(this: Obj) -> u32 {
    Sink::get(this.byte_sub(UI_OFFSET)).retain()
}
#[winelib::callback]
unsafe fn ui_release(this: Obj) -> u32 {
    drop_ref(this.byte_sub(UI_OFFSET))
}
unsafe fn ui_step(this: Obj, id: u32, stage: u32) -> i32 {
    let s = Sink::get(this.byte_sub(UI_OFFSET));
    assert_eq!(id, 42);
    assert_eq!(s.ui_stage.swap(stage, SeqCst), stage - 1);
    0
}
#[winelib::callback]
unsafe fn ui_begin(this: Obj, id: u32, show: *mut i32) -> i32 {
    *show = 0;
    ui_step(this, id, 1)
}
#[winelib::callback]
unsafe fn ui_update(this: Obj, id: u32) -> i32 {
    ui_step(this, id, 2)
}
#[winelib::callback]
unsafe fn ui_end(this: Obj, id: u32) -> i32 {
    ui_step(this, id, 3)
}
#[winelib::callback]
unsafe fn event(this: Obj, _other: Obj) -> i32 {
    Sink::get(this).other_events.fetch_add(1, SeqCst);
    0
}
#[winelib::callback]
unsafe fn focus(this: Obj, new: Obj, old: Obj) -> i32 {
    let s = Sink::get(this);
    s.calls.fetch_add(1, SeqCst);
    s.focus.store(u32::try_from(new.addr()).unwrap(), SeqCst);
    s.prev.store(u32::try_from(old.addr()).unwrap(), SeqCst);
    if !new.is_null() {
        w::IUnknown_AddRef(new);
        w::IUnknown_Release(new);
    }
    0
}
fn ok(hr: i32, api: &str) {
    assert!(hr >= 0, "{api}: {hr:#x}");
}
// Only a query for IID_IUnknown is guaranteed to produce the same pointer
// through different interfaces. Keep both references live for the comparison.
unsafe fn assert_same_identity(a: Obj, b: Obj) {
    let iid = mem::new(UNKNOWN).unwrap();
    let [left, right] = [a, b].map(|object| {
        assert!(!object.is_null());
        let mut slot = mem::new(Ptr32::<c_void>::null()).unwrap();
        assert_eq!(w::IUnknown_QueryInterface(object, &*iid, &mut *slot), 0);
        assert!(!slot.is_null());
        slot.as_ptr()
    });
    assert_eq!(left, right);
    w::IUnknown_Release(right);
    w::IUnknown_Release(left);
}

unsafe fn exercise() -> winelib::Result<u32> {
    let tid = w::GetCurrentThreadId();
    let class = mem::new(CLASS)?;
    let mgr = mem::new(MANAGER)?;
    let mgr_ex = mem::new(MANAGER_EX)?;
    let mut flags = mem::new(u32::MAX)?;
    let source = mem::new(SOURCE)?;
    let events = mem::new(EVENTS)?;
    let unk = mem::new(UNKNOWN)?;
    let mut slot = mem::new(Ptr32::<c_void>::null())?;
    let mut client = mem::new(0u32)?;
    let mut cookie = mem::new(0u32)?;
    let vt = mem::new(winelib::abi!(w::ITfThreadMgrEventSink_Vtbl {
        base__: w::IUnknown_Vtbl {
            QueryInterface: query,
            AddRef: retain,
            Release: release
        },
        OnInitDocumentMgr: event,
        OnUninitDocumentMgr: event,
        OnSetFocus: focus,
        OnPushContext: event,
        OnPopContext: event,
    }))?;
    let ui_vt = mem::new(winelib::abi!(w::ITfUIElementSink_Vtbl {
        base__: w::IUnknown_Vtbl {
            QueryInterface: ui_query,
            AddRef: ui_retain,
            Release: ui_release
        },
        BeginUIElement: ui_begin,
        UpdateUIElement: ui_update,
        EndUIElement: ui_end,
    }))?;
    let s = mem::new(Sink {
        vt: ConstPtr32::try_from_ptr(&*vt)?,
        ui: ConstPtr32::try_from_ptr(&*ui_vt)?,
        refs: AtomicU32::new(1),
        tid,
        queries: 0.into(),
        focus: 0.into(),
        prev: 0.into(),
        calls: 0.into(),
        other_events: 0.into(),
        ui_stage: 0.into(),
    })?;
    let ui_iid = mem::new(UI)?;
    let mut ui_cookie = mem::new(0u32)?;
    let mut show = mem::new(1i32)?;
    let this = ptr::from_ref(&*s).cast_mut().cast();
    let init = w::CoInitializeEx(ptr::null_mut(), 2);
    ok(init, "CoInitializeEx");
    eprintln!("STA tid={tid} init={init}");
    ok(
        w::CoCreateInstance(&*class, ptr::null_mut(), 1, &*mgr, &mut *slot),
        "CoCreateInstance",
    );
    let tm = slot.as_ptr();
    assert!(!tm.is_null());
    *slot = Ptr32::null();
    ok(
        w::IUnknown_QueryInterface(tm, &*mgr_ex, &mut *slot),
        "QI ITfThreadMgrEx",
    );
    let ex = slot.as_ptr();
    assert!(!ex.is_null());
    ok(
        w::ITfThreadMgrEx_ActivateEx(ex, &mut *client, 0),
        "ActivateEx",
    );
    assert_ne!(*client, 0);
    let hr = w::ITfThreadMgrEx_GetActiveFlags(ex, &mut *flags);
    // Wine can expose the interface but leave this method unimplemented.
    assert!(
        hr == 0 || hr == 0x80004001u32 as i32,
        "GetActiveFlags: {hr:#x}"
    );
    if hr == 0 {
        assert_eq!(*flags, 0);
    }
    eprintln!("ActivateEx tid={tid} GetActiveFlags={hr:#x}");
    *slot = Ptr32::null();
    ok(
        w::IUnknown_QueryInterface(tm, &*source, &mut *slot),
        "QI ITfSource",
    );
    let src = slot.as_ptr();
    assert!(!src.is_null());
    assert_same_identity(src, tm);
    assert_same_identity(ex, tm);
    // Guest calls back into Rust, including a failed QI and the exact PE32 out slot.
    assert_eq!(
        w::IUnknown_QueryInterface(this, &*mgr, &mut *slot),
        0x80004002u32 as i32
    );
    assert!(slot.is_null());
    ok(
        w::IUnknown_QueryInterface(this, &*unk, &mut *slot),
        "sink identity",
    );
    assert_eq!(slot.as_ptr(), this);
    assert_eq!(w::IUnknown_Release(this), 1);
    *slot = Ptr32::null();
    assert_eq!(w::IUnknown_QueryInterface(this, &*ui_iid, &mut *slot), 0);
    let ui = slot.as_ptr();
    assert!(!ui.is_null() && ui != this);
    assert_same_identity(this, ui);
    assert_eq!(w::IUnknown_AddRef(ui), 3);
    assert_eq!(w::IUnknown_Release(ui), 2);
    // Pass the opposite interface to each registration. Wine has to QI the
    // object, and the two returned pointers must share one reference count.
    ok(
        w::ITfSource_AdviseSink(src, &*events, ui, &mut *cookie),
        "AdviseSink events",
    );
    assert_eq!(s.refs.load(SeqCst), 3);
    ok(
        w::ITfSource_AdviseSink(src, &*ui_iid, this, &mut *ui_cookie),
        "AdviseSink UI",
    );
    assert_ne!(*cookie, *ui_cookie);
    assert_eq!(s.refs.load(SeqCst), 4);
    // Registration is real, but no TIP produces UI events in this control.
    // Exercise the three methods directly through the secondary PE32 vtable.
    assert_eq!(w::ITfUIElementSink_BeginUIElement(ui, 42, &mut *show), 0);
    assert_eq!(*show, 0);
    assert_eq!(w::ITfUIElementSink_UpdateUIElement(ui, 42), 0);
    assert_eq!(w::ITfUIElementSink_EndUIElement(ui, 42), 0);
    assert_eq!(s.ui_stage.load(SeqCst), 3);
    assert_eq!(w::IUnknown_Release(ui), 3);
    eprintln!(
        "advised tid={tid} queries={} refs={} identity=shared ui=direct",
        s.queries.load(SeqCst),
        s.refs.load(SeqCst)
    );
    *slot = Ptr32::null();
    ok(
        w::ITfThreadMgr_CreateDocumentMgr(tm, &mut *slot),
        "CreateDocumentMgr",
    );
    let a = slot.as_ptr();
    assert!(!a.is_null());
    *slot = Ptr32::null();
    ok(
        w::ITfThreadMgr_CreateDocumentMgr(tm, &mut *slot),
        "CreateDocumentMgr",
    );
    let b = slot.as_ptr();
    assert!(!b.is_null());
    assert_ne!(a, b);
    let mut prev = ptr::null_mut::<c_void>();
    for i in 0..32 {
        let doc = if i % 2 == 0 { a } else { b };
        ok(w::ITfThreadMgr_SetFocus(tm, doc), "SetFocus");
        assert_eq!(s.focus.load(SeqCst) as usize, doc.addr());
        assert_eq!(s.prev.load(SeqCst) as usize, prev.addr());
        assert_eq!(s.calls.load(SeqCst), i + 1);
        prev = doc;
        *slot = Ptr32::null();
        ok(w::ITfThreadMgr_GetFocus(tm, &mut *slot), "GetFocus");
        assert_eq!(slot.as_ptr(), doc);
        w::IUnknown_Release(slot.as_ptr());
    }
    ok(
        w::ITfSource_UnadviseSink(src, *ui_cookie),
        "UnadviseSink UI",
    );
    assert_eq!(s.refs.load(SeqCst), 2);
    ok(
        w::ITfSource_UnadviseSink(src, *cookie),
        "UnadviseSink events",
    );
    assert_eq!(s.refs.load(SeqCst), 1);
    let other_events = s.other_events.load(SeqCst);
    ok(w::ITfThreadMgr_SetFocus(tm, a), "SetFocus after unregister");
    *slot = Ptr32::null();
    ok(
        w::ITfThreadMgr_GetFocus(tm, &mut *slot),
        "GetFocus after unregister",
    );
    assert_eq!(slot.as_ptr(), a);
    w::IUnknown_Release(slot.as_ptr());
    ok(
        w::ITfThreadMgr_SetFocus(tm, ptr::null_mut()),
        "SetFocus null",
    );
    // The live, non-null previous value must be overwritten on S_FALSE.
    assert_eq!(w::ITfThreadMgr_GetFocus(tm, &mut *slot), 1);
    assert!(slot.is_null());
    assert_eq!(s.calls.load(SeqCst), 32);
    store::exercise(a, *client, tid);
    w::IUnknown_Release(a);
    w::IUnknown_Release(b);
    w::IUnknown_Release(src);
    ok(w::ITfThreadMgrEx_Deactivate(ex), "inherited Deactivate");
    w::ITfThreadMgrEx_Release(ex);
    w::IUnknown_Release(tm);
    let maps = std::fs::read_to_string("/proc/self/maps")
        .unwrap()
        .to_lowercase();
    assert!(
        maps.contains("msctf.dll")
            && maps.contains("winelib_bridge.dll")
            && !maps.contains("ime_companion.dll")
    );
    w::CoUninitialize();
    assert_eq!(s.refs.load(SeqCst), 1);
    assert_eq!(s.calls.load(SeqCst), 32);
    assert_eq!(s.other_events.load(SeqCst), other_events);
    assert_eq!(s.ui_stage.load(SeqCst), 3);
    println!("STA tid={tid} focus=32 post-unadvise=0 refs=1 clean");
    Ok(tid)
}
static DROPS: AtomicU32 = AtomicU32::new(0);
struct Exit;
impl Drop for Exit {
    fn drop(&mut self) {
        DROPS.fetch_add(1, SeqCst);
    }
}
thread_local! {static GUARD:Exit=const{Exit};}
#[winelib::main]
fn main() -> winelib::Result<()> {
    let main = unsafe { exercise()? };
    assert_eq!(main, winelib::startup_thread_id());
    for expected in 1..=2 {
        let t = winelib::thread::try_spawn(|| {
            GUARD.with(|_| {});
            unsafe { exercise() }
        })?;
        let worker = t.join().unwrap()?;
        assert_ne!(worker, main);
        assert_eq!(DROPS.load(SeqCst), expected);
    }
    println!("COM PASS: 3 STA lifetimes, 96 OnSetFocus callbacks, 2 joined workers, no companion");
    Ok(())
}
