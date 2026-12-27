//! Keep the application sink installed for the full lifetime of the active TIP.
use windows::core::{implement, Interface, Result};
use windows::Win32::Foundation::{BOOL, E_POINTER};
use windows::Win32::UI::TextServices::{
    ITfSource, ITfThreadMgr, ITfThreadMgrEx, ITfUIElementSink, ITfUIElementSink_Impl,
    TF_TMAE_UIELEMENTENABLEDONLY, TF_TMF_UIELEMENTENABLEDONLY,
};

use super::diag::tsf_step;

#[implement(ITfUIElementSink)]
struct UiSink;

impl ITfUIElementSink_Impl for UiSink_Impl {
    fn BeginUIElement(&self, id: u32, show: *mut BOOL) -> Result<()> {
        let show = unsafe { show.as_mut() }.ok_or(E_POINTER)?;
        *show = false.into();
        tsf_step(format!("[tsf-ui] BeginUIElement id={id} show=false"));
        Ok(())
    }

    fn UpdateUIElement(&self, id: u32) -> Result<()> {
        tsf_step(format!("[tsf-ui] UpdateUIElement id={id}"));
        Ok(())
    }

    fn EndUIElement(&self, id: u32) -> Result<()> {
        tsf_step(format!("[tsf-ui] EndUIElement id={id}"));
        Ok(())
    }
}

pub(super) struct Activation {
    manager: ITfThreadMgr,
    registration: Option<(ITfSource, u32)>,
}

impl Activation {
    pub(super) unsafe fn start(
        manager: &ITfThreadMgr,
        ui_less: bool,
    ) -> std::result::Result<(Self, u32), String> {
        let mut client_id = 0;
        if ui_less {
            let ex: ITfThreadMgrEx = manager.cast().map_err(|e| format!("ITfThreadMgrEx: {e}"))?;
            ex.ActivateEx(&mut client_id, TF_TMAE_UIELEMENTENABLEDONLY)
                .map_err(|e| format!("ITfThreadMgrEx::ActivateEx: {e}"))?;
        } else {
            client_id = manager
                .Activate()
                .map_err(|e| format!("ITfThreadMgr::Activate: {e}"))?;
        }
        let mut activation = Self {
            manager: manager.clone(),
            registration: None,
        };
        if ui_less {
            let flags = manager
                .cast::<ITfThreadMgrEx>()
                .and_then(|ex| ex.GetActiveFlags())
                .map_err(|e| format!("GetActiveFlags: {e}"))?;
            tsf_step(format!("[tsf-ui] GetActiveFlags={flags:#x}"));
            if flags & TF_TMF_UIELEMENTENABLEDONLY == 0 {
                return Err("Thread manager did not retain UI-less activation flags".into());
            }
            let source: ITfSource = manager.cast().map_err(|e| format!("ITfSource: {e}"))?;
            let sink: ITfUIElementSink = UiSink.into();
            let cookie = source
                .AdviseSink(&ITfUIElementSink::IID, &sink)
                .map_err(|e| format!("AdviseSink(ITfUIElementSink): {e}"))?;
            activation.registration = Some((source, cookie));
        }
        Ok((activation, client_id))
    }
}

impl Drop for Activation {
    fn drop(&mut self) {
        unsafe {
            if let Some((source, cookie)) = self.registration.take() {
                let _ = source.UnadviseSink(cookie);
            }
            let _ = self.manager.Deactivate();
        }
    }
}
