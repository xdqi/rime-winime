//! TSF bridge for managers that create an ITfContext without ITfContextComposition.
//! The native document still owns its own context and grants text-store locks.
//! Only the manually activated TIP sees these single-document STA adapters.
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::sync::Arc;
use windows::core::{
    implement, IUnknown, IUnknownImpl, Interface, Result, GUID, HRESULT, PCWSTR, PWSTR, VARIANT,
};
use windows::Win32::Foundation::{
    BOOL, E_INVALIDARG, E_NOTIMPL, E_POINTER, HWND, POINT, RECT, S_OK,
};
use windows::Win32::System::Com::{IDataObject, IEnumGUID};
use windows::Win32::UI::TextServices::*;

use super::diag::tsf_step;
use super::readiness::Activity;

pub(super) fn adapt(
    doc: ITfDocumentMgr,
    context: ITfContext,
    store: &ITextStoreACP,
    owner: GUID,
    activity: Arc<Activity>,
) -> Result<(ITfDocumentMgr, ITfContext)> {
    match context.cast::<ITfContextComposition>() {
        Ok(_) => return Ok((doc, context)),
        Err(e) if e.code() == windows::Win32::Foundation::E_NOINTERFACE => (),
        Err(e) => return Err(e),
    }
    tsf_step("[tsf] using host composition adapter");
    let document_ref = Rc::new(OnceCell::new());
    // Keep the live composition on the document. Its range retains the context,
    // so storing a strong reference on the context itself would make a cycle.
    let active = Rc::default();
    let context: ITfContext = HostContext {
        document: document_ref.clone(),
        native: context,
        store: store.clone(),
        owner,
        activity,
        lock: Rc::default(),
        values: Rc::default(),
        anchors: Rc::default(),
        active: Rc::downgrade(&active),
        layouts: RefCell::default(),
        next_layout: Cell::new(0x80000000),
    }
    .into();
    let document: ITfDocumentMgr = HostDocument {
        native: doc,
        top: context.clone(),
        active,
    }
    .into();
    let _ = document_ref.set(document.downgrade()?);
    Ok((document, context))
}

// Never pass a foreign context to Wine's Push: it initializes its own internal
// context type. Push happens on the original pair before installing this view.
#[implement(ITfDocumentMgr)]
struct HostDocument {
    native: ITfDocumentMgr,
    top: ITfContext,
    active: Rc<RefCell<Option<ITfCompositionView>>>,
}

impl ITfDocumentMgr_Impl for HostDocument_Impl {
    fn CreateContext(
        &self,
        _: u32,
        _: u32,
        _: Option<&IUnknown>,
        _: *mut Option<ITfContext>,
        _: *mut u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Push(&self, _: Option<&ITfContext>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Pop(&self, flags: u32) -> Result<()> {
        unsafe {
            self.native.Pop(flags)?;
        }
        self.active.take();
        Ok(())
    }
    fn GetTop(&self) -> Result<ITfContext> {
        unsafe {
            self.native.GetTop()?;
        }
        Ok(self.top.clone())
    }
    fn GetBase(&self) -> Result<ITfContext> {
        self.GetTop()
    }
    fn EnumContexts(&self) -> Result<IEnumTfContexts> {
        Err(E_NOTIMPL.into())
    }
}

#[derive(Clone, Copy)]
struct Grant {
    cookie: u32,
    client: u32,
    write: bool,
}
type Lock = Rc<Cell<Option<Grant>>>;

// Re-entrant requests by the same TIP share the outer grant. Recursing into
// the Wine 11.5 context would overwrite its single currentEditSession slot.
#[implement(ITfEditSession)]
struct Edit {
    activity: Arc<Activity>,
    lock: Lock,
    client: u32,
    write: bool,
    callback: ITfEditSession,
}
impl ITfEditSession_Impl for Edit_Impl {
    fn DoEditSession(&self, cookie: u32) -> Result<()> {
        let previous = self.lock.replace(Some(Grant {
            cookie,
            client: self.client,
            write: self.write,
        }));
        let result = unsafe { self.callback.DoEditSession(cookie) };
        self.activity.changed();
        self.lock.set(previous);
        result
    }
}

fn check(lock: &Lock, ec: u32, write: bool) -> Result<()> {
    match lock.get() {
        Some(grant) if grant.cookie == ec => {
            if write && !grant.write {
                Err(TF_E_READONLY.into())
            } else {
                Ok(())
            }
        }
        _ => Err(TF_E_NOLOCK.into()),
    }
}

#[implement(
    ITfContext,
    ITfContextComposition,
    ITfContextView,
    ITfInsertAtSelection,
    ITfCompartmentMgr,
    ITfSource
)]
struct HostContext {
    activity: Arc<Activity>,
    document: Rc<OnceCell<windows::core::Weak<ITfDocumentMgr>>>,
    native: ITfContext,
    store: ITextStoreACP,
    owner: GUID,
    lock: Lock,
    values: Values,
    active: ActiveComposition,
    layouts: RefCell<HashMap<u32, ITfTextLayoutSink>>,
    next_layout: Cell<u32>,
    anchors: Rc<Anchors>,
}

