//! STA-local TSF manager. Keep short borrows across reentrant COM callbacks.
use super::*;
use com::{ITfContext, ITfDocumentMgr, ITfKeyEventSink, ITfKeystrokeMgr, ITfThreadMgrEx};

pub(super) const UI_ONLY: u32 = 4;
const ACTIVATED: u32 = 0x80000000;

pub(super) struct TsfHostState {
    pub inner_tm: ITfThreadMgrEx,
    inner_ks: ITfKeystrokeMgr,
    activations: RefCell<Vec<u32>>,
    pub client_id: Cell<Option<u32>>,
    sink: RefCell<Option<(u32, Rc<ITfKeyEventSink>)>>,
    foreground_tip: Cell<Option<GUID>>,
    proxy_key_sink_only: Cell<bool>,
    pub recycled: Cell<bool>,
    active_context: RefCell<Option<Rc<ITfContext>>>,
    pub ui: ui::Ui,
    pub tip: u128,
    pub observers: events::Observers,
    pub langbar: langbar::LangBar,
}
impl TsfHostState {
    pub fn new(inner_tm: ITfThreadMgrEx, tip: u128) -> com::Result<Self> {
        Ok(Self {
            inner_ks: inner_tm.cast()?,
            inner_tm,
            activations: RefCell::default(),
            client_id: Cell::default(),
            sink: RefCell::default(),
            foreground_tip: Cell::default(),
            proxy_key_sink_only: Cell::default(),
            recycled: Cell::default(),
            active_context: RefCell::default(),
            ui: ui::Ui::default(),
            tip,
            observers: Default::default(),
            langbar: Default::default(),
        })
    }
    pub fn set_active_context(&self, ctx: Option<ITfContext>) {
        self.active_context.replace(ctx.map(Rc::new));
    }
    fn notify_key_sink_focus_local(&self, focused: bool) {
        let sink = self.sink.borrow().clone();
        if let Some((_, sink)) = sink {
            let _ = unsafe { sink.OnSetFocus(focused) };
        }
    }
    pub fn has_sink(&self) -> bool {
        self.sink.borrow().is_some()
    }
    pub fn disconnect(&self) {
        self.set_active_context(None);
        self.sink.take();
        self.ui.clear();
        self.observers.clear();
        self.langbar.clear();
    }
}

#[winelib::implement(
    com::ITfThreadMgrEx,
    com::ITfKeystrokeMgr,
    com::ITfSourceSingle,
    com::ITfSource,
    com::ITfCompartmentMgr,
    com::ITfClientId,
    com::ITfLangBarItemMgr,
    com::ITfMessagePump
)]
pub(super) struct ComThreadMgr {
    pub state: TsfHostState,
    pub subscriptions: delegate::Subscriptions,
    pub singles: events::Singles,
}
impl com::ITfThreadMgrEx_Impl for ComThreadMgr {
    unsafe fn Activate(&self, client: *mut u32) -> i32 {
        self.ActivateEx(client, 0)
    }
    unsafe fn AssociateFocus(&self, hwnd: Window, doc: Obj, prev: Out) -> i32 {
        w::ITfThreadMgrEx_AssociateFocus(self.state.inner_tm.as_raw(), hwnd, doc, prev)
    }
    unsafe fn EnumDocumentMgrs(&self, out: Out) -> i32 {
        w::ITfThreadMgrEx_EnumDocumentMgrs(self.state.inner_tm.as_raw(), out)
    }
    unsafe fn GetFunctionProvider(&self, id: *const GUID, out: Out) -> i32 {
        self.singles.provider(id, out).unwrap_or_else(|| {
            w::ITfThreadMgrEx_GetFunctionProvider(self.state.inner_tm.as_raw(), id, out)
        })
    }
    unsafe fn EnumFunctionProviders(&self, out: Out) -> i32 {
        w::ITfThreadMgrEx_EnumFunctionProviders(self.state.inner_tm.as_raw(), out)
    }
    unsafe fn ActivateEx(&self, ptid: *mut u32, dwflags: u32) -> i32 {
        let hr = w::ITfThreadMgrEx_ActivateEx(self.state.inner_tm.as_raw(), ptid, dwflags);
        if hr == 0 {
            self.state.activations.borrow_mut().push(dwflags);
            if !ptid.is_null() {
                self.state.client_id.set(Some(*ptid));
            }
        }
        hr
    }
    fn Deactivate(&self) -> com::Result<()> {
        self.state.notify_key_sink_focus_local(false);
        self.state.foreground_tip.set(None);
        unsafe { self.state.inner_tm.Deactivate()? };
        let mut activations = self.state.activations.borrow_mut();
        activations.pop();
        if activations.is_empty() {
            self.state.client_id.set(None);
        }
        Ok(())
    }
    fn CreateDocumentMgr(&self) -> com::Result<ITfDocumentMgr> {
        unsafe { self.state.inner_tm.CreateDocumentMgr() }
    }
    fn GetFocus(&self) -> com::Result<ITfDocumentMgr> {
        unsafe { self.state.inner_tm.GetFocus() }
    }
    fn SetFocus(&self, pdimfocus: Option<&ITfDocumentMgr>) -> com::Result<()> {
        let previous = self.GetFocus().ok();
        unsafe {
            self.state.inner_tm.SetFocus(pdimfocus)?;
            self.state.observers.focus(
                pdimfocus.map_or(ptr::null_mut(), Interface::as_raw),
                previous.as_ref().map_or(ptr::null_mut(), Interface::as_raw),
                self.state.recycled.get(),
            );
        }
        let focused = pdimfocus.is_some();
        self.state.notify_key_sink_focus_local(focused);
        self.state
            .foreground_tip
            .set(pdimfocus.map(|_| guid(self.state.tip)));
        Ok(())
    }
    unsafe fn GetGlobalCompartment(&self, p: Out) -> i32 {
        w::ITfThreadMgrEx_GetGlobalCompartment(self.state.inner_tm.as_raw(), p)
    }
    unsafe fn IsThreadFocus(&self, p: *mut i32) -> i32 {
        w::ITfThreadMgrEx_IsThreadFocus(self.state.inner_tm.as_raw(), p)
    }
    fn GetActiveFlags(&self) -> com::Result<u32> {
        match unsafe { self.state.inner_tm.GetActiveFlags() } {
            Err(NOT_IMPL) => Ok(self
                .state
                .activations
                .borrow()
                .first()
                .map_or(0, |flags| ACTIVATED | (flags & UI_ONLY))),
            other => other,
        }
    }
}

