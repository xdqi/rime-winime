//! Registry-backed TSF TIP discovery (`--tip-name` and basename `--tip-dll`).
//! Pure matching rules stay testable without Wine; Win32 reads run on the
//! host's Wine startup thread using low-memory buffers for WoW64 compatibility.

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TipEntry {
    pub clsid: u128,
    pub description: String,
    pub dll_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedTip {
    pub clsid: u128,
    pub dll: Option<String>,
    pub description: Option<String>,
}

pub(crate) fn is_absolute_windows_path(s: &str) -> bool {
    let s = s.trim();
    s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && matches!(s.as_bytes().get(1..3), Some(b":\\" | b":/"))
        && !s.contains('\0')
}

pub(crate) fn parse_guid(raw: &str) -> Option<u128> {
    uuid::Uuid::parse_str(raw.trim())
        .ok()
        .map(|u| u.as_u128())
        .filter(|&v| v != 0)
}

pub(crate) fn format_guid(clsid: u128) -> String {
    let mut buf = uuid::Uuid::encode_buffer();
    let hyphenated = uuid::Uuid::from_u128(clsid)
        .hyphenated()
        .encode_upper(&mut buf);
    format!("{{{hyphenated}}}")
}

pub(crate) fn file_name(path: &str) -> Option<&str> {
    path.trim()
        .trim_matches('"')
        .rsplit(['\\', '/'])
        .find(|s| !s.is_empty())
}

fn normalize_path(path: &str) -> String {
    path.trim()
        .trim_matches('"')
        .replace('/', "\\")
        .to_ascii_lowercase()
}

pub(crate) fn looks_like_tip_dll(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    low.contains("ime") || low.contains("tip") || low.contains("textinput") || low.contains("input")
}

fn dll_matches_exact(registered: &str, query: &str) -> bool {
    if registered.is_empty() {
        return false;
    }
    let reg_norm = normalize_path(registered);
    let q_norm = normalize_path(query);
    if reg_norm == q_norm {
        return true;
    }
    if !q_norm.contains('\\') && !q_norm.contains(':') {
        return file_name(registered)
            .is_some_and(|name| name.eq_ignore_ascii_case(query.trim().trim_matches('"')));
    }
    false
}

fn dll_matches_substr(registered: &str, query: &str) -> bool {
    if registered.is_empty() {
        return false;
    }
    let reg_norm = normalize_path(registered);
    let q_norm = normalize_path(query);
    reg_norm.contains(&q_norm)
        || file_name(registered).is_some_and(|name| name.to_ascii_lowercase().contains(&q_norm))
}

fn dedup_by_clsid(entries: Vec<&TipEntry>) -> Vec<&TipEntry> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in entries {
        if seen.insert(entry.clsid) {
            out.push(entry);
        }
    }
    out
}