impl HostContext_Impl {
    fn range(&self, start: i32, end: i32) -> Result<ITfRange> {
        let range: ITfRangeACP = TextRange {
            context: self.to_interface(),
            store: self.store.clone(),
            lock: self.lock.clone(),
            anchors: self.anchors.clone(),
            span: self.anchors.create((start, end)),
        }
        .into();
        range.cast()
    }
}

impl ITfContext_Impl for HostContext_Impl {
    fn RequestEditSession(
        &self,
        tid: u32,
        session: Option<&ITfEditSession>,
        flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
    ) -> Result<HRESULT> {
        let session = session.ok_or(E_INVALIDARG)?;
        let write = flags.contains(TF_ES_READWRITE);
        if let Some(grant) = self.lock.get() {
            if grant.client != tid || (write && !grant.write) || flags.contains(TF_ES_ASYNC) {
                return Ok(TF_E_SYNCHRONOUS);
            }
            self.lock.set(Some(Grant { write, ..grant }));
            let result = unsafe { session.DoEditSession(grant.cookie) };
            self.activity.changed();
            self.lock.set(Some(grant));
            return Ok(result.map_or_else(|e| e.code(), |_| S_OK));
        }
        let edit: ITfEditSession = Edit {
            activity: self.activity.clone(),
            lock: self.lock.clone(),
            client: tid,
            write,
            callback: session.clone(),
        }
        .into();
        let result = unsafe { self.native.RequestEditSession(tid, &edit, flags) }?;
        // A sink may have been advised during the edit itself. Report layout
        // only after releasing the outer lock, without borrowing across COM.
        if self.anchors.layout_changed.replace(false) {
            let listeners: Vec<_> = self.layouts.borrow().values().cloned().collect();
            let context = self.to_interface::<ITfContext>();
            let view = self.to_interface::<ITfContextView>();
            for sink in listeners {
                let _ = unsafe { sink.OnLayoutChange(&context, TF_LC_CHANGE, &view) };
            }
        }
        Ok(result)
    }
    fn InWriteSession(&self, tid: u32) -> Result<BOOL> {
        Ok(self
            .lock
            .get()
            .is_some_and(|g| g.write && g.client == tid)
            .into())
    }
    fn GetSelection(
        &self,
        ec: u32,
        index: u32,
        count: u32,
        out: *mut TF_SELECTION,
        fetched: *mut u32,
    ) -> Result<()> {
        check(&self.lock, ec, false)?;
        if out.is_null() || fetched.is_null() || count == 0 {
            return Err(E_INVALIDARG.into());
        }
        let mut sel = [TS_SELECTION_ACP::default()];
        unsafe {
            self.store.GetSelection(index, &mut sel, fetched)?;
            if *fetched != 0 {
                let s = &sel[0];
                out.write(TF_SELECTION {
                    range: ManuallyDrop::new(Some(self.range(s.acpStart, s.acpEnd)?)),
                    style: TF_SELECTIONSTYLE {
                        ase: TfActiveSelEnd(s.style.ase.0),
                        fInterimChar: s.style.fInterimChar,
                    },
                });
            }
        }
        Ok(())
    }
    fn SetSelection(&self, ec: u32, count: u32, sel: *const TF_SELECTION) -> Result<()> {
        check(&self.lock, ec, true)?;
        if count != 1 {
            return Err(E_INVALIDARG.into());
        }
        let sel = unsafe { sel.as_ref() }.ok_or(E_POINTER)?;
        let (start, end) = extent(sel.range.as_ref())?;
        unsafe {
            self.store.SetSelection(&[TS_SELECTION_ACP {
                acpStart: start,
                acpEnd: end,
                style: TS_SELECTIONSTYLE {
                    ase: TsActiveSelEnd(sel.style.ase.0),
                    fInterimChar: sel.style.fInterimChar,
                },
            }])
        }
    }
    fn GetStart(&self, ec: u32) -> Result<ITfRange> {
        check(&self.lock, ec, false)?;
        self.range(0, 0)
    }
    fn GetEnd(&self, ec: u32) -> Result<ITfRange> {
        check(&self.lock, ec, false)?;
        let end = unsafe { self.store.GetEndACP()? };
        self.range(end, end)
    }
    fn GetActiveView(&self) -> Result<ITfContextView> {
        Ok(self.to_interface())
    }
    fn EnumViews(&self) -> Result<IEnumTfContextViews> {
        unsafe { self.native.EnumViews() }
    }
    fn GetStatus(&self) -> Result<TS_STATUS> {
        unsafe { self.store.GetStatus() }
    }
    fn GetProperty(&self, key: *const GUID) -> Result<ITfProperty> {
        let key = *unsafe { key.as_ref() }.ok_or(E_POINTER)?;
        Ok(Property {
            context: self.to_interface(),
            key,
            values: self.values.clone(),
            lock: self.lock.clone(),
        }
        .into())
    }
    fn GetAppProperty(&self, key: *const GUID) -> Result<ITfReadOnlyProperty> {
        unsafe { self.native.GetAppProperty(key) }
    }
    fn TrackProperties(
        &self,
        _: *const *const GUID,
        _: u32,
        _: *const *const GUID,
        _: u32,
    ) -> Result<ITfReadOnlyProperty> {
        Err(E_NOTIMPL.into())
    }
    fn EnumProperties(&self) -> Result<IEnumTfProperties> {
        Err(E_NOTIMPL.into())
    }
    fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        self.document
            .get()
            .and_then(|doc| doc.upgrade())
            .ok_or_else(|| TF_E_DISCONNECTED.into())
    }
    fn CreateRangeBackup(&self, _: u32, _: Option<&ITfRange>) -> Result<ITfRangeBackup> {
        Err(E_NOTIMPL.into())
    }
}

