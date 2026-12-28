//! Observed TIP preferences, independent of COM and the opt-in Wine bindings.

use super::registry::TipInfo;
use std::time::Duration;
use windows::core::GUID;
use windows::Win32::UI::TextServices::{
    TF_CONVERSIONMODE_FULLSHAPE, TF_CONVERSIONMODE_NATIVE, TF_CONVERSIONMODE_ROMAN,
};

pub(super) const GOOGLE_JA: GUID = GUID::from_u128(0xD5A86FD5_5308_47EA_AD16_9C4EB160EC3C);
pub(super) const WETYPE: GUID = GUID::from_u128(0x86598FB9_66A2_463E_B9C2_AEB906D477AD);

// Some installers register the class but omit the LanguageProfile key under Wine.
pub(super) fn apply_known_tip_profile_fallback(tip: &mut TipInfo) {
    let (lang, profile) = match tip.clsid {
        // Google Japanese Input: src/win32/base/tsf_profile.cc
        GOOGLE_JA => (
            0x0411,
            GUID::from_u128(0x773EB24E_CA1D_4B1B_B420_FA985BB0B80D),
        ),
        WETYPE => (
            0x0804,
            GUID::from_u128(0x607FDF85_FCC8_4DBD_A365_41296F980C9C),
        ),
        _ => return,
    };
    if tip.lang_id == 0 || tip.lang_id == 0x0804 {
        tip.lang_id = lang;
    }
    if tip.profile_guid == GUID::zeroed() {
        tip.profile_guid = profile;
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ThreadMode {
    Unchanged,
    InitializeKeyboard,
    OpenWithConversion(u32),
}

pub(super) fn thread_mode(clsid: GUID) -> ThreadMode {
    match clsid {
        WETYPE => ThreadMode::InitializeKeyboard,
        // The Japanese TIP can start closed even with native document and global modes.
        GOOGLE_JA => ThreadMode::OpenWithConversion(
            TF_CONVERSIONMODE_NATIVE | TF_CONVERSIONMODE_FULLSHAPE | TF_CONVERSIONMODE_ROMAN,
        ),
        _ => ThreadMode::Unchanged,
    }
}

pub(super) fn startup_grace(clsid: GUID, wine_compat: bool) -> Option<Duration> {
    // WeType's external engine may acknowledge and drop early keys after ActivateEx.
    (wine_compat && clsid == WETYPE).then_some(Duration::from_secs(2))
}

// Only this UI-less profile has passed the detach/reopen and unfinished
// composition trials. Do not retain an arbitrary TIP between clients.
pub(super) fn reusable_sta(clsid: GUID, ui_less: bool, wine_compat: bool) -> bool {
    const SOGOU: GUID = GUID::from_u128(0xE7EA138E_69F8_11D7_A6EA_00065B844310);
    ui_less && !wine_compat && clsid == SOGOU
}

pub(super) fn prefers_keyboard_confirmation(clsid: GUID) -> bool {
    // WeType 3.0.5 Finalize inserts text but leaves its external engine composing.
    clsid == WETYPE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(clsid: GUID, lang_id: u16, profile_guid: GUID) -> (u16, GUID) {
        let mut tip = TipInfo {
            clsid,
            description: String::new(),
            dll_path: String::new(),
            lang_id,
            profile_guid,
        };
        apply_known_tip_profile_fallback(&mut tip);
        (tip.lang_id, tip.profile_guid)
    }

    #[test]
    fn unknown_tip_keeps_the_standard_path() {
        let other = GUID::from_u128(1);
        let empty = GUID::zeroed();
        assert_eq!(profile(other, 0, empty), (0, empty));
        assert_eq!(thread_mode(other), ThreadMode::Unchanged);
        assert!(!prefers_keyboard_confirmation(other));
        assert_eq!(startup_grace(other, false), None);
        assert_eq!(startup_grace(other, true), None);
    }

    #[test]
    fn profile_defaults_preserve_explicit_values_independently() {
        let custom = GUID::from_u128(2);
        let ja = GUID::from_u128(0x773EB24E_CA1D_4B1B_B420_FA985BB0B80D);
        let zh = GUID::from_u128(0x607FDF85_FCC8_4DBD_A365_41296F980C9C);
        assert_eq!(profile(GOOGLE_JA, 0, GUID::zeroed()), (0x0411, ja));
        assert_eq!(profile(WETYPE, 0, GUID::zeroed()), (0x0804, zh));
        assert_eq!(profile(GOOGLE_JA, 0x0804, custom), (0x0411, custom));
        assert_eq!(profile(GOOGLE_JA, 0x0409, GUID::zeroed()), (0x0409, ja));
        assert_eq!(profile(WETYPE, 0x0409, custom), (0x0409, custom));
    }

    #[test]
    fn only_wetype_with_wine_compat_gets_startup_grace() {
        assert_eq!(startup_grace(WETYPE, false), None);
        assert_eq!(startup_grace(WETYPE, true), Some(Duration::from_secs(2)));
        assert_eq!(startup_grace(GOOGLE_JA, false), None);
        assert_eq!(startup_grace(GOOGLE_JA, true), None);
    }

    #[test]
    fn thread_modes_and_confirmation_are_not_wine_switches() {
        assert_eq!(thread_mode(WETYPE), ThreadMode::InitializeKeyboard);
        assert!(prefers_keyboard_confirmation(WETYPE));
        assert_eq!(thread_mode(GOOGLE_JA), ThreadMode::OpenWithConversion(0x19));
        assert!(!prefers_keyboard_confirmation(GOOGLE_JA));
    }
}