pub(crate) fn resolve_from_tips(
    clsid: Option<&str>,
    name: Option<&str>,
    dll: Option<&str>,
    discover: impl FnOnce() -> Vec<TipEntry>,
) -> Result<ResolvedTip, String> {
    let clsid = clsid.map(str::trim).filter(|s| !s.is_empty());
    let name = name.map(str::trim).filter(|s| !s.is_empty());
    let dll = dll.map(str::trim).filter(|s| !s.is_empty());

    if let Some(d) = dll {
        if d.contains('\0') {
            return Err("invalid NUL byte in --tip-dll".into());
        }
    }
    if let Some(n) = name {
        if n.contains('\0') {
            return Err("invalid NUL byte in --tip-name".into());
        }
    }

    if let Some(raw) = clsid {
        if name.is_some() {
            return Err("specify either --tip-clsid or --tip-name, not both".into());
        }
        let parsed = uuid::Uuid::parse_str(raw)
            .map_err(|_| "invalid TIP CLSID".to_owned())?
            .as_u128();
        if parsed == 0 {
            return Err("empty TIP CLSID".into());
        }
        return match dll {
            None => Ok(ResolvedTip {
                clsid: parsed,
                dll: None,
                description: None,
            }),
            Some(path) if is_absolute_windows_path(path) => Ok(ResolvedTip {
                clsid: parsed,
                dll: Some(path.to_owned()),
                description: None,
            }),
            Some(basename) => {
                let tips = discover();
                let matched = tips.iter().find(|t| {
                    t.clsid == parsed
                        && (dll_matches_exact(&t.dll_path, basename)
                            || dll_matches_substr(&t.dll_path, basename))
                });
                if let Some(entry) = matched {
                    Ok(ResolvedTip {
                        clsid: parsed,
                        dll: None,
                        description: Some(entry.description.clone()),
                    })
                } else {
                    Err(format!(
                        "non-absolute --tip-dll '{basename}' did not match a registered InprocServer32 for {}; pass an absolute Windows path (X:\\...) for an unregistered TIP",
                        format_guid(parsed)
                    ))
                }
            }
        };
    }

    if let Some(query) = name {
        let tips = discover();
        if tips.is_empty() {
            return Err("no TSF TIPs found in registry".into());
        }
        let q_low = query.to_lowercase();
        let explicit_abs = dll.filter(|d| is_absolute_windows_path(d));
        let dll_filter = dll.filter(|d| !is_absolute_windows_path(d));
        let all_name_matches: Vec<&TipEntry> = tips
            .iter()
            .filter(|t| t.description.to_lowercase().contains(&q_low))
            .filter(|t| {
                dll_filter.is_none_or(|d| {
                    dll_matches_exact(&t.dll_path, d) || dll_matches_substr(&t.dll_path, d)
                })
            })
            .collect();
        let runnable: Vec<&TipEntry> = if explicit_abs.is_some() {
            all_name_matches.clone()
        } else {
            all_name_matches
                .iter()
                .copied()
                .filter(|t| !t.dll_path.is_empty())
                .collect()
        };
        let unique = dedup_by_clsid(runnable);
        return match unique.as_slice() {
            [only] => Ok(ResolvedTip {
                clsid: only.clsid,
                dll: explicit_abs.map(str::to_owned),
                description: Some(only.description.clone()),
            }),
            [] => {
                if !all_name_matches.is_empty() {
                    return Err(format!(
                        "TIP matching name '{query}' has no InprocServer32 registered for this host architecture"
                    ));
                }
                let available: Vec<&str> = dedup_by_clsid(
                    tips.iter().filter(|t| !t.dll_path.is_empty()).collect(),
                )
                .into_iter()
                .map(|t| t.description.as_str())
                .collect();
                Err(format!(
                    "no TIP found matching name '{query}'; available: {available:?}"
                ))
            }
            many => {
                let labels: Vec<String> = many
                    .iter()
                    .map(|t| format!("{} ({})", t.description, format_guid(t.clsid)))
                    .collect();
                Err(format!(
                    "multiple TIPs match name '{query}': {labels:?}; specify --tip-clsid"
                ))
            }
        };
    }

    if let Some(query) = dll {
        let tips = discover();
        if tips.is_empty() {
            return Err(
                "no TSF TIPs found in registry; pass --tip-clsid with an absolute --tip-dll for an unregistered TIP".into(),
            );
        }
        let exact = dedup_by_clsid(
            tips.iter()
                .filter(|t| dll_matches_exact(&t.dll_path, query))
                .collect(),
        );
        let candidates = if !exact.is_empty() {
            exact
        } else {
            dedup_by_clsid(
                tips.iter()
                    .filter(|t| dll_matches_substr(&t.dll_path, query))
                    .collect(),
            )
        };
        return match candidates.as_slice() {
            [only] => Ok(ResolvedTip {
                clsid: only.clsid,
                dll: is_absolute_windows_path(query).then(|| query.to_owned()),
                description: Some(only.description.clone()),
            }),
            [] => {
                let available: Vec<&str> = dedup_by_clsid(
                    tips.iter().filter(|t| !t.dll_path.is_empty()).collect(),
                )
                .into_iter()
                .map(|t| t.dll_path.as_str())
                .collect();
                Err(format!(
                    "no registered TIP found matching DLL '{query}'; available: {available:?} (pass --tip-clsid with an absolute --tip-dll for an unregistered TIP)"
                ))
            }
            many => {
                let labels: Vec<String> = many
                    .iter()
                    .map(|t| format!("{} ({})", t.dll_path, format_guid(t.clsid)))
                    .collect();
                Err(format!(
                    "multiple TIPs match DLL '{query}': {labels:?}; specify --tip-clsid"
                ))
            }
        };
    }

    Err("at least one of --tip-clsid, --tip-name, or --tip-dll is required for TSF".into())
}