impl ITfContextView_Impl for HostContext_Impl {
    fn GetRangeFromPoint(&self, ec: u32, pt: *const POINT, flags: u32) -> Result<ITfRange> {
        check(&self.lock, ec, false)?;
        let position = unsafe {
            self.store
                .GetACPFromPoint(self.store.GetActiveView()?, pt, flags)?
        };
        self.range(position, position)
    }
    fn GetTextExt(
        &self,
        ec: u32,
        r: Option<&ITfRange>,
        rect: *mut RECT,
        clipped: *mut BOOL,
    ) -> Result<()> {
        check(&self.lock, ec, false)?;
        let (start, end) = extent(r)?;
        unsafe {
            self.store
                .GetTextExt(self.store.GetActiveView()?, start, end, rect, clipped)
        }
    }
    fn GetScreenExt(&self) -> Result<RECT> {
        unsafe { self.store.GetScreenExt(self.store.GetActiveView()?) }
    }
    fn GetWnd(&self) -> Result<HWND> {
        unsafe { self.store.GetWnd(self.store.GetActiveView()?) }
    }
}

impl ITfCompartmentMgr_Impl for HostContext_Impl {
    fn GetCompartment(&self, key: *const GUID) -> Result<ITfCompartment> {
        unsafe { self.native.cast::<ITfCompartmentMgr>()?.GetCompartment(key) }
    }
    fn ClearCompartment(&self, tid: u32, key: *const GUID) -> Result<()> {
        unsafe {
            self.native
                .cast::<ITfCompartmentMgr>()?
                .ClearCompartment(tid, key)
        }
    }
    fn EnumCompartments(&self) -> Result<IEnumGUID> {
        unsafe { self.native.cast::<ITfCompartmentMgr>()?.EnumCompartments() }
    }
}
impl ITfSource_Impl for HostContext_Impl {
    fn AdviseSink(&self, key: *const GUID, sink: Option<&IUnknown>) -> Result<u32> {
        if unsafe { key.as_ref() }.ok_or(E_POINTER)? == &ITfTextLayoutSink::IID {
            let listener = sink.ok_or(E_INVALIDARG)?.cast::<ITfTextLayoutSink>()?;
            let cookie = self.next_layout.get();
            self.next_layout.set(cookie.wrapping_add(1));
            self.layouts.borrow_mut().insert(cookie, listener);
            return Ok(cookie);
        }
        unsafe { self.native.cast::<ITfSource>()?.AdviseSink(key, sink) }
    }
    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        let removed = self.layouts.borrow_mut().remove(&cookie);
        if removed.is_some() {
            return Ok(());
        }
        unsafe { self.native.cast::<ITfSource>()?.UnadviseSink(cookie) }
    }
}

