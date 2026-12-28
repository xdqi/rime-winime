//! Per-worker COM apartment, thread manager and TIP activation.

use super::diag::tsf_step;
use super::profile::{fill_tip_profile_from_input_profiles, sync_input_processor_profile};
use super::registry::{guid_to_registry_string, TipInfo};
use super::thread_mgr_wrap::{acquire_lang_bar_item_mgr, ThreadMgrProxy, TsfHostState};
use super::{system_menu, tip_loader, ui_less};
use crate::win_keymap;
use std::sync::Arc;
use std::time::Duration;
use windows::core::Interface;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetKeyboardState, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_SHIFT,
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
    loaded_tip: tip_loader::LoadedTip,
    _activation: ui_less::Activation,
    _com: CoInitGuard,
}

impl Apartment {
    fn build_key_state(&self, keycode: u32, modifier: u32) -> [u8; 256] {
        let mut key_state = [0u8; 256];
        let is_keyup = (modifier & (1 << 30)) != 0;
        let is_shift = (modifier & 1) != 0 || win_keymap::is_shifted_char(keycode);
        let is_ctrl = (modifier & 4) != 0;
        let is_alt = (modifier & 8) != 0;
        let vk = win_keymap::rime_to_vk(keycode);

        if is_shift {
            key_state[VK_SHIFT.0 as usize] = 0x80;
            key_state[VK_LSHIFT.0 as usize] = 0x80;
        }
        if is_ctrl {
            key_state[VK_CONTROL.0 as usize] = 0x80;
            key_state[VK_LCONTROL.0 as usize] = 0x80;
        }
        if is_alt {
            key_state[VK_MENU.0 as usize] = 0x80;
            key_state[VK_LMENU.0 as usize] = 0x80;
        }

        let idx = vk.0 as usize;
        if idx < key_state.len() && !is_keyup {
            key_state[idx] = 0x80;
        }

        key_state
    }

    pub(super) fn install_key_state(&self, keycode: u32, modifier: u32) {
        let key_state = self.build_key_state(keycode, modifier);
        unsafe {
            let _ = SetKeyboardState(&key_state);
        }
    }

    pub(super) fn pump_thread_messages(&self, reason: &str) {
        unsafe {
            let mut total = 0usize;
            loop {
                let mut msg = MSG::default();
                if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    break;
                }
                total += 1;
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
                if total >= 256 {
                    tsf_step(format!(
                        "[tsf] pump_thread_messages reason={} hit cap={}",
                        reason, total
                    ));
                    break;
                }
            }
            if reason == "idle" {
                return;
            }
            tsf_step(format!(
                "[tsf] pump_thread_messages reason={} processed={}",
                reason, total
            ));
        }
    }

    pub(super) fn settle_focus_async(&self, reason: &str) {
        self.pump_thread_messages(reason);
        std::thread::sleep(Duration::from_millis(15));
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
