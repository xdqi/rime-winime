// windows-implement 0.58 requires safe trait methods even for raw COM buffers.
// Retain the public builders and their interface conversions, but never expose
// those callbacks as safe Rust methods. Each conversion moves the original Arc
// into one private COM object, with the same interface order and identity.
macro_rules! com_builder {
    ($builder:ident => $object:ident { $field:ident: $type:ty }, $($iface:ident),+ $(,)?) => {
        #[windows::core::implement($($iface),+)]
        struct $object {
            $field: $type,
        }

        com_builder!(@convert $builder, $object, $field;
            windows::core::IUnknown, windows::core::IInspectable, $($iface),+);
    };
    (@convert $builder:ident, $object:ident, $field:ident; $($iface:ty),+) => {
        $(impl From<$builder> for $iface {
            fn from(value: $builder) -> Self {
                $object { $field: value.$field }.into()
            }
        })+
    };
}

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
    ///
    /// # Safety
    /// Only pass a trusted in-process TIP. Its COM registration and fallback DLL must match
    /// the host architecture and honor the TSF apartment contract.
    pub unsafe fn new(tip_info: TipInfo) -> Result<Self, String> {
        Self::new_with_ui_mode(tip_info, false, false)
    }

    /// Resolve from CLI-style options and construct the adapter.
    ///
    /// # Safety
    /// The selected COM registration and any fallback DLL must be trusted, same-bitness
    /// TIPs. Resolution and activation can execute native code.
    pub unsafe fn from_options(
        tip_clsid: Option<&str>,
        tip_name: Option<&str>,
        tip_dll: Option<&str>,
    ) -> Result<Self, String> {
        Self::from_options_with_ui_mode(tip_clsid, tip_name, tip_dll, false)
    }

    /// Resolve and activate a TIP with optional application-owned candidate UI.
    ///
    /// # Safety
    /// The resolved TIP must satisfy the trust and ABI requirements of
    /// [`Self::from_options`], including when candidate UI is disabled.
    pub unsafe fn from_options_with_ui_mode(
        tip_clsid: Option<&str>,
        tip_name: Option<&str>,
        tip_dll: Option<&str>,
        ui_less: bool,
    ) -> Result<Self, String> {
        Self::from_options_with_compat(tip_clsid, tip_name, tip_dll, ui_less, false)
    }

    /// Resolve a TIP and optionally enable the supported Wine compatibility path.
    ///
    /// # Safety
    /// Use only a trusted, matching TIP and runtime. With compatibility enabled, the
    /// selected module must match the supported Wine factory bindings and no other code may
    /// concurrently modify its imports.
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