// Input buffers are borrowed for the duration of the COM method, never stored.
unsafe fn utf16(text: &PCWSTR, len: i32) -> Result<&[u16]> {
    if len == 0 {
        return Ok(&[]);
    }
    if text.is_null() || len < -1 {
        return Err(E_INVALIDARG.into());
    }
    if len == -1 {
        return Ok(text.as_wide());
    }
    Ok(std::slice::from_raw_parts(text.0, len as usize))
}
impl ITfInsertAtSelection_Impl for HostContext_Impl {
    fn InsertTextAtSelection(
        &self,
        ec: u32,
        flags: INSERT_TEXT_AT_SELECTION_FLAGS,
        text: &PCWSTR,
        len: i32,
    ) -> Result<ITfRange> {
        check(&self.lock, ec, flags.0 & TF_IAS_QUERYONLY.0 == 0)?;
        let (mut start, mut end) = (0, 0);
        let mut change = TS_TEXTCHANGE::default();
        unsafe {
            self.store.InsertTextAtSelection(
                flags.0 & (TS_IAS_QUERYONLY | TS_IAS_NOQUERY),
                utf16(text, len)?,
                &mut start,
                &mut end,
                &mut change,
            )?;
        }
        if flags.0 & TF_IAS_QUERYONLY.0 == 0 {
            self.anchors.change(&change);
        }
        if flags.0 & TF_IAS_NOQUERY.0 != 0 {
            self.range(change.acpStart, change.acpNewEnd)
        } else {
            self.range(start, end)
        }
    }
    fn InsertEmbeddedAtSelection(
        &self,
        _: u32,
        _: u32,
        _: Option<&IDataObject>,
    ) -> Result<ITfRange> {
        Err(E_NOTIMPL.into())
    }
}

impl ITfContextComposition_Impl for HostContext_Impl {
    fn StartComposition(
        &self,
        ec: u32,
        range: Option<&ITfRange>,
        sink: Option<&ITfCompositionSink>,
    ) -> Result<ITfComposition> {
        check(&self.lock, ec, true)?;
        let active = self.active.upgrade().ok_or(TF_E_DISCONNECTED)?;
        if active.borrow().is_some() {
            return Err(TF_E_COMPOSITION_REJECTED.into());
        }
        let owner_sink: ITfContextOwnerCompositionSink = self.store.cast()?;
        let composition: ITfComposition = Composition {
            active: self.active.clone(),
            range: unsafe { range.ok_or(E_INVALIDARG)?.Clone()? },
            owner: self.owner,
            owner_sink: owner_sink.clone(),
            sink: sink.cloned(),
            lock: self.lock.clone(),
            ended: Cell::new(false),
        }
        .into();
        let view = composition.cast::<ITfCompositionView>()?;
        if !unsafe { owner_sink.OnStartComposition(&view)? }.as_bool() {
            return Err(TF_E_COMPOSITION_REJECTED.into());
        }
        active.replace(Some(view));
        Ok(composition)
    }
    fn EnumCompositions(&self) -> Result<IEnumITfCompositionView> {
        let active = self.active.upgrade().ok_or(TF_E_DISCONNECTED)?;
        let item = active.borrow().clone();
        Ok(CompositionEnum::snapshot(item))
    }
    fn FindComposition(
        &self,
        ec: u32,
        range: Option<&ITfRange>,
    ) -> Result<IEnumITfCompositionView> {
        check(&self.lock, ec, false)?;
        // A null range means search the entire context, not an empty range.
        let Some(range) = range else {
            return self.EnumCompositions();
        };
        let (start, end) = extent(Some(range))?;
        let active = self.active.upgrade().ok_or(TF_E_DISCONNECTED)?;
        let item = active.borrow().clone();
        if let Some(view) = item.as_ref() {
            let (a, b) = extent(Some(&unsafe { view.GetRange()? }))?;
            if a > end || b < start {
                return Ok(CompositionEnum::snapshot(None));
            }
        }
        Ok(CompositionEnum::snapshot(item))
    }
    fn TakeOwnership(
        &self,
        _: u32,
        _: Option<&ITfCompositionView>,
        _: Option<&ITfCompositionSink>,
    ) -> Result<ITfComposition> {
        Err(E_NOTIMPL.into())
    }
}

