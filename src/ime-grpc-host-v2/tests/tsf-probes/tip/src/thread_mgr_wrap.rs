//! STA port of the host's thread_mgr_wrap.rs (709ed4a, see LICENSE-host).
//! Only the active-document, keystroke and UI-less paths are installed here.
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
    active_context: RefCell<Option<Rc<ITfContext>>>,
    pub ui: ui::Ui,
    pub routed: Cell<u32>,
    pub fallback: Cell<u32>,
}
impl TsfHostState {
    pub fn new(inner_tm: ITfThreadMgrEx) -> com::Result<Self> {
        Ok(Self {
            inner_ks: inner_tm.cast()?,
            inner_tm,
            activations: RefCell::default(),
            client_id: Cell::default(),
            sink: RefCell::default(),
            foreground_tip: Cell::default(),
            proxy_key_sink_only: Cell::default(),
            active_context: RefCell::default(),
            ui: ui::Ui::default(),
            routed: Cell::default(),
            fallback: Cell::default(),
        })
    }
    pub fn set_active_context(&self, ctx: Option<ITfContext>) {
        self.active_context.replace(ctx.map(Rc::new));
    }
    fn notify_key_sink_focus_local(&self, focused: bool) {
        let sink = self.sink.borrow().clone();
        if let Some((tid, sink)) = sink {
            let result = unsafe { sink.OnSetFocus(focused) };
            eprintln!("PORT focus tid={tid} focused={focused} result={result:x?}");
            assert_eq!(result, Ok(()));
        }
    }
    pub fn check(&self) {
        assert!(self.sink.borrow().is_none() && self.foreground_tip.get().is_none());
        assert!(!self.proxy_key_sink_only.get() && self.active_context.borrow().is_none());
        assert!(self.activations.borrow().is_empty() && self.client_id.get().is_none());
        assert!(self.ui.sink.borrow().is_none());
    }
}

#[winelib::implement(
    com::ITfThreadMgrEx,
    com::ITfKeystrokeMgr,
    com::ITfSourceSingle,
    com::ITfSource,
    com::ITfCompartmentMgr
)]
pub(super) struct ComThreadMgr {
    pub state: TsfHostState,
    pub subscriptions: delegate::Subscriptions,
    pub provider: Cell<Obj>,
    pub destroyed: Rc<Cell<bool>>,
}
impl Drop for ComThreadMgr {
    fn drop(&mut self) {
        assert!(!self.destroyed.replace(true));
    }
}
impl com::ITfThreadMgrEx_Impl for ComThreadMgr {
    unused! {
        Activate(*mut u32); EnumDocumentMgrs(Out);
        AssociateFocus(Window, Obj, Out); GetFunctionProvider(*const GUID, Out);
        EnumFunctionProviders(Out);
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
        unsafe { self.state.inner_tm.SetFocus(pdimfocus)? };
        let focused = pdimfocus.is_some();
        self.state.notify_key_sink_focus_local(focused);
        self.state
            .foreground_tip
            .set(pdimfocus.map(|_| guid(CLSID_SERVICE)));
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
                self.state.routed.set(self.state.routed.get() + 1);
                return unsafe { sink.$event(Some(&ctx), wparam, lparam) };
            }
            self.state.fallback.set(self.state.fallback.get() + 1);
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
                self.state.foreground_tip.set(Some(guid(CLSID_SERVICE)));
            }
            eprintln!(
                "TIP key registration client={tid} foreground={}",
                i32::from(foreground)
            );
            let inner_result = unsafe {
                self.state
                    .inner_ks
                    .AdviseKeyEventSink(tid, Some(sink), foreground)
            };
            self.state.proxy_key_sink_only.set(inner_result.is_err());
            eprintln!(
                "PORT advise inner={inner_result:x?} local_only={}",
                inner_result.is_err()
            );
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
            eprintln!("TIP key unregistered");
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
    unused! {
        GetPreservedKey(Obj,*const Preserved,*mut GUID); IsPreservedKey(*const GUID,*const Preserved,*mut i32);
        PreserveKey(u32,*const GUID,*const Preserved,*const u16,u32); UnpreserveKey(*const GUID,*const Preserved);
        SetPreservedKeyDescription(*const GUID,*const u16,u32); GetPreservedKeyDescription(*const GUID,Out);
        SimulatePreservedKey(Obj,*const GUID,*mut i32);
    }
}
