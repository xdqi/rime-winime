//! Native Google Japanese Input holds the initial GetSelection reference
//! past apartment shutdown. Give it an independent COM identity, not an
//! ownership edge to the editor. Only the owning STA may follow the link.
use super::*;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Weak};
use std::thread::{self, ThreadId};
use w::TF_HALTCOND;

#[repr(C)]
pub(super) struct Selection {
    table: &'static w::ITfRangeACP_Vtbl,
    owner: ThreadId,
    target: AtomicPtr<Object>,
}

impl Selection {
    pub(super) unsafe fn publish(ed: &Editor, out: Out) -> i32 {
        let handle = Arc::new(Self {
            table: &TABLE,
            owner: thread::current().id(),
            target: AtomicPtr::default(),
        });
        let mut range = Object::new(ed, RANGE, &ed.tables.range);
        range.extra.set_selection(Arc::downgrade(&handle));
        let hr = ed.publish(range, ed.selection.get(), out);
        if hr == 0 {
            handle.target.store((*out).cast(), Ordering::Release);
            *out = Arc::into_raw(handle).cast_mut().cast();
        }
        hr
    }

    // No dereference of the apartment pointer on a foreign thread, even if
    // the final external Release races with teardown on the owner.
    fn target(&self) -> *mut Object {
        let target = self.target.load(Ordering::Acquire);
        if target.is_null() || self.owner != thread::current().id() {
            return ptr::null_mut();
        }
        target
    }
}

impl Drop for Selection {
    fn drop(&mut self) {
        let target = self.target();
        if !target.is_null() {
            // The handle's sole internal anchor, not a caller's COM reference.
            unsafe { release(target.cast()) };
        }
    }
}

pub(super) fn disconnect(link: &Weak<Selection>) {
    if let Some(handle) = link.upgrade() {
        handle.target.store(ptr::null_mut(), Ordering::Release);
    }
}

#[winelib::callback]
unsafe fn query(this: Obj, iid: *const GUID, out: Out) -> i32 {
    if invalid(out) {
        return INVALID;
    }
    *out = ptr::null_mut();
    if invalid(iid) {
        return INVALID;
    }
    if !matches!(value(&*iid), UNKNOWN | RANGE | extra::RANGE_ACP) {
        return NO_INTERFACE;
    }
    Arc::increment_strong_count(this.cast::<Selection>());
    *out = this;
    0
}

#[winelib::callback]
unsafe fn add(this: Obj) -> u32 {
    let handle = std::mem::ManuallyDrop::new(Arc::from_raw(this.cast::<Selection>()));
    Arc::increment_strong_count(this.cast::<Selection>());
    Arc::strong_count(&handle) as u32
}

#[winelib::callback]
unsafe fn remove(this: Obj) -> u32 {
    let handle = Arc::from_raw(this.cast::<Selection>());
    (Arc::strong_count(&handle) - 1) as u32
}

// Keep the vtable and IUnknown valid after disconnection, including for a
// caller that saved a method pointer. The inner range never escapes via QI.
macro_rules! forward {
    ($($name:ident($($arg:ident: $ty:ty),*) $(=> $out:ident)?;)*) => {
        $(
            #[allow(non_snake_case)]
            #[winelib::callback]
            unsafe fn $name(this: Obj, $($arg: $ty),*) -> i32 {
                let range = (*this.cast::<Selection>()).target();
                if range.is_null() {
                    $(if !invalid($out) { *$out = ptr::null_mut(); })?
                    return DISCONNECTED;
                }
                let table = &*(*range).vt.cast::<w::ITfRangeACP_Vtbl>();
                (table.$name)(range.cast(), $($arg),*)
            }
        )*
        static TABLE: w::ITfRangeACP_Vtbl = w::ITfRangeACP_Vtbl {
            base__: w::IUnknown_Vtbl { QueryInterface: query, AddRef: add, Release: remove },
            $($name,)*
        };
    };
}
forward! {
    GetText(ec: u32, flags: u32, dest: *mut u16, max: u32, copied: *mut u32);
    SetText(ec: u32, flags: u32, text: *const u16, len: i32);
    GetFormattedText(ec: u32, out: Out) => out;
    GetEmbedded(ec: u32, service: *const GUID, iid: *const GUID, out: Out) => out;
    InsertEmbedded(ec: u32, flags: u32, data: Obj);
    ShiftStart(ec: u32, by: i32, moved: *mut i32, halt: *const TF_HALTCOND);
    ShiftEnd(ec: u32, by: i32, moved: *mut i32, halt: *const TF_HALTCOND);
    ShiftStartToRange(ec: u32, other: Obj, which: i32);
    ShiftEndToRange(ec: u32, other: Obj, which: i32);
    ShiftStartRegion(ec: u32, direction: i32, moved: *mut i32);
    ShiftEndRegion(ec: u32, direction: i32, moved: *mut i32);
    IsEmpty(ec: u32, empty: *mut i32);
    Collapse(ec: u32, which: i32);
    IsEqualStart(ec: u32, other: Obj, which: i32, equal: *mut i32);
    IsEqualEnd(ec: u32, other: Obj, which: i32, equal: *mut i32);
    CompareStart(ec: u32, other: Obj, which: i32, order: *mut i32);
    CompareEnd(ec: u32, other: Obj, which: i32, order: *mut i32);
    AdjustForInsert(ec: u32, length: u32, insert: *mut i32);
    GetGravity(start: *mut i32, end: *mut i32);
    SetGravity(ec: u32, start: i32, end: i32);
    Clone(out: Out) => out;
    GetContext(out: Out) => out;
    GetExtent(start: *mut i32, len: *mut i32);
    SetExtent(start: i32, len: i32);
}