type ActiveComposition = std::rc::Weak<RefCell<Option<ITfCompositionView>>>;

#[implement(ITfComposition, ITfCompositionView)]
struct Composition {
    active: ActiveComposition,
    range: ITfRange,
    owner: GUID,
    owner_sink: ITfContextOwnerCompositionSink,
    sink: Option<ITfCompositionSink>,
    lock: Lock,
    ended: Cell<bool>,
}
impl ITfCompositionView_Impl for Composition_Impl {
    fn GetOwnerClsid(&self) -> Result<GUID> {
        Ok(self.owner)
    }
    fn GetRange(&self) -> Result<ITfRange> {
        unsafe { self.range.Clone() }
    }
}
impl ITfComposition_Impl for Composition_Impl {
    fn GetRange(&self) -> Result<ITfRange> {
        unsafe { self.range.Clone() }
    }
    fn ShiftStart(&self, ec: u32, new: Option<&ITfRange>) -> Result<()> {
        unsafe { self.range.ShiftStartToRange(ec, new, TF_ANCHOR_START) }
    }
    fn ShiftEnd(&self, ec: u32, new: Option<&ITfRange>) -> Result<()> {
        unsafe { self.range.ShiftEndToRange(ec, new, TF_ANCHOR_END) }
    }
    fn EndComposition(&self, ec: u32) -> Result<()> {
        check(&self.lock, ec, true)?;
        if self.ended.replace(true) {
            return Err(TF_E_DISCONNECTED.into());
        }
        let view = self.to_interface::<ITfCompositionView>();
        if let Some(active) = self.active.upgrade() {
            active.take();
        }
        unsafe { self.owner_sink.OnEndComposition(&view) }
    }
}

// Only our adapter owns this composition. Notify the TIP under a real write
// grant before detaching the document. The sink may reenter EndComposition.
#[implement(ITfEditSession)]
struct TerminateEdit(ITfCompositionView);

impl ITfEditSession_Impl for TerminateEdit_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let composition = self.0.cast_object_ref::<Composition>()?;
        let active = self.0.cast::<ITfComposition>()?;
        let notified = match &composition.sink {
            Some(sink) => unsafe { sink.OnCompositionTerminated(ec, &active) },
            None => Err(TF_E_DISCONNECTED.into()),
        };
        if !composition.ended.get() {
            unsafe { active.EndComposition(ec)? };
        }
        notified
    }
}

// No RefCell borrow across a callback. A native context owns its own teardown
// and is not eligible for reuse, even if it happens to look empty.
pub(super) fn terminate(context: &ITfContext, client: u32) -> Result<bool> {
    let Ok(host) = context.cast_object_ref::<HostContext>() else {
        return Ok(false);
    };
    let active = host.active.upgrade().ok_or(TF_E_DISCONNECTED)?;
    let current = active.borrow().clone();
    if let Some(view) = current {
        let edit: ITfEditSession = TerminateEdit(view).into();
        let status =
            unsafe { context.RequestEditSession(client, &edit, TF_ES_READWRITE | TF_ES_SYNC) }?;
        status.ok()?;
        if status != S_OK {
            return Ok(false);
        }
    }
    let empty = active.borrow().is_none();
    Ok(empty)
}

// One scratch document has at most one active composition. The enumerator
// is a snapshot: a client may hold it beyond the end of the edit session.
#[implement(IEnumITfCompositionView)]
struct CompositionEnum {
    item: Option<ITfCompositionView>,
    read: Cell<bool>,
}
impl CompositionEnum {
    fn snapshot(item: Option<ITfCompositionView>) -> IEnumITfCompositionView {
        Self {
            item,
            read: Cell::new(false),
        }
        .into()
    }
}
impl IEnumITfCompositionView_Impl for CompositionEnum_Impl {
    fn Clone(&self) -> Result<IEnumITfCompositionView> {
        Ok(CompositionEnum {
            item: self.item.clone(),
            read: self.read.clone(),
        }
        .into())
    }
    fn Next(&self, count: u32, dest: *mut Option<ITfCompositionView>, got: *mut u32) -> Result<()> {
        if (count != 0 && dest.is_null()) || (got.is_null() && count != 1) {
            return Err(E_POINTER.into());
        }
        let available = count != 0 && !self.read.replace(true) && self.item.is_some();
        unsafe {
            if available {
                dest.write(self.item.clone());
            }
            if let Some(got) = got.as_mut() {
                *got = u32::from(available);
            }
        }
        if u32::from(available) < count {
            return Err(windows::Win32::Foundation::S_FALSE.into());
        }
        Ok(())
    }
    fn Reset(&self) -> Result<()> {
        self.read.set(false);
        Ok(())
    }
    fn Skip(&self, n: u32) -> Result<()> {
        if n != 0 && (self.read.replace(true) || self.item.is_none() || n > 1) {
            return Err(windows::Win32::Foundation::S_FALSE.into());
        }
        Ok(())
    }
}