#[cfg(not(test))]
mod win32 {
    use super::*;
    use crate::w::{self, mem};
    use std::ptr;

    const CTF_TIP_KEY: &str = r"SOFTWARE\Microsoft\CTF\TIP";
    const CLSID_KEY: &str = r"SOFTWARE\Classes\CLSID";
    const KEY_READ: u32 = 0x0002_0019;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const MAX_SUBKEYS: u32 = 16_384;

    #[cfg(winelib_target = "wow64")]
    const HKEY_CURRENT_USER: w::HKEY = winelib::wow64::Handle(0x8000_0001u32 as usize);
    #[cfg(not(winelib_target = "wow64"))]
    const HKEY_CURRENT_USER: w::HKEY = (0x8000_0001u32 as i32 as isize) as w::HKEY;

    #[cfg(winelib_target = "wow64")]
    const HKEY_LOCAL_MACHINE: w::HKEY = winelib::wow64::Handle(0x8000_0002u32 as usize);
    #[cfg(not(winelib_target = "wow64"))]
    const HKEY_LOCAL_MACHINE: w::HKEY = (0x8000_0002u32 as i32 as isize) as w::HKEY;

    #[cfg(winelib_target = "wow64")]
    type StoredHkey = winelib::Ptr32<w::HKEY__>;
    #[cfg(not(winelib_target = "wow64"))]
    type StoredHkey = w::HKEY;

    #[cfg(winelib_target = "wow64")]
    const fn null_stored_hkey() -> StoredHkey {
        winelib::Ptr32::null()
    }
    #[cfg(not(winelib_target = "wow64"))]
    fn null_stored_hkey() -> StoredHkey {
        ptr::null_mut()
    }