#[cfg(tsf_controls)]
pub(in crate::tsf) unsafe fn check(native: &com::ITfContext) -> com::Result<()> {
    let ed = Editor::new(Default::default(), GOOGLE_JA, true);
    let weak = Rc::downgrade(&ed);
    let ctx = ed.context(native.as_raw());
    ed.lock.set(Some(Grant {
        client: 1,
        write: true,
    }));
    let mut sel = w::TF_SELECTION::default();
    let mut n = 0;
    ok(w::ITfContext_GetSelection(
        ctx,
        COOKIE,
        u32::MAX,
        1,
        &mut sel,
        &mut n,
    ))?;
    assert_eq!(n, 1);
    let range = com::ITfRange::from_raw(sel.range)?;
    let raw = range.as_raw();
    let table = &*(*raw.cast::<*const w::ITfRangeACP_Vtbl>());
    let mut start = -1;
    let mut len = -1;
    ok((table.GetExtent)(raw, &mut start, &mut len))?;
    assert_eq!((start, len), (0, 0));
    let prop_id = guid(0x01234567_89ab_cdef_80ab_fedcba987654);
    let property =
        com::ITfProperty::from_raw(output(|out| w::ITfContext_GetProperty(ctx, &prop_id, out))?)?;
    let mut v = w::tagVARIANT::default();
    v.Anonymous.Anonymous.vt = 3;
    v.Anonymous.Anonymous.Anonymous.lVal = 42;
    ok(w::ITfProperty_SetValue(property.as_raw(), COOKIE, raw, &v))?;
    v.Anonymous.Anonymous.Anonymous.lVal = 0;
    ok(w::ITfProperty_GetValue(
        property.as_raw(),
        COOKIE,
        raw,
        &mut v,
    ))?;
    assert_eq!(v.Anonymous.Anonymous.Anonymous.lVal, 42);
    ok(w::VariantClear(&mut v))?;
    drop(property);
    ok(w::ITfContext_GetSelection(
        ctx, COOKIE, 0, 1, &mut sel, &mut n,
    ))?;
    assert_ne!(raw, sel.range);
    assert_eq!(w::IUnknown_Release(sel.range), 0);
    assert_eq!(ed.live.borrow().len(), 1);
    ed.lock.set(None);
    ed.detach();
    assert!(ed.balanced());
    drop(ed);
    assert!(weak.upgrade().is_none());
    for iid in [UNKNOWN, RANGE, extra::RANGE_ACP] {
        let face = qi(raw, iid)?;
        assert_eq!(face, raw);
        assert_eq!(w::IUnknown_Release(face), 1);
    }
    let mut out = raw;
    assert_eq!((table.GetContext)(raw, &mut out), DISCONNECTED);
    assert!(out.is_null());
    assert_eq!((table.Clone)(raw, &mut out), DISCONNECTED);
    assert_eq!((table.GetExtent)(raw, &mut start, &mut len), DISCONNECTED);
    assert_eq!((table.SetExtent)(raw, 0, 0), DISCONNECTED);
    assert_eq!(w::IUnknown_Release(range.into_raw()), 0);
    eprintln!("TSF selection lifetime: PASS property=42 editor_dropped=1 late_release=0");
    Ok(())
}