fn extent(range: Option<&ITfRange>) -> Result<(i32, i32)> {
    let range = range.ok_or(E_INVALIDARG)?.cast::<ITfRangeACP>()?;
    let (mut start, mut len) = (0, 0);
    unsafe {
        range.GetExtent(&mut start, &mut len)?;
    }
    if start < 0 || len < 0 {
        return Err(TF_E_INVALIDPOS.into());
    }
    Ok((start, start.checked_add(len).ok_or(TF_E_INVALIDPOS)?))
}

fn anchor((start, end): (i32, i32), which: TfAnchor) -> Result<i32> {
    match which {
        TF_ANCHOR_START => Ok(start),
        TF_ANCHOR_END => Ok(end),
        _ => Err(E_INVALIDARG.into()),
    }
}

// Ranges returned by GetRange/Clone have independent selection endpoints,
// but all must follow edits to the same underlying UTF-16 document.
type Span = Cell<(i32, i32)>;
#[derive(Default)]
struct Anchors {
    ranges: RefCell<Vec<std::rc::Weak<Span>>>,
    layout_changed: Cell<bool>,
}
impl Anchors {
    fn create(&self, span: (i32, i32)) -> Rc<Span> {
        let span = Rc::new(Cell::new(span));
        let mut ranges = self.ranges.borrow_mut();
        ranges.retain(|r| r.strong_count() != 0);
        ranges.push(Rc::downgrade(&span));
        span
    }
    fn change(&self, change: &TS_TEXTCHANGE) {
        self.layout_changed.set(true);
        let (start, old, new) = (change.acpStart, change.acpOldEnd, change.acpNewEnd);
        for range in self
            .ranges
            .borrow()
            .iter()
            .filter_map(std::rc::Weak::upgrade)
        {
            let (a, b) = range.get();
            let a = if a <= start {
                a
            } else if a < old {
                start
            } else {
                new + (a - old)
            };
            let b = if b < start {
                b
            } else if b <= old {
                new
            } else {
                new + (b - old)
            };
            range.set((a, b));
        }
    }
}

