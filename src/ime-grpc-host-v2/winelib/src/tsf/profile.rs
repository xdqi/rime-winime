//! TSF profile discovery and VT_I4 keyboard compartments. An explicit DLL
//! without a registered language profile remains a valid activation path.
use super::*;

const PROFILES: u128 = 0x33c53a50_f456_4884_b049_85fd643ecfed;
pub(super) const CATEGORY_MGR: u128 = 0xa4b544a1_438d_4b41_9325_869523e2d6c7;
const KEYBOARD: u128 = 0x34745c63_b2f0_4784_8b67_5e12c8701a31;
const EMPTY: u128 = 0xd7487dbf_804e_41c5_894d_ad96fd4eea13;
const DISABLED: u128 = 0x71a5b253_1951_466b_9fbc_9c8808fa84f2;
const OPEN: u128 = 0x58273aad_01bb_4164_95c6_755ba0b5162d;
const INPUT: u128 = 0xb6592511_bcee_4122_a7c4_09f4b3fa4396;
const CONVERSION: u128 = 0xccf05dd8_4a87_11d7_a6e2_00065b84435c;
const SENTENCE: u128 = 0xccf05dd9_4a87_11d7_a6e2_00065b84435c;
const VT_I4: u16 = 3;

pub(super) struct Profile {
    tip: u128,
    lang: u16,
    id: u128,
}
impl Profile {
    pub fn record(&self) -> w::TF_LANGUAGEPROFILE {
        w::TF_LANGUAGEPROFILE {
            clsid: guid(self.tip),
            catid: guid(KEYBOARD),
            langid: self.lang,
            guidProfile: guid(self.id),
            fActive: 1,
        }
    }
    // The two qualified installations can omit LanguageProfile under Wine.
    // These are local activation notifications, not system registrations.
    pub fn fallback(tip: u128) -> Option<Self> {
        let (lang, id) = match tip {
            GOOGLE_JA => (0x0411, 0x773eb24e_ca1d_4b1b_b420_fa985bb0b80d),
            WETYPE => (0x0804, 0x607fdf85_fcc8_4dbd_a365_41296f980c9c),
            _ => return None,
        };
        Some(Self { tip, lang, id })
    }
    pub unsafe fn discover(tip: u128, activate: bool) -> Option<Self> {
        let profiles = create::<com::ITfInputProcessorProfiles>(PROFILES).ok()?;
        let p = profiles.as_raw();
        let cls = mem::new(guid(tip)).ok()?;
        let mut lang = mem::new(0u16).ok()?;
        let mut id = mem::new(GUID::default()).ok()?;
        if w::ITfInputProcessorProfiles_GetActiveLanguageProfile(p, &*cls, &mut *lang, &mut *id)
            == 0
            && *lang != 0
            && value(&id) != 0
        {
            return Some(Self {
                tip,
                lang: *lang,
                id: value(&id),
            });
        }
        // Do not change the system language or pick among ambiguous profiles.
        ok(w::ITfInputProcessorProfiles_GetCurrentLanguage(
            p, &mut *lang,
        ))
        .ok()?;
        let iter = com::IEnumTfLanguageProfiles::from_raw(
            output(|out| w::ITfInputProcessorProfiles_EnumLanguageProfiles(p, *lang, out)).ok()?,
        )
        .ok()?;
        let mut row = mem::new(w::TF_LANGUAGEPROFILE::default()).ok()?;
        let mut got = mem::new(0u32).ok()?;
        let mut found = None;
        for _ in 0..256 {
            *got = 0;
            let hr = w::IEnumTfLanguageProfiles_Next(iter.as_raw(), 1, &mut *row, &mut *got);
            if hr == 1 && *got == 0 {
                // Wine activates a second TIP on its inner manager. Never do
                // that behind the factory adapter or before it is installed.
                if !activate {
                    return found;
                }
                let profile: Self = found?;
                *id = guid(profile.id);
                ok(w::ITfInputProcessorProfiles_ActivateLanguageProfile(
                    p, &*cls, *lang, &*id,
                ))
                .ok()?;
                return Some(profile);
            }
            if hr != 0 || *got != 1 {
                return None;
            }
            if row.langid == *lang
                && value(&row.clsid) == tip
                && value(&row.catid) == KEYBOARD
                && value(&row.guidProfile) != 0
            {
                let profile = Self {
                    tip,
                    lang: *lang,
                    id: value(&row.guidProfile),
                };
                if row.fActive != 0 {
                    return Some(profile);
                }
                if found.replace(profile).is_some() {
                    return None;
                }
            }
        }
        None
    }
}

