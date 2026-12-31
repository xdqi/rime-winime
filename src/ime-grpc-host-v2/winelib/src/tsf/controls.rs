//! Standalone, opt-in ABI controls. No installed TIP, listener or RPC client.
use super::*;
use com::Implement;

#[winelib::implement(com::ITfEditSession, com::ITextStoreACPSink, com::ITfTextEditSink)]
struct Client {
    context: Obj,
    store: Obj,
    grants: Cell<u32>,
    changes: Cell<u32>,
    end_edits: Cell<u32>,
    locked_len: Cell<i32>,
    complete: Cell<bool>,
}

impl com::ITfEditSession_Impl for Client {
    unsafe fn DoEditSession(&self, ec: u32) -> i32 {
        self.grants.set(self.grants.get() + 1);
        let status = self.exercise(ec);
        self.complete.set(status.is_ok());
        status.err().unwrap_or(0)
    }
}
impl Client {
    unsafe fn exercise(&self, ec: u32) -> com::Result<()> {
        let context = com::ITfContext::from_borrowed(self.context)?;
        let insert = context.cast::<com::ITfInsertAtSelection>()?;
        let text = mem::wstr("a𠀀").map_err(|_| OOM)?;
        let range = com::ITfRange::from_raw(output(|out| {
            w::ITfInsertAtSelection_InsertTextAtSelection(
                insert.as_raw(),
                ec,
                0,
                text.as_ptr(),
                3,
                out,
            )
        })?)?;
        let acp = range.cast::<com::ITfRangeACP>()?;
        let mut start = mem::new(-1i32).map_err(|_| OOM)?;
        let mut len = mem::new(-1i32).map_err(|_| OOM)?;
        ok(w::ITfRangeACP_GetExtent(
            acp.as_raw(),
            &mut *start,
            &mut *len,
        ))?;
        if (*start, *len) != (0, 3) {
            return Err(NOT_IMPL);
        }
        let prop_id = mem::new(guid(0x01234567_89ab_cdef_80ab_fedcba987654)).map_err(|_| OOM)?;
        let prop = com::ITfProperty::from_raw(output(|out| {
            w::ITfContext_GetProperty(self.context, &*prop_id, out)
        })?)?;
        let mut v = mem::new(w::tagVARIANT::default()).map_err(|_| OOM)?;
        v.Anonymous.Anonymous.vt = 3;
        v.Anonymous.Anonymous.Anonymous.lVal = 42;
        ok(w::ITfProperty_SetValue(
            prop.as_raw(),
            ec,
            range.as_raw(),
            &*v,
        ))?;
        v.Anonymous.Anonymous.Anonymous.lVal = 0;
        ok(w::ITfProperty_GetValue(
            prop.as_raw(),
            ec,
            range.as_raw(),
            &mut *v,
        ))?;
        if v.Anonymous.Anonymous.vt != 3 || v.Anonymous.Anonymous.Anonymous.lVal != 42 {
            return Err(NOT_IMPL);
        }
        ok(w::VariantClear(&mut *v))?;
        let cc = context.cast::<com::ITfContextComposition>()?;
        let c = com::ITfComposition::from_raw(output(|out| {
            w::ITfContextComposition_StartComposition(
                cc.as_raw(),
                ec,
                range.as_raw(),
                ptr::null_mut(),
                out,
            )
        })?)?;
        let seq = com::IEnumITfCompositionView::from_raw(output(|out| {
            w::ITfContextComposition_FindComposition(cc.as_raw(), ec, ptr::null_mut(), out)
        })?)?;
        let mut count = mem::new(0u32).map_err(|_| OOM)?;
        let view = com::ITfCompositionView::from_raw(output(|out| {
            w::IEnumITfCompositionView_Next(seq.as_raw(), 1, out, &mut *count)
        })?)?;
        if *count != 1
            || c.cast::<com::IUnknown>()?.as_raw() != view.cast::<com::IUnknown>()?.as_raw()
        {
            return Err(NOT_IMPL);
        }
        ok(w::ITfComposition_EndComposition(c.as_raw(), ec))?;
        // Publish the retained view through the other owner interface. Both
        // property and enumeration must now observe the same native identity.
        let store = com::ITextStoreACP::from_borrowed(self.store)?;
        let owner = store.cast::<com::ITfContextOwnerCompositionSink>()?;
        let mut accepted = mem::new(0i32).map_err(|_| OOM)?;
        ok(w::ITfContextOwnerCompositionSink_OnStartComposition(
            owner.as_raw(),
            view.as_raw(),
            &mut *accepted,
        ))?;
        if *accepted == 0 {
            return Err(NOT_IMPL);
        }
        let native = com::IEnumITfCompositionView::from_raw(output(|out| {
            w::ITfContextComposition_FindComposition(cc.as_raw(), ec, range.as_raw(), out)
        })?)?;
        let key = mem::new(guid(0xe12ac060_af15_11d2_afc5_00105a2799b5)).map_err(|_| OOM)?;
        let composing = com::ITfProperty::from_raw(output(|out| {
            w::ITfContext_GetProperty(self.context, &*key, out)
        })?)?;
        ok(w::ITfProperty_GetValue(
            composing.as_raw(),
            ec,
            range.as_raw(),
            &mut *v,
        ))?;
        if v.Anonymous.Anonymous.vt != 3 || v.Anonymous.Anonymous.Anonymous.lVal != 1 {
            return Err(NOT_IMPL);
        }
        ok(w::VariantClear(&mut *v))?;
        ok(w::ITfContextOwnerCompositionSink_OnEndComposition(
            owner.as_raw(),
            view.as_raw(),
        ))?;
        let previous = com::ITfCompositionView::from_raw(output(|out| {
            w::IEnumITfCompositionView_Next(native.as_raw(), 1, out, &mut *count)
        })?)?;
        if previous.cast::<com::IUnknown>()?.as_raw() != view.cast::<com::IUnknown>()?.as_raw() {
            return Err(NOT_IMPL);
        }
        // An enumeration snapshot owns the old composition even after End.
        let saved = com::ITfRange::from_raw(output(|out| {
            w::ITfCompositionView_GetRange(view.as_raw(), out)
        })?)?;
        let saved = saved.cast::<com::ITfRangeACP>()?;
        ok(w::ITfRangeACP_GetExtent(
            saved.as_raw(),
            &mut *start,
            &mut *len,
        ))?;
        if (*start, *len) != (0, 3) {
            return Err(NOT_IMPL);
        }
        Ok(())
    }
}
impl com::ITfTextEditSink_Impl for Client {
    unsafe fn OnEndEdit(&self, ctx: Obj, ec: u32, record: Obj) -> i32 {
        let mut selected = mem::new(0i32).unwrap();
        if ctx == self.context
            && w::ITfEditRecord_GetSelectionStatus(record, &mut *selected) == 0
            && *selected != 0
        {
            // GetSelection transfers one owned range, independent of an
            // extra AddRef the caller may make during its read grant.
            let mut sel = mem::new(w::TF_SELECTION::default()).unwrap();
            let mut count = mem::new(0u32).unwrap();
            let hr = w::ITfContext_GetSelection(ctx, ec, u32::MAX, 1, &mut *sel, &mut *count);
            if hr != 0 || *count != 1 || unpack(sel.range).is_null() {
                return NOT_IMPL;
            }
            let range = unpack(sel.range);
            assert_eq!(w::IUnknown_AddRef(range), 2);
            assert_eq!(w::IUnknown_Release(range), 1);
            assert_eq!(w::IUnknown_Release(range), 0);
            self.end_edits.set(self.end_edits.get() + 1);
        }
        0
    }
}
impl com::ITextStoreACPSink_Impl for Client {
    unsafe fn OnLockGranted(&self, _: u32) -> i32 {
        let mut end = mem::new(-1i32).unwrap();
        let hr = w::ITextStoreACP_GetEndACP(self.store, &mut *end);
        self.locked_len.set(*end);
        hr
    }
    unsafe fn OnTextChange(&self, _: u32, change: *const w::TS_TEXTCHANGE) -> i32 {
        if !change.is_null() {
            self.changes.set(self.changes.get() + 1);
        }
        0
    }
    unsafe fn OnSelectionChange(&self) -> i32 {
        0
    }
    unsafe fn OnLayoutChange(&self, _: i32, _: u32) -> i32 {
        0
    }
    unused! {OnStatusChange(u32);OnAttrsChange(i32,i32,u32,*const GUID);OnStartEditTransaction();OnEndEditTransaction();}
}