#[implement(ITfRangeACP)]
struct TextRange {
    context: ITfContext,
    store: ITextStoreACP,
    lock: Lock,
    span: Rc<Cell<(i32, i32)>>,
    anchors: Rc<Anchors>,
}
impl ITfRangeACP_Impl for TextRange_Impl {
    fn GetExtent(&self, start: *mut i32, len: *mut i32) -> Result<()> {
        let (a, b) = self.span.get();
        unsafe {
            *start.as_mut().ok_or(E_POINTER)? = a;
            *len.as_mut().ok_or(E_POINTER)? = b - a;
        }
        Ok(())
    }
    fn SetExtent(&self, start: i32, len: i32) -> Result<()> {
        let end = start.checked_add(len).ok_or(TF_E_INVALIDPOS)?;
        if start < 0 || len < 0 || end > unsafe { self.store.GetEndACP()? } {
            return Err(TF_E_INVALIDPOS.into());
        }
        self.span.set((start, end));
        Ok(())
    }
}
impl ITfRange_Impl for TextRange_Impl {
    fn GetText(&self, ec: u32, flags: u32, dest: PWSTR, max: u32, copied: *mut u32) -> Result<()> {
        check(&self.lock, ec, false)?;
        let (start, end) = self.span.get();
        let mut next = start;
        if copied.is_null() || dest.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            let out = std::slice::from_raw_parts_mut(dest.0, max as usize);
            let limit = if flags & TF_TF_IGNOREEND != 0 {
                -1
            } else {
                end
            };
            self.store.GetText(
                start,
                limit,
                out,
                copied,
                &mut [],
                std::ptr::null_mut(),
                &mut next,
            )?;
        }
        if flags & TF_TF_MOVESTART != 0 {
            self.span.set((next, end.max(next)));
        }
        Ok(())
    }
    fn SetText(&self, ec: u32, flags: u32, text: &PCWSTR, len: i32) -> Result<()> {
        check(&self.lock, ec, true)?;
        let (a, b) = self.span.get();
        let change = unsafe { self.store.SetText(flags, a, b, utf16(text, len)?)? };
        self.anchors.change(&change);
        self.span.set((change.acpStart, change.acpNewEnd));
        Ok(())
    }
    fn GetFormattedText(&self, _: u32) -> Result<IDataObject> {
        Err(E_NOTIMPL.into())
    }
    fn GetEmbedded(&self, _: u32, _: *const GUID, _: *const GUID) -> Result<IUnknown> {
        Err(E_NOTIMPL.into())
    }
    fn InsertEmbedded(&self, _: u32, _: u32, _: Option<&IDataObject>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ShiftStart(
        &self,
        ec: u32,
        by: i32,
        moved: *mut i32,
        halt: *const TF_HALTCOND,
    ) -> Result<()> {
        check(&self.lock, ec, false)?;
        if !halt.is_null() {
            return Err(E_NOTIMPL.into());
        }
        let (a, b) = self.span.get();
        let new = a.saturating_add(by).clamp(0, b);
        *unsafe { moved.as_mut() }.ok_or(E_POINTER)? = new - a;
        self.span.set((new, b));
        Ok(())
    }
    fn ShiftEnd(&self, ec: u32, by: i32, moved: *mut i32, halt: *const TF_HALTCOND) -> Result<()> {
        check(&self.lock, ec, false)?;
        if !halt.is_null() {
            return Err(E_NOTIMPL.into());
        }
        let (a, b) = self.span.get();
        let new = b
            .saturating_add(by)
            .min(unsafe { self.store.GetEndACP()? })
            .max(a);
        *unsafe { moved.as_mut() }.ok_or(E_POINTER)? = new - b;
        self.span.set((a, new));
        Ok(())
    }
    fn ShiftStartToRange(&self, ec: u32, range: Option<&ITfRange>, which: TfAnchor) -> Result<()> {
        check(&self.lock, ec, false)?;
        let new = anchor(extent(range)?, which)?;
        self.span.set((new, new.max(self.span.get().1)));
        Ok(())
    }
    fn ShiftEndToRange(&self, ec: u32, range: Option<&ITfRange>, which: TfAnchor) -> Result<()> {
        check(&self.lock, ec, false)?;
        let new = anchor(extent(range)?, which)?;
        self.span.set((new.min(self.span.get().0), new));
        Ok(())
    }
    fn ShiftStartRegion(&self, _: u32, _: TfShiftDir) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn ShiftEndRegion(&self, _: u32, _: TfShiftDir) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn IsEmpty(&self, ec: u32) -> Result<BOOL> {
        check(&self.lock, ec, false)?;
        let (a, b) = self.span.get();
        Ok((a == b).into())
    }
    fn Collapse(&self, ec: u32, which: TfAnchor) -> Result<()> {
        check(&self.lock, ec, false)?;
        let pos = anchor(self.span.get(), which)?;
        self.span.set((pos, pos));
        Ok(())
    }
    fn IsEqualStart(&self, ec: u32, range: Option<&ITfRange>, which: TfAnchor) -> Result<BOOL> {
        Ok((self.CompareStart(ec, range, which)? == 0).into())
    }
    fn IsEqualEnd(&self, ec: u32, range: Option<&ITfRange>, which: TfAnchor) -> Result<BOOL> {
        Ok((self.CompareEnd(ec, range, which)? == 0).into())
    }
    fn CompareStart(&self, ec: u32, range: Option<&ITfRange>, which: TfAnchor) -> Result<i32> {
        check(&self.lock, ec, false)?;
        Ok(self.span.get().0.cmp(&anchor(extent(range)?, which)?) as i32)
    }
    fn CompareEnd(&self, ec: u32, range: Option<&ITfRange>, which: TfAnchor) -> Result<i32> {
        check(&self.lock, ec, false)?;
        Ok(self.span.get().1.cmp(&anchor(extent(range)?, which)?) as i32)
    }
    fn AdjustForInsert(&self, _: u32, _: u32) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn GetGravity(&self, _: *mut TfGravity, _: *mut TfGravity) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetGravity(&self, _: u32, _: TfGravity, _: TfGravity) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Clone(&self) -> Result<ITfRange> {
        let copy: ITfRangeACP = TextRange {
            context: self.context.clone(),
            store: self.store.clone(),
            lock: self.lock.clone(),
            anchors: self.anchors.clone(),
            span: self.anchors.create(self.span.get()),
        }
        .into();
        copy.cast()
    }
    fn GetContext(&self) -> Result<ITfContext> {
        Ok(self.context.clone())
    }
}