    #[cfg(winelib_target = "wow64")]
    fn unpack_hkey(raw: StoredHkey) -> w::HKEY {
        winelib::wow64::Handle(raw.addr() as usize)
    }
    #[cfg(not(winelib_target = "wow64"))]
    fn unpack_hkey(raw: StoredHkey) -> w::HKEY {
        raw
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

#[cfg(test)]
mod tests {
    use super::*;

    const SOGOU: u128 = 0xe7ea138e_69f8_11d7_a6ea_00065b844310;
    const WETYPE: u128 = 0x86598fb9_66a2_463e_b9c2_aeb906d477ad;
    const GOOGLE: u128 = 0xd5a86fd5_5308_47ea_ad16_9c4eb160ec3c;

    fn sample_tips() -> Vec<TipEntry> {
        vec![
            TipEntry {
                clsid: SOGOU,
                description: "搜狗拼音输入法".into(),
                dll_path: r"C:\windows\system32\SogouTSF.ime".into(),
            },
            TipEntry {
                clsid: SOGOU,
                description: "搜狗拼音输入法 (Second Profile)".into(),
                dll_path: r"C:\windows\system32\SogouTSF.ime".into(),
            },
            TipEntry {
                clsid: WETYPE,
                description: "WeType".into(),
                dll_path: r"C:\windows\system32\wetype_tip.dll".into(),
            },
            TipEntry {
                clsid: GOOGLE,
                description: "Google Japanese Input".into(),
                dll_path: r"C:\Program Files (x86)\Google\Google Japanese Input\GoogleIMEJaTIP64.dll"
                    .into(),
            },
        ]
    }

    #[test]
    fn resolves_direct_clsid_without_scanning_registry() {
        let resolved = resolve_from_tips(
            Some("{E7EA138E-69F8-11D7-A6EA-00065B844310}"),
            None,
            None,
            || panic!("should not scan registry"),
        )
        .unwrap();
        assert_eq!(resolved.clsid, SOGOU);
        assert_eq!(resolved.dll, None);

        let with_abs = resolve_from_tips(
            Some("e7ea138e-69f8-11d7-a6ea-00065b844310"),
            None,
            Some(r"C:\windows\system32\SogouTSF.ime"),
            || panic!("should not scan registry"),
        )
        .unwrap();
        assert_eq!(with_abs.clsid, SOGOU);
        assert_eq!(
            with_abs.dll.as_deref(),
            Some(r"C:\windows\system32\SogouTSF.ime")
        );
        assert_eq!(parse_guid("{E7EA138E-69F8-11D7-A6EA-00065B844310}"), Some(SOGOU));
        assert_eq!(parse_guid("{00000000-0000-0000-0000-000000000000}"), None);
        assert!(looks_like_tip_dll(r"C:\windows\system32\SogouTSF.ime"));
        assert!(!looks_like_tip_dll(r"C:\windows\system32\ole32.dll"));
    }

    #[test]
    fn rejects_clsid_combined_with_name_or_unregistered_basename() {
        assert!(resolve_from_tips(
            Some("{E7EA138E-69F8-11D7-A6EA-00065B844310}"),
            Some("Sogou"),
            None,
            sample_tips,
        )
        .is_err());

        let matched = resolve_from_tips(
            Some("{E7EA138E-69F8-11D7-A6EA-00065B844310}"),
            None,
            Some("SogouTSF.ime"),
            sample_tips,
        )
        .unwrap();
        assert_eq!(matched.clsid, SOGOU);
        assert_eq!(matched.dll, None);

        assert!(resolve_from_tips(
            Some("{E7EA138E-69F8-11D7-A6EA-00065B844310}"),
            None,
            Some("other.dll"),
            sample_tips,
        )
        .is_err());
    }

    #[test]
    fn resolves_by_name_including_cjk_and_deduplicates_profiles() {
        let sogou = resolve_from_tips(None, Some("搜狗"), None, sample_tips).unwrap();
        assert_eq!(sogou.clsid, SOGOU);
        assert_eq!(sogou.dll, None);

        let ja = resolve_from_tips(None, Some("google japanese"), None, sample_tips).unwrap();
        assert_eq!(ja.clsid, GOOGLE);
        assert_eq!(ja.dll, None);

        let err = resolve_from_tips(None, Some("missing"), None, sample_tips).unwrap_err();
        assert!(err.contains("no TIP found"));
    }

    #[test]
    fn name_lookup_rejects_ambiguity_and_cross_arch_stub() {
        let tips = vec![
            TipEntry {
                clsid: SOGOU,
                description: "Chinese Input A".into(),
                dll_path: r"C:\windows\system32\a.dll".into(),
            },
            TipEntry {
                clsid: WETYPE,
                description: "Chinese Input B".into(),
                dll_path: r"C:\windows\system32\b.dll".into(),
            },
            TipEntry {
                clsid: GOOGLE,
                description: "Other Arch Only".into(),
                dll_path: String::new(),
            },
        ];
        assert!(resolve_from_tips(None, Some("Chinese Input"), None, || tips.clone())
            .unwrap_err()
            .contains("multiple TIPs"));
        assert!(resolve_from_tips(None, Some("Other Arch"), None, || tips)
            .unwrap_err()
            .contains("host architecture"));
    }

    #[test]
    fn resolves_by_dll_basename_and_prefers_exact_basename() {
        let tips = vec![
            TipEntry {
                clsid: SOGOU,
                description: "Sogou".into(),
                dll_path: r"C:\windows\system32\SogouTSF.ime".into(),
            },
            TipEntry {
                clsid: WETYPE,
                description: "Sogou Helper".into(),
                dll_path: r"C:\windows\system32\SogouTSF.ime.extra.dll".into(),
            },
        ];
        let by_base = resolve_from_tips(None, None, Some("sogoutsf.ime"), || tips.clone()).unwrap();
        assert_eq!(by_base.clsid, SOGOU);
        assert_eq!(by_base.dll, None);

        let by_abs = resolve_from_tips(
            None,
            None,
            Some(r"C:\windows\system32\SogouTSF.ime"),
            || tips.clone(),
        )
        .unwrap();
        assert_eq!(by_abs.clsid, SOGOU);
        assert_eq!(
            by_abs.dll.as_deref(),
            Some(r"C:\windows\system32\SogouTSF.ime")
        );

        assert!(resolve_from_tips(None, None, Some("unknown.dll"), || tips).is_err());
        assert!(resolve_from_tips(None, None, None, sample_tips).is_err());
    }
}
