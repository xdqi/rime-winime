//! Per-worker COM apartment, thread manager and TIP activation.

use super::diag::tsf_step;
use super::profile::{fill_tip_profile_from_input_profiles, sync_input_processor_profile};
use super::readiness::{Activity, FULL_WAIT};
use super::registry::{guid_to_registry_string, TipInfo};
use super::thread_mgr_wrap::{acquire_lang_bar_item_mgr, ThreadMgrProxy, TsfHostState};
use super::{system_menu, tip_loader, ui_less};
use std::sync::Arc;
use windows::core::Interface;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::TextServices::{CLSID_TF_ThreadMgr, ITfKeystrokeMgr, ITfThreadMgr};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
};

struct CoInitGuard;

impl Drop for CoInitGuard {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

// Keep the COM guard last: every interface on this STA must drop before it.
pub(super) struct Apartment {
    pub(super) state: Arc<TsfHostState>,
    pub(super) thread_mgr: ITfThreadMgr,
    pub(super) client_id: u32,
    pub(super) ui_less: bool,
    pub(super) capped: std::cell::Cell<bool>,
    loaded_tip: tip_loader::LoadedTip,
    _activation: ui_less::Activation,
    _com: CoInitGuard,
}

const MESSAGE_LIMIT: usize = 256;

fn drain_messages(activity: &Activity) -> usize {
    let mut msg = MSG::default();
    for count in 0..MESSAGE_LIMIT {
        unsafe {
            if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                return count;
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
    // A queued edit may still follow the last message. Invalidate both the
    // current short wait and the next key's history, even without a callback.
    activity.changed();
    MESSAGE_LIMIT
}

impl Apartment {
    pub(super) fn pump_thread_messages(&self, reason: &str) {
        let total = drain_messages(&self.state.activity);
        if total == MESSAGE_LIMIT {
            self.capped.set(true);
            tsf_step(format!(
                "[tsf] pump_thread_messages reason={reason} hit cap={total}"
            ));
        }
        if reason != "idle" {
            tsf_step(format!(
                "[tsf] pump_thread_messages reason={reason} processed={total}"
            ));
        }
    }

    pub(super) fn settle_focus_async(&self, reason: &str) {
        self.pump_thread_messages(reason);
        std::thread::sleep(FULL_WAIT);
        self.pump_thread_messages(&format!("{}+sleep", reason));
    }

    pub(super) unsafe fn new(
        mut tip_info: TipInfo,
        ui_less: bool,
        wine_compat: bool,
    ) -> Result<Self, String> {
        tsf_step(format!(
            "[tsf] TsfRimeAdapter::new: tip clsid={} lang=0x{:04X} profile={} description={}",
            guid_to_registry_string(&tip_info.clsid),
            tip_info.lang_id,
            guid_to_registry_string(&tip_info.profile_guid),
            tip_info.description
        ));

        tsf_step("[tsf] CoInitializeEx(COINIT_APARTMENTTHREADED)");
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| format!("CoInitializeEx failed: {:?}", e))?;
        let com = CoInitGuard;
        tsf_step("[tsf] CoInitializeEx ok");

        fill_tip_profile_from_input_profiles(&mut tip_info);

        tsf_step("[tsf] CoCreateInstance(CLSID_TF_ThreadMgr)");
        let inner_tm: ITfThreadMgr =
            CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("CoCreateInstance(CLSID_TF_ThreadMgr): {:?}", e))?;
        tsf_step("[tsf] CoCreateInstance(CLSID_TF_ThreadMgr) ok");

        tsf_step("[tsf] QI(ITfKeystrokeMgr)");
        let inner_tm_ex = inner_tm
            .cast()
            .map_err(|e| format!("QI(ITfThreadMgrEx): {:?}", e))?;
        let inner_ks: ITfKeystrokeMgr = inner_tm
            .cast()
            .map_err(|e| format!("QI(ITfKeystrokeMgr): {:?}", e))?;
        let inner_source = inner_tm
            .cast()
            .map_err(|e| format!("QI(ITfSource): {:?}", e))?;
        let inner_source_single = inner_tm
            .cast()
            .map_err(|e| format!("QI(ITfSourceSingle): {:?}", e))?;
        let inner_compartment_mgr = inner_tm
            .cast()
            .map_err(|e| format!("QI(ITfCompartmentMgr): {:?}", e))?;
        let inner_lang_bar_item_mgr = acquire_lang_bar_item_mgr(&inner_tm);
        let inner_message_pump = inner_tm
            .cast()
            .map_err(|e| format!("QI(ITfMessagePump): {:?}", e))?;
        if inner_lang_bar_item_mgr.is_none() {
            tsf_step("[tsf] ITfLangBarItemMgr unavailable from Wine; using proxy fallback");
        }
        tsf_step("[tsf] QI(ITfKeystrokeMgr) ok");

        let state = TsfHostState::new(
            inner_tm.clone(),
            inner_tm_ex,
            inner_ks.clone(),
            inner_source,
            inner_source_single,
            inner_compartment_mgr,
            inner_lang_bar_item_mgr,
            inner_message_pump,
            tip_info.clsid,
            tip_info.lang_id,
            tip_info.profile_guid,
        );

        let wrap = ThreadMgrProxy::new(state.clone());
        let thread_mgr: ITfThreadMgr = wrap.into();
        tsf_step("[tsf] ThreadMgrProxy -> ITfThreadMgr ok");

        let (activation, client_id) = ui_less::Activation::start(&thread_mgr, ui_less)?;
        tsf_step("[tsf] load_and_activate_tip ...");
        if wine_compat {
            system_menu::install(&thread_mgr).map_err(|e| format!("TSF system menu: {e}"))?;
        }
        let loaded_tip =
            tip_loader::load_with_compat(&tip_info, &thread_mgr, client_id, wine_compat)?;
        tsf_step("[tsf] load_and_activate_tip returned");

        // Wine's ActivateLanguageProfile instantiates a second TIP on the inner
        // manager via plain Activate, bypassing the proxy's UI-less sink.
        if !ui_less {
            sync_input_processor_profile(&mut tip_info);
        }

        tsf_step("[tsf] TsfRimeAdapter::new complete");
        Ok(Self {
            _com: com,
            _activation: activation,
            state,
            thread_mgr,
            client_id,
            ui_less,
            capped: std::cell::Cell::new(false),
            loaded_tip,
        })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.loaded_tip.activated {
            tsf_step("[tsf] TsfRimeAdapter::drop: ITfTextInputProcessor::Deactivate");
            let deact_result = unsafe { self.loaded_tip.tip.Deactivate() };
            tsf_step(format!("[tsf] Deactivate result: {:?}", deact_result));
        } else {
            tsf_step("[tsf] TsfRimeAdapter::drop: skip Deactivate (TIP never activated)");
        }
        tsf_step("[tsf] TsfRimeAdapter::drop done");
    }
}

#[cfg(test)]
#[test]
fn capped_pump_invalidates_quiet_revision() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_NULL};

    // Use a private queue: do not drain a test runner's STA.
    std::thread::spawn(|| {
        let events = Activity::default();
        drain_messages(&events);
        let before = events.revision();
        for _ in 0..=MESSAGE_LIMIT {
            unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0)) }
                .unwrap();
        }
        assert_eq!(drain_messages(&events), MESSAGE_LIMIT);
        assert!(events.revision() != before);
        let after = events.revision();
        assert_eq!(drain_messages(&events), 1);
        assert!(events.revision() == after);
    })
    .join()
    .unwrap();
}