// One active composition per scratch document. Keep property data rather than
// returning a successful no-op, and never call into a TIP with the map borrowed.
#[derive(Clone)]
enum Value {
    Direct(VARIANT),
    Stored(ITfPropertyStore),
}
type Values = Rc<RefCell<HashMap<(GUID, i32, i32), Value>>>;
#[implement(ITfProperty)]
struct Property {
    context: ITfContext,
    key: GUID,
    values: Values,
    lock: Lock,
}
impl Property_Impl {
    fn key_for(&self, ec: u32, range: Option<&ITfRange>, write: bool) -> Result<(GUID, i32, i32)> {
        check(&self.lock, ec, write)?;
        let (a, b) = extent(range)?;
        Ok((self.key, a, b))
    }
}
impl ITfReadOnlyProperty_Impl for Property_Impl {
    fn GetType(&self) -> Result<GUID> {
        Ok(self.key)
    }
    fn EnumRanges(
        &self,
        _: u32,
        _: *mut Option<IEnumTfRanges>,
        _: Option<&ITfRange>,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetValue(&self, ec: u32, r: Option<&ITfRange>) -> Result<VARIANT> {
        let key = self.key_for(ec, r, false)?;
        let v = self.values.borrow().get(&key).cloned();
        match v {
            Some(Value::Direct(v)) => Ok(v),
            Some(Value::Stored(s)) => unsafe { s.GetData() },
            None => Ok(VARIANT::default()),
        }
    }
    fn GetContext(&self) -> Result<ITfContext> {
        Ok(self.context.clone())
    }
}
impl ITfProperty_Impl for Property_Impl {
    fn FindRange(
        &self,
        _: u32,
        _: Option<&ITfRange>,
        _: *mut Option<ITfRange>,
        _: TfAnchor,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetValueStore(
        &self,
        ec: u32,
        r: Option<&ITfRange>,
        v: Option<&ITfPropertyStore>,
    ) -> Result<()> {
        let key = self.key_for(ec, r, true)?;
        let value = Value::Stored(v.ok_or(E_INVALIDARG)?.clone());
        let old = self.values.borrow_mut().insert(key, value);
        drop(old); // Release COM values outside the RefCell borrow.
        Ok(())
    }
    fn SetValue(&self, ec: u32, r: Option<&ITfRange>, v: *const VARIANT) -> Result<()> {
        let key = self.key_for(ec, r, true)?;
        let value = Value::Direct(unsafe { v.as_ref() }.ok_or(E_POINTER)?.clone());
        let old = self.values.borrow_mut().insert(key, value);
        drop(old); // Release COM values outside the RefCell borrow.
        Ok(())
    }
    fn Clear(&self, ec: u32, r: Option<&ITfRange>) -> Result<()> {
        let key = self.key_for(ec, r, true)?;
        let old = self.values.borrow_mut().remove(&key);
        drop(old);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composition_tracks_replacement_when_its_clone_collapses() {
        let anchors = Anchors::default();
        let composition = anchors.create((0, 0));
        let caret = anchors.create(composition.get());
        for (old, new) in [(0, 1), (1, 2), (2, 1), (1, 0)] {
            anchors.change(&TS_TEXTCHANGE {
                acpStart: 0,
                acpOldEnd: old,
                acpNewEnd: new,
            });
            caret.set((new, new));
            assert_eq!(composition.get(), (0, new));
            assert!(anchors.layout_changed.replace(false));
        }
    }

    #[test]
    fn edits_require_a_current_write_grant() {
        let lock: Lock = Rc::default();
        assert_eq!(check(&lock, 12, true).unwrap_err().code(), TF_E_NOLOCK);
        lock.set(Some(Grant {
            client: 1,
            cookie: 12,
            write: false,
        }));
        assert!(check(&lock, 12, false).is_ok());
        assert_eq!(check(&lock, 12, true).unwrap_err().code(), TF_E_READONLY);
        assert_eq!(check(&lock, 13, false).unwrap_err().code(), TF_E_NOLOCK);
    }
}
