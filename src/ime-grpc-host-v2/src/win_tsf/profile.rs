//! Language profile lookup and TSF compartment access on the owning STA.

use super::diag::tsf_step;
use super::registry::{guid_to_registry_string, TipInfo};
use windows::core::VARIANT;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::TextServices::{
    CLSID_TF_InputProcessorProfiles, ITfCompartmentMgr, ITfInputProcessorProfiles,
    GUID_COMPARTMENT_EMPTYCONTEXT, GUID_COMPARTMENT_KEYBOARD_DISABLED,
    GUID_COMPARTMENT_KEYBOARD_INPUTMODE, GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION,
    GUID_COMPARTMENT_KEYBOARD_INPUTMODE_SENTENCE, GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
    GUID_TFCAT_TIP_KEYBOARD, TF_CONVERSIONMODE_NATIVE, TF_LANGUAGEPROFILE,
    TF_PROFILETYPE_INPUTPROCESSOR,
};

fn describe_compartment_guid(guid: &windows::core::GUID) -> &'static str {
    if *guid == GUID_COMPARTMENT_EMPTYCONTEXT {
        "GUID_COMPARTMENT_EMPTYCONTEXT"
    } else if *guid == GUID_COMPARTMENT_KEYBOARD_DISABLED {
        "GUID_COMPARTMENT_KEYBOARD_DISABLED"
    } else if *guid == GUID_COMPARTMENT_KEYBOARD_OPENCLOSE {
        "GUID_COMPARTMENT_KEYBOARD_OPENCLOSE"
    } else if *guid == GUID_COMPARTMENT_KEYBOARD_INPUTMODE {
        "GUID_COMPARTMENT_KEYBOARD_INPUTMODE"
    } else if *guid == GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION {
        "GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION"
    } else if *guid == GUID_COMPARTMENT_KEYBOARD_INPUTMODE_SENTENCE {
        "GUID_COMPARTMENT_KEYBOARD_INPUTMODE_SENTENCE"
    } else {
        "unknown"
    }
}

unsafe fn compartment_i32(mgr: &ITfCompartmentMgr, guid: &windows::core::GUID) -> Option<i32> {
    let compartment = mgr.GetCompartment(guid).ok()?;
    let value = compartment.GetValue().ok()?;
    Some(value.as_raw().Anonymous.Anonymous.Anonymous.lVal)
}

pub(super) unsafe fn log_compartment_snapshot(label: &str, mgr: &ITfCompartmentMgr) {
    for guid in [
        GUID_COMPARTMENT_EMPTYCONTEXT,
        GUID_COMPARTMENT_KEYBOARD_DISABLED,
        GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
        GUID_COMPARTMENT_KEYBOARD_INPUTMODE,
        GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION,
        GUID_COMPARTMENT_KEYBOARD_INPUTMODE_SENTENCE,
    ] {
        tsf_step(format!(
            "[tsf] compartment {} {} ({:?}) = {:?}",
            label,
            describe_compartment_guid(&guid),
            guid,
            compartment_i32(mgr, &guid)
        ));
    }
}

pub(super) unsafe fn set_compartment_i4(
    mgr: &ITfCompartmentMgr,
    client_id: u32,
    guid: &windows::core::GUID,
    value: i32,
) {
    if let Ok(compartment) = mgr.GetCompartment(guid) {
        let var = VARIANT::from(value);
        let result = compartment.SetValue(client_id, &var);
        tsf_step(format!(
            "[tsf] set_compartment_i4 guid={:?} value={} -> {:?}",
            guid, value, result
        ));
    } else {
        tsf_step(format!(
            "[tsf] set_compartment_i4 guid={:?} value={} -> GetCompartment failed",
            guid, value
        ));
    }
}

pub(super) unsafe fn initialize_keyboard_compartments(mgr: &ITfCompartmentMgr, client_id: u32) {
    set_compartment_i4(mgr, client_id, &GUID_COMPARTMENT_KEYBOARD_DISABLED, 0);
    set_compartment_i4(mgr, client_id, &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, 1);
    set_compartment_i4(
        mgr,
        client_id,
        &GUID_COMPARTMENT_KEYBOARD_INPUTMODE,
        TF_CONVERSIONMODE_NATIVE as i32,
    );
    set_compartment_i4(
        mgr,
        client_id,
        &GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION,
        TF_CONVERSIONMODE_NATIVE as i32,
    );
    set_compartment_i4(
        mgr,
        client_id,
        &GUID_COMPARTMENT_KEYBOARD_INPUTMODE_SENTENCE,
        0,
    );
}