// Same four manager routes as the Windows host. Clone only local Rc handles
// under the borrow; a nested callback may unadvise or clear the context.
macro_rules! route {
    ($method:ident, $event:ident) => {
        fn $method(&self, wparam: usize, lparam: isize) -> com::Result<i32> {
            let ctx = self.state.active_context.borrow().clone();
            let sink = self.state.sink.borrow().clone();
            if let (Some(ctx), Some((_tid, sink))) = (ctx, sink) {
                return unsafe { sink.$event(Some(&ctx), wparam, lparam) };
            }
            unsafe { self.state.inner_ks.$method(wparam, lparam) }
        }
    };
}
impl com::ITfKeystrokeMgr_Impl for ComThreadMgr {
    fn AdviseKeyEventSink(
        &self,
        tid: u32,
        psink: Option<&ITfKeyEventSink>,
        foreground: bool,
    ) -> com::Result<()> {
        if let Some(sink) = psink {
            self.state.sink.replace(Some((tid, Rc::new(sink.clone()))));
            if foreground {
                self.state.foreground_tip.set(Some(guid(self.state.tip)));
            }
            let inner_result = unsafe {
                self.state
                    .inner_ks
                    .AdviseKeyEventSink(tid, Some(sink), foreground)
            };
            self.state.proxy_key_sink_only.set(inner_result.is_err());
            if foreground && unsafe { self.state.inner_tm.GetFocus().is_ok() } {
                self.state.notify_key_sink_focus_local(true);
            }
        }
        Ok(())
    }
    fn UnadviseKeyEventSink(&self, tid: u32) -> com::Result<()> {
        let matches = self
            .state
            .sink
            .borrow()
            .as_ref()
            .is_some_and(|(id, _)| *id == tid);
        if matches {
            let (_, existing) = self.state.sink.take().unwrap();
            self.state.foreground_tip.set(None);
            if self.state.proxy_key_sink_only.replace(false) {
                unsafe {
                    let _ = existing.OnSetFocus(false);
                }
            }
        }
        let _ = unsafe { self.state.inner_ks.UnadviseKeyEventSink(tid) };
        Ok(())
    }
    unsafe fn GetForeground(&self, p: *mut GUID) -> i32 {
        if p.is_null() {
            return 0x80004003u32 as i32;
        }
        if let Some(clsid) = self.state.foreground_tip.get() {
            *p = clsid;
            return 0;
        }
        w::ITfKeystrokeMgr_GetForeground(self.state.inner_ks.as_raw(), p)
    }
    route!(TestKeyDown, OnTestKeyDown);
    route!(TestKeyUp, OnTestKeyUp);
    route!(KeyDown, OnKeyDown);
    route!(KeyUp, OnKeyUp);
    // The Japanese TIP withdraws its key sink if registration fails. Let
    // the real STA manager own and validate the preserved keys.
    unsafe fn PreserveKey(
        &self,
        tid: u32,
        id: *const GUID,
        key: *const Preserved,
        description: *const u16,
        len: u32,
    ) -> i32 {
        w::ITfKeystrokeMgr_PreserveKey(self.state.inner_ks.as_raw(), tid, id, key, description, len)
    }
    unsafe fn UnpreserveKey(&self, id: *const GUID, key: *const Preserved) -> i32 {
        w::ITfKeystrokeMgr_UnpreserveKey(self.state.inner_ks.as_raw(), id, key)
    }
    unused! {
        GetPreservedKey(Obj,*const Preserved,*mut GUID); IsPreservedKey(*const GUID,*const Preserved,*mut i32);
        SetPreservedKeyDescription(*const GUID,*const u16,u32); GetPreservedKeyDescription(*const GUID,Out);
        SimulatePreservedKey(Obj,*const GUID,*mut i32);
    }
}
