//! Register a UI suppression sink for the entire TIP lifetime.
use super::*;
use com::{ITfSource, ITfThreadMgrEx, ITfUIElementSink, Implement};
use thread_mgr_wrap::UI_ONLY;
pub(super) const UI_COOKIE: u32 = 0x534f_4751;

#[winelib::implement(com::ITfUIElementSink)]
struct UiSink;
impl com::ITfUIElementSink_Impl for UiSink {
    unsafe fn BeginUIElement(&self, _: u32, show: *mut i32) -> i32 {
        let Some(show) = show.as_mut() else {
            return 0x80004003u32 as i32;
        };
        *show = 0;
        0
    }
    fn UpdateUIElement(&self, _: u32) -> com::Result<()> {
        Ok(())
    }
    fn EndUIElement(&self, _: u32) -> com::Result<()> {
        Ok(())
    }
}

pub(super) struct Activation {
    pub manager: ITfThreadMgrEx,
    pub client: u32,
    registration: Option<(ITfSource, u32)>,
}
impl Activation {
    pub unsafe fn start(manager: ITfThreadMgrEx, ui_less: bool) -> com::Result<Self> {
        let mut client = mem::new(0u32).map_err(|_| OOM)?;
        let flags = if ui_less { UI_ONLY } else { 0 };
        ok(w::ITfThreadMgrEx_ActivateEx(
            manager.as_raw(),
            &mut *client,
            flags,
        ))?;
        let mut activation = Self {
            manager,
            client: *client,
            registration: None,
        };
        if ui_less {
            if activation.manager.GetActiveFlags()? & UI_ONLY == 0 {
                return Err(NOT_IMPL);
            }
            let source = activation.manager.cast::<ITfSource>()?;
            let sink = UiSink.into_com()?;
            let iid = mem::new(ITfUIElementSink::IID).map_err(|_| OOM)?;
            let mut cookie = mem::new(0u32).map_err(|_| OOM)?;
            ok(w::ITfSource_AdviseSink(
                source.as_raw(),
                &*iid,
                sink.as_raw(),
                &mut *cookie,
            ))?;
            activation.registration = Some((source, *cookie));
        }
        Ok(activation)
    }
}
impl Drop for Activation {
    fn drop(&mut self) {
        unsafe {
            if let Some((source, cookie)) = self.registration.take() {
                w::ITfSource_UnadviseSink(source.as_raw(), cookie);
            }
            let _ = self.manager.Deactivate();
        }
    }
}