pub(super) unsafe fn sync_input_processor_profile(tip_info: &mut TipInfo) {
    let profiles: ITfInputProcessorProfiles =
        match CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER) {
            Ok(p) => p,
            Err(e) => {
                tsf_step(format!(
                    "[tsf] input profiles unavailable for sync: {:?}",
                    e
                ));
                return;
            }
        };

    let current_lang = profiles.GetCurrentLanguage();
    tsf_step(format!(
        "[tsf] input profiles current_lang before sync={:?} target=0x{:04X}",
        current_lang, tip_info.lang_id
    ));

    if current_lang.ok() != Some(tip_info.lang_id) {
        let result = profiles.ChangeCurrentLanguage(tip_info.lang_id);
        tsf_step(format!(
            "[tsf] input profiles ChangeCurrentLanguage(0x{:04X}) -> {:?}",
            tip_info.lang_id, result
        ));
        if result.is_ok() && tip_info.profile_guid == windows::core::GUID::zeroed() {
            fill_tip_profile_from_input_profiles(tip_info);
        }
    }

    if tip_info.profile_guid == windows::core::GUID::zeroed() {
        tsf_step(format!(
            "[tsf] input profiles skip ActivateLanguageProfile: zero profile guid for {}",
            guid_to_registry_string(&tip_info.clsid)
        ));
        return;
    }

    let activate_result =
        profiles.ActivateLanguageProfile(&tip_info.clsid, tip_info.lang_id, &tip_info.profile_guid);
    tsf_step(format!(
        "[tsf] input profiles ActivateLanguageProfile clsid={} lang=0x{:04X} profile={} -> {:?}",
        guid_to_registry_string(&tip_info.clsid),
        tip_info.lang_id,
        guid_to_registry_string(&tip_info.profile_guid),
        activate_result
    ));

    let mut active_lang = 0u16;
    let mut active_profile_guid = windows::core::GUID::zeroed();
    let active_profile = profiles.GetActiveLanguageProfile(
        &tip_info.clsid,
        &mut active_lang,
        &mut active_profile_guid,
    );
    tsf_step(format!(
        "[tsf] input profiles GetActiveLanguageProfile clsid={} -> {:?} lang=0x{:04X} profile={}",
        guid_to_registry_string(&tip_info.clsid),
        active_profile,
        active_lang,
        guid_to_registry_string(&active_profile_guid)
    ));
}

pub(super) unsafe fn fill_tip_profile_from_input_profiles(tip_info: &mut TipInfo) {
    if tip_info.profile_guid == windows::core::GUID::zeroed() {
        let profiles: ITfInputProcessorProfiles =
            match CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER) {
                Ok(p) => p,
                Err(e) => {
                    tsf_step(format!(
                        "[tsf] input profiles unavailable for profile fill: {:?}",
                        e
                    ));
                    return;
                }
            };

        for lang in [tip_info.lang_id, 0x0411, 0x0409] {
            let Ok(enum_profiles) = profiles.EnumLanguageProfiles(lang) else {
                continue;
            };
            loop {
                let mut fetched = 0u32;
                let mut items = [TF_LANGUAGEPROFILE::default(); 1];
                if enum_profiles.Next(&mut items, &mut fetched).is_err() || fetched == 0 {
                    break;
                }

                let item = items[0];
                if item.clsid != tip_info.clsid || item.catid != GUID_TFCAT_TIP_KEYBOARD {
                    continue;
                }

                tip_info.lang_id = item.langid;
                tip_info.profile_guid = item.guidProfile;
                if let Ok(desc) = profiles.GetLanguageProfileDescription(
                    &tip_info.clsid,
                    item.langid,
                    &item.guidProfile,
                ) {
                    let desc = desc.to_string();
                    if !desc.trim().is_empty() {
                        tip_info.description = desc;
                    }
                }
                tsf_step(format!(
                    "[tsf] Filled TIP profile from ITfInputProcessorProfiles: clsid={} lang=0x{:04X} profile={} active={} profile_type={}",
                    guid_to_registry_string(&tip_info.clsid),
                    tip_info.lang_id,
                    guid_to_registry_string(&tip_info.profile_guid),
                    item.fActive.as_bool(),
                    TF_PROFILETYPE_INPUTPROCESSOR
                ));
                break;
            }

            if tip_info.profile_guid != windows::core::GUID::zeroed() {
                break;
            }
        }
    }
}
