mod apartment;
pub mod diag;
mod host_context;
mod profile;
mod readiness;
pub mod registry;
mod session;
mod system_menu;
pub mod text_store;
pub mod thread_mgr_wrap;
pub mod tip_loader;
mod tip_policy;
pub mod tsf_candidates;
mod ui_less;
mod wine_compat;
mod worker;

use apartment::Apartment;
use diag::tsf_step;
use registry::{guid_to_registry_string, resolve_tip, TipInfo};
use session::TsfSession;
pub use worker::TsfRimeAdapter;

impl TsfRimeAdapter {
    /// Build a TSF backend from a resolved [`TipInfo`].
    pub unsafe fn new(tip_info: TipInfo) -> Result<Self, String> {
        Self::new_with_ui_mode(tip_info, false, false)
    }

    /// Resolve from CLI-style options and construct the adapter.
    pub unsafe fn from_options(
        tip_clsid: Option<&str>,
        tip_name: Option<&str>,
        tip_dll: Option<&str>,
    ) -> Result<Self, String> {
        Self::from_options_with_ui_mode(tip_clsid, tip_name, tip_dll, false)
    }

    pub unsafe fn from_options_with_ui_mode(
        tip_clsid: Option<&str>,
        tip_name: Option<&str>,
        tip_dll: Option<&str>,
        ui_less: bool,
    ) -> Result<Self, String> {
        Self::from_options_with_compat(tip_clsid, tip_name, tip_dll, ui_less, false)
    }

    pub unsafe fn from_options_with_compat(
        tip_clsid: Option<&str>,
        tip_name: Option<&str>,
        tip_dll: Option<&str>,
        ui_less: bool,
        wine_compat: bool,
    ) -> Result<Self, String> {
        tsf_step(format!(
            "[tsf] from_options: tip_clsid={:?} tip_name={:?} tip_dll={:?}",
            tip_clsid, tip_name, tip_dll
        ));
        let info = resolve_tip(tip_clsid, tip_name, tip_dll)?;
        tsf_step(format!(
            "[tsf] resolve_tip -> clsid={} lang=0x{:04X} profile={} dll={} description={}",
            guid_to_registry_string(&info.clsid),
            info.lang_id,
            guid_to_registry_string(&info.profile_guid),
            info.dll_path,
            info.description
        ));
        Self::new_with_ui_mode(info, ui_less, wine_compat)
    }
}