// The category manager owns the GUID-atom mapping. Never substitute a host
// counter or publish an atom from another manager if Wine declines it.
pub(super) unsafe fn category_atom(id: u128) -> com::Result<u32> {
    let mgr = create::<com::ITfCategoryMgr>(CATEGORY_MGR)?;
    let mut target = mem::new(guid(id)).map_err(|_| OOM)?;
    let mut atom = mem::new(0u32).map_err(|_| OOM)?;
    ok(w::ITfCategoryMgr_RegisterGUID(
        mgr.as_raw(),
        &*target,
        &mut *atom,
    ))?;
    *target = GUID::default();
    ok(w::ITfCategoryMgr_GetGUID(mgr.as_raw(), *atom, &mut *target))?;
    if value(&target) != id {
        return Err(NOT_IMPL);
    }
    Ok(*atom)
}

unsafe fn initialize(
    manager: &com::ITfCompartmentMgr,
    client: u32,
    id: u128,
    initial: i32,
    overwrite: bool,
) -> com::Result<()> {
    let key = mem::new(guid(id)).map_err(|_| OOM)?;
    let compartment = com::ITfCompartment::from_raw(output(|out| {
        w::ITfCompartmentMgr_GetCompartment(manager.as_raw(), &*key, out)
    })?)?;
    let mut v = mem::new(w::tagVARIANT::default()).map_err(|_| OOM)?;
    if !overwrite {
        let hr = w::ITfCompartment_GetValue(compartment.as_raw(), &mut *v);
        let set = hr == 0 && v.Anonymous.Anonymous.vt != 0;
        ok(w::VariantClear(&mut *v))?;
        if hr < 0 {
            return Err(hr);
        }
        if set {
            return Ok(());
        }
    }
    v.Anonymous.Anonymous.vt = VT_I4;
    v.Anonymous.Anonymous.Anonymous.lVal = initial;
    ok(w::ITfCompartment_SetValue(
        compartment.as_raw(),
        client,
        &*v,
    ))
}

// Apply the TIP-specific thread mode after SetFocus, not while creating
// the context. Never replace the global conversion mode to open Japanese.
pub(super) unsafe fn focused(
    manager: &com::ITfThreadMgrEx,
    client: u32,
    tip: u128,
) -> com::Result<()> {
    let thread = manager.cast::<com::ITfCompartmentMgr>()?;
    if tip == GOOGLE_JA {
        // TF_CONVERSIONMODE_NATIVE | FULLSHAPE | ROMAN
        initialize(&thread, client, CONVERSION, 0x19, true)?;
        initialize(&thread, client, OPEN, 1, true)?;
    } else if tip == WETYPE {
        for (key, value) in KEYBOARD_DEFAULTS {
            initialize(&thread, client, key, value, true)?;
        }
    }
    Ok(())
}

const KEYBOARD_DEFAULTS: [(u128, i32); 5] = [
    (DISABLED, 0),
    (OPEN, 1),
    (INPUT, 1),
    (CONVERSION, 1),
    (SENTENCE, 0),
];

pub(super) unsafe fn keyboard(
    manager: &com::ITfThreadMgrEx,
    ctx: &com::ITfContext,
    client: u32,
    compat: bool,
) {
    let context = ctx.cast::<com::ITfCompartmentMgr>().ok();
    let global = output(|out| w::ITfThreadMgrEx_GetGlobalCompartment(manager.as_raw(), out))
        .and_then(|p| com::ITfCompartmentMgr::from_raw(p))
        .ok();
    let thread = if compat {
        None
    } else {
        manager.cast::<com::ITfCompartmentMgr>().ok()
    };
    if let Some(m) = &context {
        let _ = initialize(m, client, EMPTY, 0, true);
    }
    for (mgr, own) in [(context, true), (global, false), (thread, false)] {
        if let Some(mgr) = mgr {
            for (key, value) in KEYBOARD_DEFAULTS {
                // A partial Wine implementation can reject individual compartments.
                let _ = initialize(&mgr, client, key, value, own);
            }
        }
    }
}
