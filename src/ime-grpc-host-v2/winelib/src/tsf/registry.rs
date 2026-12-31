//! Live Win32 registry enumeration for TSF TIP discovery. The pure
//! matching rules live in `crate::registry_core`; this module only reads the
//! registry on the host's Wine startup thread using low-memory buffers for
//! WoW64 compatibility.

#[cfg(not(test))]
mod win32 {
    use super::super::{api, mem, w};
    use crate::registry_core::{
        format_guid, looks_like_tip_dll, parse_guid, resolve_from_tips, ResolvedTip, TipEntry,
    };
    use std::collections::HashSet;
    use std::ptr;

    const CTF_TIP_KEY: &str = r"SOFTWARE\Microsoft\CTF\TIP";
    const CLSID_KEY: &str = r"SOFTWARE\Classes\CLSID";
    const KEY_READ: u32 = 0x0002_0019;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const MAX_SUBKEYS: u32 = 16_384;

    api::on_win32! {
        const HKEY_CURRENT_USER: w::HKEY = winelib::wow64::Handle(0x8000_0001u32 as usize);
        const HKEY_LOCAL_MACHINE: w::HKEY = winelib::wow64::Handle(0x8000_0002u32 as usize);
        type StoredHkey = winelib::Ptr32<w::HKEY__>;
        fn null_stored_hkey() -> StoredHkey {
            winelib::Ptr32::null()
        }
        fn unpack_hkey(raw: StoredHkey) -> w::HKEY {
            winelib::wow64::Handle(raw.addr() as usize)
        }
    }
    api::on_win64! {
        const HKEY_CURRENT_USER: w::HKEY = (0x8000_0001u32 as i32 as isize) as w::HKEY;
        const HKEY_LOCAL_MACHINE: w::HKEY = (0x8000_0002u32 as i32 as isize) as w::HKEY;
        type StoredHkey = w::HKEY;
        fn null_stored_hkey() -> StoredHkey {
            ptr::null_mut()
        }
        fn unpack_hkey(raw: StoredHkey) -> w::HKEY {
            raw
        }
    }

    struct RegKey(w::HKEY);
    impl Drop for RegKey {
        fn drop(&mut self) {
            unsafe {
                w::RegCloseKey(self.0);
            }
        }
    }

    fn open_key(root: w::HKEY, subkey: &str) -> Option<RegKey> {
        let wide = mem::wstr(subkey).ok()?;
        let mut out = mem::new(null_stored_hkey()).ok()?;
        let status = unsafe { w::RegOpenKeyExW(root, wide.as_ptr(), 0, KEY_READ, &mut *out) };
        if status != 0 {
            return None;
        }
        let handle = unpack_hkey(*out);
        if handle.is_null() {
            return None;
        }
        Some(RegKey(handle))
    }

    fn enum_subkeys(key: &RegKey) -> Vec<String> {
        let mut names = Vec::new();
        let Ok(mut buf) = mem::vec![0u16; 256] else {
            return names;
        };
        let Ok(mut len) = mem::new(0u32) else {
            return names;
        };
        for idx in 0..MAX_SUBKEYS {
            *len = buf.len() as u32;
            let status = unsafe {
                w::RegEnumKeyExW(
                    key.0,
                    idx,
                    buf.as_mut_ptr(),
                    &mut *len,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status != 0 {
                break;
            }
            let count = (*len as usize).min(buf.len());
            names.push(String::from_utf16_lossy(&buf[..count]));
        }
        names
    }

    fn expand_env(raw: &str) -> String {
        let Ok(src) = mem::wstr(raw) else {
            return raw.to_owned();
        };
        let Ok(mut dst) = mem::vec![0u16; 1024] else {
            return raw.to_owned();
        };
        let written = unsafe {
            w::ExpandEnvironmentStringsW(src.as_ptr(), dst.as_mut_ptr(), dst.len() as u32)
        };
        if written == 0 || written as usize > dst.len() {
            return raw.to_owned();
        }
        let mut end = written as usize;
        if end > 0 && dst[end - 1] == 0 {
            end -= 1;
        }
        String::from_utf16_lossy(&dst[..end])
    }

    fn read_reg_string(key: &RegKey, value_name: Option<&str>) -> Option<String> {
        let name_wide = match value_name {
            Some(name) if !name.is_empty() => Some(mem::wstr(name).ok()?),
            _ => None,
        };
        let mut reg_type = mem::new(0u32).ok()?;
        let mut buf = mem::vec![0u16; 1024].ok()?;
        let mut bytes = mem::new((buf.len() * 2) as u32).ok()?;
        let status = unsafe {
            w::RegQueryValueExW(
                key.0,
                name_wide.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                ptr::null_mut(),
                &mut *reg_type,
                buf.as_mut_ptr().cast::<u8>(),
                &mut *bytes,
            )
        };
        if status != 0 || (*reg_type != REG_SZ && *reg_type != REG_EXPAND_SZ) {
            return None;
        }
        let mut units = ((*bytes as usize) / 2).min(buf.len());
        while units > 0 && buf[units - 1] == 0 {
            units -= 1;
        }
        if units == 0 {
            return None;
        }
        let raw = String::from_utf16_lossy(&buf[..units]);
        Some(if *reg_type == REG_EXPAND_SZ {
            expand_env(&raw)
        } else {
            raw
        })
    }

    fn get_inproc_server32(clsid_str: &str) -> Option<String> {
        let path = format!(r"{CLSID_KEY}\{clsid_str}\InprocServer32");
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            if let Some(key) = open_key(root, &path) {
                if let Some(val) = read_reg_string(&key, None) {
                    return Some(val);
                }
            }
        }
        None
    }

    fn get_clsid_description(clsid_str: &str) -> Option<String> {
        let path = format!(r"{CLSID_KEY}\{clsid_str}");
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            if let Some(key) = open_key(root, &path) {
                if let Some(val) = read_reg_string(&key, None) {
                    return Some(val);
                }
            }
        }
        None
    }