mod behavior;
mod manager;

pub(crate) fn run() -> Result<(), String> {
    unsafe {
        check().map_err(|hr| format!("TSF editor control failed: {hr:#x}"))?;
        manager::check().map_err(|hr| format!("TSF manager control failed: {hr:#x}"))?;
    }
    eprintln!("TSF controls: PASS async=1 cancelled=1 utf16=3 notifications=2 composition=1 native_view=1 property=42 selection=1 events=6 langbar=1 preserved=1 behavior=5 replay=0");
    Ok(())
}
unsafe fn check() -> com::Result<()> {
    ok(w::CoInitializeEx(ptr::null_mut(), 2))?;
    let _apartment = Apartment;
    let editor = editor::Editor::new(Default::default(), 1, false);
    let host = Host {
        state: TsfHostState::new(create(CLSID_TM)?, 1)?,
        subscriptions: Default::default(),
        singles: Default::default(),
    }
    .into_com()?;
    let activation = ui_less::Activation::start(host.cast()?, false)?;
    let bar = host.cast::<com::ITfLangBarItemMgr>()?;
    let mut n = mem::new(u32::MAX).map_err(|_| OOM)?;
    ok(w::ITfLangBarItemMgr_GetItemNum(bar.as_raw(), &mut *n))?;
    assert_eq!(*n, 0);
    let iter = com::IEnumTfLangBarItems::from_raw(output(|out| {
        w::ITfLangBarItemMgr_EnumItems(bar.as_raw(), out)
    })?)?;
    let mut item = mem::new(Slot::default()).map_err(|_| OOM)?;
    assert_eq!(
        w::IEnumTfLangBarItems_Next(iter.as_raw(), 1, &mut *item, &mut *n),
        1
    );
    assert_eq!(*n, 0);
    let doc = activation.manager.CreateDocumentMgr()?;
    let mut native_cookie = mem::new(0u32).map_err(|_| OOM)?;
    let native = com::ITfContext::from_raw(output(|out| {
        w::ITfDocumentMgr_CreateContext(
            doc.as_raw(),
            activation.client,
            0,
            ptr::null_mut(),
            out,
            &mut *native_cookie,
        )
    })?)?;
    #[cfg(winelib_target = "x86_64")]
    editor::selection::check(&native)?;
    let context = editor.context(native.as_raw());
    let store = editor.store(Window::default());
    let client = Client {
        context,
        store,
        grants: Cell::default(),
        changes: Cell::default(),
        end_edits: Cell::default(),
        locked_len: Cell::new(-1),
        complete: Cell::default(),
    }
    .into_com()?;
    let edit = client.cast::<com::ITfEditSession>()?;
    let sink = client.cast::<com::ITextStoreACPSink>()?;
    let iid = mem::new(com::ITextStoreACPSink::IID).map_err(|_| OOM)?;
    ok(w::ITextStoreACP_AdviseSink(store, &*iid, sink.as_raw(), 7))?;
    let source = com::ITfContext::from_borrowed(context)?.cast::<com::ITfSource>()?;
    let iid = mem::new(com::ITfTextEditSink::IID).map_err(|_| OOM)?;
    let mut cookie = mem::new(0u32).map_err(|_| OOM)?;
    ok(w::ITfSource_AdviseSink(
        source.as_raw(),
        &*iid,
        client.as_raw(),
        &mut *cookie,
    ))?;
    let mut status = mem::new(-1i32).map_err(|_| OOM)?;
    ok(w::ITfContext_RequestEditSession(
        context,
        1,
        edit.as_raw(),
        6 | 8,
        &mut *status,
    ))?;
    assert_eq!(*status, 0x40300);
    assert_eq!(client.grants.get(), 0);
    assert!(editor.pending());
    assert!(!editor.drain());
    assert!(client.complete.get());
    assert_eq!(
        (
            client.grants.get(),
            client.end_edits.get(),
            client.changes.get()
        ),
        (1, 1, 1)
    );
    ok(w::ITextStoreACP_RequestLock(store, 3, &mut *status))?;
    ok(*status)?;
    assert_eq!(client.locked_len.get(), 3);
    assert_eq!(editor.take_commit().as_deref(), Some("a𠀀"));
    assert_eq!(client.changes.get(), 2);
    assert_eq!(editor.take_commit(), None);
    ok(w::ITfSource_UnadviseSink(source.as_raw(), *cookie))?;
    drop(source);
    ok(w::ITextStoreACP_UnadviseSink(store, sink.as_raw()))?;
    ok(w::ITfContext_RequestEditSession(
        context,
        1,
        edit.as_raw(),
        6 | 8,
        &mut *status,
    ))?;
    editor.detach();
    assert!(!editor.drain());
    assert_eq!(client.grants.get(), 1);
    assert!(editor.balanced());
    Ok(())
}