    pub(crate) fn discover_tips() -> Vec<TipEntry> {
        let mut tips = Vec::new();
        let mut seen = HashSet::new();

        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            let Some(ctf) = open_key(root, CTF_TIP_KEY) else {
                continue;
            };
            for clsid_str in enum_subkeys(&ctf) {
                let Some(clsid) = parse_guid(&clsid_str) else {
                    continue;
                };
                let dll_path = get_inproc_server32(&clsid_str).unwrap_or_default();
                let clsid_desc = get_clsid_description(&clsid_str);
                let mut found_profile = false;
                if let Some(lp) = open_key(root, &format!(r"{CTF_TIP_KEY}\{clsid_str}\LanguageProfile"))
                {
                    for lang in enum_subkeys(&lp) {
                        let Some(lang_key) = open_key(
                            root,
                            &format!(r"{CTF_TIP_KEY}\{clsid_str}\LanguageProfile\{lang}"),
                        ) else {
                            continue;
                        };
                        for prof in enum_subkeys(&lang_key) {
                            if parse_guid(&prof).is_none() {
                                continue;
                            }
                            let Some(prof_key) = open_key(
                                root,
                                &format!(
                                    r"{CTF_TIP_KEY}\{clsid_str}\LanguageProfile\{lang}\{prof}"
                                ),
                            ) else {
                                continue;
                            };
                            let description = read_reg_string(&prof_key, Some("Description"))
                                .or_else(|| clsid_desc.clone())
                                .unwrap_or_else(|| clsid_str.clone());
                            found_profile = true;
                            seen.insert(clsid);
                            tips.push(TipEntry {
                                clsid,
                                description,
                                dll_path: dll_path.clone(),
                            });
                        }
                    }
                }
                if !found_profile && seen.insert(clsid) {
                    let description = clsid_desc.unwrap_or_else(|| clsid_str.clone());
                    tips.push(TipEntry {
                        clsid,
                        description,
                        dll_path,
                    });
                }
            }
        }

        // Fallback scan for TIPs registered under Classes\CLSID without CTF\TIP
        // (e.g., WeType or Google Japanese Input under Wine).
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            let Some(classes) = open_key(root, CLSID_KEY) else {
                continue;
            };
            for clsid_str in enum_subkeys(&classes) {
                let Some(clsid) = parse_guid(&clsid_str) else {
                    continue;
                };
                if seen.contains(&clsid) {
                    continue;
                }
                let Some(dll_path) = get_inproc_server32(&clsid_str) else {
                    continue;
                };
                if !looks_like_tip_dll(&dll_path) {
                    continue;
                }
                let description =
                    get_clsid_description(&clsid_str).unwrap_or_else(|| clsid_str.clone());
                tracing::debug!(
                    clsid = %format_guid(clsid),
                    description = %description,
                    dll = %dll_path,
                    "discovered fallback TIP under Classes\\CLSID"
                );
                seen.insert(clsid);
                tips.push(TipEntry {
                    clsid,
                    description,
                    dll_path,
                });
            }
        }

        tracing::debug!(count = tips.len(), "enumerated registered TSF TIPs");
        tips
    }

    pub(crate) fn resolve_tip(
        clsid: Option<&str>,
        name: Option<&str>,
        dll: Option<&str>,
    ) -> Result<ResolvedTip, String> {
        let resolved = resolve_from_tips(clsid, name, dll, discover_tips)?;
        tracing::info!(
            clsid = %format_guid(resolved.clsid),
            explicit_dll = resolved.dll.as_deref().unwrap_or("<com>"),
            description = resolved.description.as_deref().unwrap_or("<clsid>"),
            "resolved TSF TIP"
        );
        Ok(resolved)
    }
}

#[cfg(not(test))]
pub(crate) use win32::resolve_tip;
