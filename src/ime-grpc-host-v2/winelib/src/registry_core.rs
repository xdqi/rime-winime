//! Pure-Rust TIP registry core shared by the pre-Wine offline scanner and the
//! post-Wine live lookup in `tsf/registry.rs`.
//!
//! This module has no Win32 or Tokio dependency. It owns the matching rules
//! (`resolve_from_tips`) used on both sides and the offline Wine `.reg`
//! scanner (`scan_offline_tip_views`, `detect_tip_views`) used before Wine
//! starts, so both sides resolve the same registry to the same TIPs.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

/// CLSID of the WeType text service, kept for callers that special-case it.
#[cfg_attr(test, allow(dead_code))]
pub(crate) const WETYPE: u128 = 0x86598fb9_66a2_463e_b9c2_aeb906d477ad;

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

/// Trim surrounding whitespace and quotes, then require an ASCII drive letter
/// followed by `:\` or `:/`, no NUL byte and no `..` path segment.
pub(crate) fn is_absolute_windows_path(s: &str) -> bool {
    if s.contains('\0') {
        return false;
    }
    let s = s.trim().trim_matches('"');
    let bytes = s.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return false;
    }
    !s[3..]
        .replace('/', "\\")
        .split('\\')
        .any(|part| part == "..")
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
                let available: Vec<&str> =
                    dedup_by_clsid(tips.iter().filter(|t| !t.dll_path.is_empty()).collect())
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
                let available: Vec<&str> =
                    dedup_by_clsid(tips.iter().filter(|t| !t.dll_path.is_empty()).collect())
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

/// Offline registry snapshot split into the 64-bit view and the 32-bit
/// WoW64 view. Entries without an `InprocServer32` default value are
/// omitted because the host cannot load them.
#[derive(Debug, Clone, Default)]
pub(crate) struct OfflineTipViews {
    pub win64: Vec<TipEntry>,
    pub win32: Vec<TipEntry>,
}

/// Which registry views contain a TIP matching the offline query.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ViewHits {
    pub win64: bool,
    pub win32: bool,
}

/// Read `<prefix>/system.reg` (HKLM) and `<prefix>/user.reg` (HKCU) as
/// separate hives and merge them with HKLM taking precedence over HKCU,
/// matching live lookup in `tsf/registry.rs` without allowing cross-hive
/// deletions from `user.reg` to remove `system.reg` entries.
pub(crate) fn scan_offline_tip_views(prefix: &Path) -> OfflineTipViews {
    let mut hklm = RegStore::parse_file(&prefix.join("system.reg"));
    let hkcu = RegStore::parse_file(&prefix.join("user.reg"));
    hklm.merge_fallback(hkcu);
    hklm.build_views()
}

/// Decide which registry views hold a TIP matching the offline query.
///
/// `clsid` and `name` are mutually exclusive. A `dll` filter is applied when
/// it is not an absolute path; absolute DLL paths are probed by the launcher
/// directly and are ignored here.
pub(crate) fn detect_tip_views(
    views: &OfflineTipViews,
    clsid: Option<&str>,
    name: Option<&str>,
    dll: Option<&str>,
) -> Result<ViewHits, String> {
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
    if clsid.is_some() && name.is_some() {
        return Err("specify either --tip-clsid or --tip-name, not both".into());
    }
    let relative_dll = dll.filter(|d| !is_absolute_windows_path(d));

    if clsid.is_none() && name.is_none() {
        let Some(query) = dll else {
            return Err(
                "at least one of --tip-clsid, --tip-name, or --tip-dll is required for TSF".into(),
            );
        };
        let exact = ViewHits {
            win64: views
                .win64
                .iter()
                .any(|entry| dll_matches_exact(&entry.dll_path, query)),
            win32: views
                .win32
                .iter()
                .any(|entry| dll_matches_exact(&entry.dll_path, query)),
        };
        if exact.win64 || exact.win32 {
            return Ok(exact);
        }
        return Ok(ViewHits {
            win64: views
                .win64
                .iter()
                .any(|entry| dll_matches_substr(&entry.dll_path, query)),
            win32: views
                .win32
                .iter()
                .any(|entry| dll_matches_substr(&entry.dll_path, query)),
        });
    }

    fn view_matches(
        entries: &[TipEntry],
        clsid: Option<&str>,
        name: Option<&str>,
        relative_dll: Option<&str>,
    ) -> Result<bool, String> {
        let dll_ok = |entry: &TipEntry, filter: &str| {
            dll_matches_exact(&entry.dll_path, filter)
                || dll_matches_substr(&entry.dll_path, filter)
        };
        if let Some(raw) = clsid {
            let parsed = parse_guid(raw).ok_or_else(|| "invalid TIP CLSID".to_owned())?;
            return Ok(entries.iter().any(|entry| {
                entry.clsid == parsed && relative_dll.is_none_or(|filter| dll_ok(entry, filter))
            }));
        }
        if let Some(query) = name {
            let q_low = query.to_lowercase();
            return Ok(entries.iter().any(|entry| {
                entry.description.to_lowercase().contains(&q_low)
                    && relative_dll.is_none_or(|filter| dll_ok(entry, filter))
            }));
        }
        Err("at least one of --tip-clsid, --tip-name, or --tip-dll is required for TSF".into())
    }
    let win64 = view_matches(&views.win64, clsid, name, relative_dll)?;
    let win32 = view_matches(&views.win32, clsid, name, relative_dll)?;
    Ok(ViewHits { win64, win32 })
}

// ---------------------------------------------------------------------------
// Wine .reg parsing
// ---------------------------------------------------------------------------

/// Merged registry content. Keys are lower-cased path components and values
/// are keyed by lower-cased value name (`@` for the default value).
#[derive(Default)]
struct RegStore {
    keys: BTreeMap<Vec<String>, BTreeMap<String, String>>,
    /// Key of the most recent non-deleted `[section]` header; it receives the
    /// following value lines.
    pending_key: Option<Vec<String>>,
}

/// Expand common Windows environment variables. `wow64` selects the values a
/// 32-bit process observes under WoW64.
pub(crate) fn expand_windows_env(value: &str, wow64: bool) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('%') {
        let Some(end_rel) = rest[start + 1..].find('%') else {
            break;
        };
        let end = start + 1 + end_rel;
        let name = &rest[start + 1..end];
        let replacement = match name.to_ascii_lowercase().as_str() {
            "systemroot" | "windir" => Some("C:\\Windows"),
            "systemdrive" => Some("C:"),
            "programfiles" if wow64 => Some("C:\\Program Files (x86)"),
            "programfiles" => Some("C:\\Program Files"),
            "programfiles(x86)" => Some("C:\\Program Files (x86)"),
            "commonprogramfiles" if wow64 => Some("C:\\Program Files (x86)\\Common Files"),
            "commonprogramfiles" => Some("C:\\Program Files\\Common Files"),
            "commonprogramfiles(x86)" => Some("C:\\Program Files (x86)\\Common Files"),
            _ => None,
        };
        if let Some(replacement) = replacement {
            out.push_str(&rest[..start]);
            out.push_str(replacement);
            rest = &rest[end + 1..];
        } else {
            out.push_str(&rest[..=start]);
            rest = &rest[start + 1..];
        }
    }
    out.push_str(rest);
    out
}

enum RegValue {
    Unset,
    Deleted,
    Str(String),
}

fn is_hex_digit(c: char) -> bool {
    c.is_ascii_hexdigit()
}

/// Decode the escapes Wine writes to `.reg` files. `\xXXXX` holds a UTF-16
/// code unit; surrogate pairs combine into one character.
fn unescape_reg_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch != '\\' || i + 1 >= chars.len() {
            out.push(ch);
            i += 1;
            continue;
        }
        let nxt = chars[i + 1];
        let simple = match nxt {
            '\\' | '"' => Some(nxt),
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            'a' => Some('\x07'),
            'b' => Some('\x08'),
            'e' => Some('\x1b'),
            'f' => Some('\x0c'),
            'v' => Some('\x0b'),
            _ => None,
        };
        if let Some(simple) = simple {
            out.push(simple);
            i += 2;
            continue;
        }
        if matches!(nxt, 'x' | 'X') {
            let mut j = i + 2;
            while j < chars.len() && j < i + 6 && is_hex_digit(chars[j]) {
                j += 1;
            }
            if j > i + 2 {
                let code = u32::from_str_radix(&chars[i + 2..j].iter().collect::<String>(), 16)
                    .unwrap_or(0xfffd);
                i = j;
                let mut code = code;
                if (0xd800..=0xdbff).contains(&code)
                    && i + 2 < chars.len()
                    && chars[i] == '\\'
                    && matches!(chars[i + 1], 'x' | 'X')
                {
                    let mut k = i + 2;
                    while k < chars.len() && k < i + 6 && is_hex_digit(chars[k]) {
                        k += 1;
                    }
                    if k > i + 2 {
                        let low =
                            u32::from_str_radix(&chars[i + 2..k].iter().collect::<String>(), 16)
                                .unwrap_or(0);
                        if (0xdc00..=0xdfff).contains(&low) {
                            code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                            i = k;
                        }
                    }
                }
                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn hex_bytes(body: &str) -> Vec<u8> {
    body.split(',')
        .filter_map(|tok| u8::from_str_radix(tok.trim(), 16).ok())
        .collect()
}

/// Decode UTF-16LE `hex(2):` bytes into a string, dropping trailing NUL units.
fn utf16_hex_string(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let mut end = units.len();
    while end > 0 && units[end - 1] == 0 {
        end -= 1;
    }
    if end == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&units[..end]))
}

fn parse_reg_value(rhs: &str, wow64: bool) -> RegValue {
    if rhs == "-" {
        return RegValue::Deleted;
    }
    if let Some(body) = rhs
        .strip_prefix("str(2):\"")
        .and_then(|b| b.strip_suffix('"'))
    {
        return RegValue::Str(expand_windows_env(&unescape_reg_string(body), wow64));
    }
    if let Some(body) = rhs.strip_prefix('"').and_then(|b| b.strip_suffix('"')) {
        return RegValue::Str(unescape_reg_string(body));
    }
    if let Some(body) = rhs.strip_prefix("hex(2):") {
        return match utf16_hex_string(&hex_bytes(body)) {
            Some(text) => RegValue::Str(expand_windows_env(&text, wow64)),
            None => RegValue::Deleted,
        };
    }
    RegValue::Unset
}

/// Split `"Name"=value` or `@=value` into the lower-cased value name and the
/// raw right-hand side.
fn split_value_line(stripped: &str) -> Option<(String, &str)> {
    if let Some(rhs) = stripped.strip_prefix("@=") {
        return Some(("@".into(), rhs));
    }
    if !stripped.starts_with('"') {
        return None;
    }
    let mut chars = stripped.char_indices();
    chars.next()?; // opening quote
    let mut name = String::new();
    let mut end = 0usize;
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '"' => {
                end = idx + 1;
                break;
            }
            '\\' => {
                if let Some((_, esc)) = chars.next() {
                    name.push(esc);
                }
            }
            _ => name.push(ch),
        }
    }
    let rhs = stripped.get(end..)?.strip_prefix('=')?;
    Some((name.trim().to_lowercase(), rhs))
}

/// Fold lines ending in an odd number of backslashes into one logical line,
/// as Wine does for multi-line `hex` values. Comments (`;`), directives (`#`),
/// and section headers (`[`) never initiate line continuations.
fn joined_lines(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut pending = false;
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        let non_continuing = !pending
            && matches!(
                line.trim_start().as_bytes().first(),
                Some(b';' | b'#' | b'[')
            );
        let trailing = line.len() - line.trim_end_matches('\\').len();
        let continued = !non_continuing && trailing % 2 == 1;
        let piece = if continued {
            &line[..line.len() - 1]
        } else {
            line
        };
        if pending {
            if let Some(last) = out.last_mut() {
                last.push_str(piece.trim_start());
            }
        } else {
            out.push(piece.to_owned());
        }
        pending = continued;
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum View {
    Win64,
    Wow64,
}

/// Classify a key path into one of the shapes this scanner consumes.
#[derive(Clone)]
enum KeyKind {
    ClsidDesc(View, u128),
    Inproc(View, u128),
    CtfTip(u128),
    CtfProfile(u128, String, u128),
}

fn split_key_name(raw: &str) -> Vec<String> {
    // Wine doubles each backslash in key names; tolerate single ones too.
    let separator = if raw.contains("\\\\") { "\\\\" } else { "\\" };
    raw.trim()
        .split(separator)
        .map(|part| part.trim().to_lowercase())
        .filter(|part| !part.is_empty())
        .collect()
}

/// `system.reg` (HKLM) and `user.reg` (HKCU) are parsed as separate hives and
/// merged with HKLM taking precedence over HKCU before this classification runs.
fn classify_key(parts: &[String]) -> Option<KeyKind> {
    if parts.first().map(String::as_str) != Some("software") {
        return None;
    }
    let at = |index: usize, name: &str| parts.get(index).map(String::as_str) == Some(name);
    if at(1, "classes") || (at(1, "wow6432node") && at(2, "classes")) {
        // Software\[Wow6432Node\]Classes\[Wow6432Node\]CLSID\{CLSID}[\InprocServer32]
        let mut view = if at(1, "wow6432node") {
            View::Wow64
        } else {
            View::Win64
        };
        let mut rest = if at(1, "wow6432node") {
            &parts[3..]
        } else {
            &parts[2..]
        };
        if rest.first().map(String::as_str) == Some("wow6432node") {
            view = View::Wow64;
            rest = &rest[1..];
        }
        if rest.first().map(String::as_str) != Some("clsid") {
            return None;
        }
        rest = &rest[1..];
        let clsid = parse_guid(rest.first()?)?;
        return match rest.len() {
            1 => Some(KeyKind::ClsidDesc(view, clsid)),
            2 if rest[1] == "inprocserver32" => Some(KeyKind::Inproc(view, clsid)),
            _ => None,
        };
    }
    // Software\[Wow6432Node\]Microsoft\CTF\TIP\{CLSID}[\LanguageProfile\LANG\{PROFILE}]
    let rest: &[String] = if at(1, "wow6432node") && at(2, "microsoft") {
        &parts[2..]
    } else if at(1, "microsoft") {
        &parts[1..]
    } else {
        return None;
    };
    if rest.len() < 4 || rest[1] != "ctf" || rest[2] != "tip" {
        return None;
    }
    let clsid = parse_guid(&rest[3])?;
    if rest.len() == 7 && rest[4] == "languageprofile" {
        if let Some(profile) = parse_guid(&rest[6]) {
            return Some(KeyKind::CtfProfile(clsid, rest[5].clone(), profile));
        }
    }
    Some(KeyKind::CtfTip(clsid))
}

impl RegStore {
    fn parse_file(path: &Path) -> Self {
        let mut store = Self::default();
        let Ok(bytes) = std::fs::read(path) else {
            return store;
        };
        let text = String::from_utf8_lossy(&bytes);
        for line in joined_lines(&text) {
            store.line(&line);
        }
        store.pending_key = None;
        store
    }

    /// Merge keys and values from a lower-precedence hive (`user.reg` / HKCU)
    /// into this hive (`system.reg` / HKLM) without overwriting existing keys
    /// or values.
    fn merge_fallback(&mut self, fallback: Self) {
        for (path, values) in fallback.keys {
            let entry = self.keys.entry(path).or_default();
            for (name, val) in values {
                entry.entry(name).or_insert(val);
            }
        }
    }

    fn line(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            let Some(close) = trimmed.find(']') else {
                return;
            };
            self.section(&trimmed[1..close]);
            return;
        }
        let Some(parts) = self.pending_key.clone() else {
            return;
        };
        let Some((value_name, rhs)) = split_value_line(trimmed) else {
            return;
        };
        let Some(values) = self.keys.get_mut(&parts) else {
            return;
        };
        let wow64 = matches!(classify_key(&parts), Some(KeyKind::Inproc(View::Wow64, _)));
        match parse_reg_value(rhs, wow64) {
            RegValue::Unset => {}
            RegValue::Deleted => {
                values.remove(&value_name);
            }
            RegValue::Str(text) => {
                values.insert(value_name, text);
            }
        }
    }

    fn section(&mut self, name: &str) {
        let (delete, name) = match name.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, name),
        };
        let parts = split_key_name(name);
        self.pending_key = None;
        if parts.is_empty() {
            return;
        }
        if delete {
            // A deleted key removes its values and every subkey.
            self.keys.retain(|path, _| !path.starts_with(&parts));
            self.pending_key = None;
            return;
        }
        self.keys.entry(parts.clone()).or_default();
        self.pending_key = Some(parts);
    }

    fn build_views(&self) -> OfflineTipViews {
        let mut inproc: BTreeMap<(View, u128), String> = BTreeMap::new();
        let mut clsid_desc: BTreeMap<(View, u128), String> = BTreeMap::new();
        let mut ctf_clsids: BTreeSet<u128> = BTreeSet::new();
        let mut ctf_profiles: BTreeMap<(u128, String, u128), String> = BTreeMap::new();
        for (path, values) in &self.keys {
            match classify_key(path) {
                Some(KeyKind::ClsidDesc(view, clsid)) => {
                    if let Some(desc) = values.get("@").filter(|d| !d.trim().is_empty()) {
                        clsid_desc.insert((view, clsid), desc.trim().to_owned());
                    }
                }
                Some(KeyKind::Inproc(view, clsid)) => {
                    if let Some(dll) = values.get("@").filter(|d| !d.trim().is_empty()) {
                        inproc.insert((view, clsid), dll.trim().to_owned());
                    }
                }
                Some(KeyKind::CtfTip(clsid)) => {
                    ctf_clsids.insert(clsid);
                }
                Some(KeyKind::CtfProfile(clsid, lang, profile)) => {
                    ctf_clsids.insert(clsid);
                    if let Some(desc) = values.get("description").filter(|d| !d.trim().is_empty()) {
                        ctf_profiles.insert((clsid, lang, profile), desc.trim().to_owned());
                    }
                }
                None => {}
            }
        }
        let build = |view: View| {
            let mut entries = Vec::new();
            let mut seen = HashSet::new();
            for clsid in &ctf_clsids {
                seen.insert(*clsid);
                // Omit CTF entries without an InprocServer32 in this view.
                let Some(dll) = inproc.get(&(view, *clsid)) else {
                    continue;
                };
                let fallback = clsid_desc
                    .get(&(view, *clsid))
                    .cloned()
                    .unwrap_or_else(|| format_guid(*clsid));
                let profiles: Vec<&String> = ctf_profiles
                    .iter()
                    .filter(|((c, _, _), _)| *c == *clsid)
                    .map(|(_, desc)| desc)
                    .collect();
                if profiles.is_empty() {
                    entries.push(TipEntry {
                        clsid: *clsid,
                        description: fallback,
                        dll_path: dll.clone(),
                    });
                } else {
                    for desc in profiles {
                        entries.push(TipEntry {
                            clsid: *clsid,
                            description: desc.clone(),
                            dll_path: dll.clone(),
                        });
                    }
                }
            }
            // Fallback scan for TIPs registered under Classes\CLSID only
            // (e.g., WeType or Google Japanese Input under Wine).
            for ((entry_view, clsid), dll) in &inproc {
                if *entry_view != view || seen.contains(clsid) || !looks_like_tip_dll(dll) {
                    continue;
                }
                seen.insert(*clsid);
                entries.push(TipEntry {
                    clsid: *clsid,
                    description: clsid_desc
                        .get(&(view, *clsid))
                        .cloned()
                        .unwrap_or_else(|| format_guid(*clsid)),
                    dll_path: dll.clone(),
                });
            }
            entries
        };
        OfflineTipViews {
            win64: build(View::Win64),
            win32: build(View::Wow64),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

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
                dll_path:
                    r"C:\Program Files (x86)\Google\Google Japanese Input\GoogleIMEJaTIP64.dll"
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
        assert_eq!(
            parse_guid("{E7EA138E-69F8-11D7-A6EA-00065B844310}"),
            Some(SOGOU)
        );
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
        assert!(
            resolve_from_tips(None, Some("Chinese Input"), None, || tips.clone())
                .unwrap_err()
                .contains("multiple TIPs")
        );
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

    #[test]
    fn path_and_guid_helpers() {
        assert!(is_absolute_windows_path(r"C:\Windows\system32\SogouPY.ime"));
        assert!(is_absolute_windows_path("C:/Windows/system32/SogouPY.ime"));
        assert!(is_absolute_windows_path(r#"  "C:\Windows\x.ime"  "#));
        assert!(!is_absolute_windows_path(r"C:\Windows\..\x.ime"));
        assert!(!is_absolute_windows_path("C:\\Windows\0x.ime"));
        assert!(!is_absolute_windows_path(r"\Windows\x.ime"));
        assert!(!is_absolute_windows_path("C:Windows"));
        assert!(!is_absolute_windows_path(""));
        assert_eq!(format_guid(SOGOU), "{E7EA138E-69F8-11D7-A6EA-00065B844310}");
        assert_eq!(file_name(r#" "C:\a\b\X.ime" "#), Some("X.ime"));
        assert_eq!(file_name(""), None);
        assert_eq!(expand_windows_env("%WINDIR%\\x", false), r"C:\Windows\x");
        assert_eq!(
            expand_windows_env("%ProgramFiles%\\%TEMP%", true),
            r"C:\Program Files (x86)\%TEMP%"
        );
        assert_eq!(
            expand_windows_env(r"%CommonProgramFiles(x86)%\x", false),
            r"C:\Program Files (x86)\Common Files\x"
        );
        assert_eq!(expand_windows_env("100% done", false), "100% done");
        assert_eq!(
            unescape_reg_string(r#"a\\b\"c\n\r\t\a\b\e\f\v"#),
            "a\\b\"c\n\r\t\x07\x08\x1b\x0c\x0b"
        );
        assert_eq!(unescape_reg_string(r"\x41\X42"), "AB");
        assert_eq!(unescape_reg_string("\\xD83D\\xDE00!"), "\u{1F600}!");
        assert_eq!(unescape_reg_string("x\\"), "x\\");
    }

    // Offline .reg scanner -------------------------------------------------

    static TEMP_SEQ: AtomicU32 = AtomicU32::new(0);

    struct TempPrefix {
        path: PathBuf,
    }

    impl TempPrefix {
        fn new(tag: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "registry_core_{tag}_{}_{}",
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.path.join(name), text).unwrap();
        }

        fn scan(&self) -> OfflineTipViews {
            scan_offline_tip_views(&self.path)
        }
    }

    impl Drop for TempPrefix {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    const HEADER: &str = "WINE REGISTRY Version 2\n";
    const SOGOU_GUID: &str = "{e7ea138e-69f8-11d7-a6ea-00065b844310}";
    const SOGOU_GUID_UPPER: &str = "{E7EA138E-69F8-11D7-A6EA-00065B844310}";
    const WETYPE_GUID: &str = "{86598FB9-66A2-463E-B9C2-AEB906D477AD}";
    const LEGACY_GUID: &str = "{11111111-2222-3333-4444-555555555555}";
    const DUAL_GUID: &str = "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}";
    const JA_GUID: &str = "{01234567-89AB-CDEF-0123-456789ABCDEF}";
    const CJK_DESC: &str = r#""\x641c\x72d7\x62fc\x97f3\x8f93\x5165\x6cd5""#;
    const ONLY_WIN64: ViewHits = ViewHits {
        win64: true,
        win32: false,
    };
    const ONLY_WIN32: ViewHits = ViewHits {
        win64: false,
        win32: true,
    };

    fn dlls(entries: &[TipEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.dll_path.as_str()).collect()
    }

    fn descriptions(entries: &[TipEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.description.as_str()).collect()
    }

    fn hits(
        prefix: &TempPrefix,
        clsid: Option<&str>,
        name: Option<&str>,
        dll: Option<&str>,
    ) -> ViewHits {
        detect_tip_views(&prefix.scan(), clsid, name, dll).unwrap()
    }

    fn reg(parts: &[&str]) -> String {
        parts.concat()
    }

    fn inproc(view32: bool, clsid: &str, value: &str) -> String {
        let node = if view32 { "Wow6432Node\\\\" } else { "" };
        format!("[Software\\\\Classes\\\\{node}CLSID\\\\{clsid}\\\\InProcServer32] 1\n@={value}\n")
    }

    fn desc(clsid: &str, value: &str) -> String {
        format!("[Software\\\\Classes\\\\CLSID\\\\{clsid}] 1\n@={value}\n")
    }

    fn profile(clsid: &str, lang: &str, prof: &str, description: &str) -> String {
        format!(
            "[Software\\\\Microsoft\\\\CTF\\\\TIP\\\\{clsid}\\\\LanguageProfile\\\\{lang}\\\\{prof}] 1\n\
             \"Description\"=\"{description}\"\n"
        )
    }

    #[test]
    fn offline_scans_without_registry_files() {
        let prefix = TempPrefix::new("empty");
        let views = prefix.scan();
        assert!(views.win64.is_empty() && views.win32.is_empty());
        assert_eq!(hits(&prefix, None, Some("x"), None), ViewHits::default());
        prefix.write("system.reg", HEADER);
        prefix.write(
            "user.reg",
            r#";; comment
"#,
        );
        assert!(prefix.scan().win64.is_empty());
    }
    #[test]
    fn offline_decodes_cjk_and_expand_sz_per_view() {
        let prefix = TempPrefix::new("cjk");
        prefix.write(
            "system.reg",
            &reg(&[
                HEADER,
                desc(SOGOU_GUID_UPPER, CJK_DESC).as_str(),
                inproc(false, SOGOU_GUID_UPPER, "\"C:\\\\windows\\\\system32\\\\SogouTSF.ime\"").as_str(),
                profile(LEGACY_GUID, "0x00000804", "{22222222-3333-4444-5555-666666666666}", "Legacy 32-bit Input").as_str(),
                "[Software\\\\Microsoft\\\\CTF\\\\TIP\\\\{11111111-2222-3333-4444-555555555555}] 1\n",
                inproc(true, LEGACY_GUID, "str(2):\"%SystemRoot%\\\\syswow64\\\\LegacyTip.ime\"").as_str(),
                "[Software\\\\Classes\\\\Wow6432Node\\\\CLSID\\\\{11111111-2222-3333-4444-555555555555}] 1\n",
                "\"Description\"=\"Ignored non-default value\"\n",
            ]),
        );
        let views = prefix.scan();
        assert_eq!(dlls(&views.win64), [r"C:\windows\system32\SogouTSF.ime"]);
        assert_eq!(views.win64[0].description, "搜狗拼音输入法");
        assert_eq!(views.win64[0].clsid, SOGOU);
        assert_eq!(dlls(&views.win32), [r"C:\Windows\syswow64\LegacyTip.ime"]);
        assert_eq!(views.win32[0].description, "Legacy 32-bit Input");
        assert_eq!(views.win32[0].clsid, parse_guid(LEGACY_GUID).unwrap());

        assert_eq!(hits(&prefix, None, Some("搜狗"), None), ONLY_WIN64);
        assert_eq!(hits(&prefix, None, Some("LEGACY 32-BIT"), None), ONLY_WIN32);
        assert_eq!(
            hits(&prefix, None, Some("搜狗"), Some("SogouTSF.ime")),
            ONLY_WIN64
        );
        assert_eq!(
            hits(&prefix, None, Some("搜狗"), Some("legacytip.ime")),
            ViewHits::default()
        );
        assert_eq!(
            hits(&prefix, None, Some("搜狗"), Some(r"C:\abs\SogouTSF.ime")),
            ONLY_WIN64
        );
        assert_eq!(hits(&prefix, None, None, Some("legacytip.ime")), ONLY_WIN32);
        assert_eq!(
            hits(
                &prefix,
                None,
                None,
                Some(r"C:\Windows\System32\SogouTSF.ime")
            ),
            ONLY_WIN64
        );
        assert_eq!(hits(&prefix, Some(LEGACY_GUID), None, None), ONLY_WIN32);
        assert_eq!(
            hits(&prefix, Some(LEGACY_GUID), None, Some("legacytip.ime")),
            ONLY_WIN32
        );
        assert_eq!(
            hits(&prefix, Some(LEGACY_GUID), None, Some("other.ime")),
            ViewHits::default()
        );
        assert_eq!(
            hits(&prefix, Some(SOGOU_GUID), None, Some(r"C:\abs\path.ime")),
            ONLY_WIN64
        );
        assert_eq!(
            hits(&prefix, None, None, Some("missing.ime")),
            ViewHits::default()
        );
        assert_eq!(
            detect_tip_views(&views, None, Some(""), None).unwrap_err(),
            "at least one of --tip-clsid, --tip-name, or --tip-dll is required for TSF"
        );
        assert!(detect_tip_views(&views, Some(LEGACY_GUID), Some("x"), None).is_err());
        assert_eq!(
            detect_tip_views(&views, Some("not-a-guid"), None, None).unwrap_err(),
            "invalid TIP CLSID"
        );
    }

    #[test]
    fn offline_hklm_wins_over_hkcu_and_intra_file_deletions_apply() {
        let prefix = TempPrefix::new("override");
        prefix.write(
            "system.reg",
            &reg(&[
                HEADER,
                desc(SOGOU_GUID, CJK_DESC).as_str(),
                inproc(
                    false,
                    SOGOU_GUID,
                    "\"C:\\\\windows\\\\system32\\\\SogouTSF.ime\"",
                )
                .as_str(),
                inproc(
                    false,
                    DUAL_GUID,
                    "\"C:\\\\windows\\\\system32\\\\tip64.dll\"",
                )
                .as_str(),
                inproc(
                    true,
                    DUAL_GUID,
                    "\"C:\\\\windows\\\\syswow64\\\\tip32.dll\"",
                )
                .as_str(),
                desc(JA_GUID, "\"Google Japanese Input\"").as_str(),
                inproc(
                    false,
                    JA_GUID,
                    "\"C:\\\\Program Files\\\\Google\\\\GoogleIMEJaTIP64.dll\"",
                )
                .as_str(),
            ]),
        );
        let base = prefix.scan();
        let mut base_sorted = dlls(&base.win64);
        base_sorted.sort_unstable();
        assert_eq!(
            base_sorted,
            [
                r"C:\Program Files\Google\GoogleIMEJaTIP64.dll",
                r"C:\windows\system32\SogouTSF.ime",
                r"C:\windows\system32\tip64.dll"
            ]
        );
        let google = base
            .win64
            .iter()
            .find(|e| e.clsid == parse_guid(JA_GUID).unwrap())
            .unwrap();
        assert_eq!(google.description, "Google Japanese Input");
        assert_eq!(dlls(&base.win32), [r"C:\windows\syswow64\tip32.dll"]);
        assert_eq!(
            hits(&prefix, Some(DUAL_GUID), None, None),
            ViewHits {
                win64: true,
                win32: true
            }
        );

        // HKCU (user.reg) cannot delete or override HKLM (system.reg) entries,
        // matching live tsf/registry.rs, while HKCU-only TIPs are discovered.
        prefix.write(
            "user.reg",
            &reg(&[
                HEADER,
                inproc(false, DUAL_GUID, "\"D:\\\\Other\\\\tip64b.dll\"").as_str(),
                format!("[-Software\\\\Classes\\\\Wow6432Node\\\\CLSID\\\\{DUAL_GUID}]\n").as_str(),
                format!("[Software\\\\Classes\\\\CLSID\\\\{SOGOU_GUID}]\n@=-\n").as_str(),
                format!("[Software\\\\Classes\\\\CLSID\\\\{JA_GUID}\\\\InProcServer32]\n@=-\n")
                    .as_str(),
                inproc(
                    true,
                    WETYPE_GUID,
                    "str(2):\"%ProgramFiles%\\\\Vendor\\\\hkcu_tip.dll\"",
                )
                .as_str(),
            ]),
        );
        let merged = prefix.scan();
        let mut merged_win64 = dlls(&merged.win64);
        merged_win64.sort_unstable();
        assert_eq!(
            merged_win64,
            [
                r"C:\Program Files\Google\GoogleIMEJaTIP64.dll",
                r"C:\windows\system32\SogouTSF.ime",
                r"C:\windows\system32\tip64.dll"
            ]
        );
        let sogou = merged.win64.iter().find(|e| e.clsid == SOGOU).unwrap();
        assert_eq!(sogou.description, "搜狗拼音输入法");
        let mut merged_win32 = dlls(&merged.win32);
        merged_win32.sort_unstable();
        assert_eq!(
            merged_win32,
            [
                r"C:\Program Files (x86)\Vendor\hkcu_tip.dll",
                r"C:\windows\syswow64\tip32.dll"
            ]
        );
        assert_eq!(
            hits(&prefix, Some(DUAL_GUID), None, None),
            ViewHits {
                win64: true,
                win32: true
            }
        );
        assert_eq!(hits(&prefix, Some(WETYPE_GUID), None, None), ONLY_WIN32);

        // Intra-file deletions and re-additions apply within the same hive file.
        prefix.write(
            "system.reg",
            &reg(&[
                HEADER,
                desc(SOGOU_GUID, CJK_DESC).as_str(),
                inproc(
                    false,
                    SOGOU_GUID,
                    "\"C:\\\\windows\\\\system32\\\\SogouTSF.ime\"",
                )
                .as_str(),
                inproc(
                    true,
                    DUAL_GUID,
                    "\"C:\\\\windows\\\\syswow64\\\\tip32.dll\"",
                )
                .as_str(),
                format!("[-Software\\\\Classes\\\\Wow6432Node\\\\CLSID\\\\{DUAL_GUID}]\n").as_str(),
                format!("[Software\\\\Classes\\\\CLSID\\\\{SOGOU_GUID}]\n@=-\n").as_str(),
                inproc(
                    true,
                    DUAL_GUID,
                    "str(2):\"%ProgramFiles%\\\\Vendor\\\\tip.dll\"",
                )
                .as_str(),
            ]),
        );
        prefix.write("user.reg", HEADER);
        let intra = prefix.scan();
        let sogou = intra.win64.iter().find(|e| e.clsid == SOGOU).unwrap();
        assert_eq!(sogou.description, SOGOU_GUID_UPPER);
        assert_eq!(
            dlls(&intra.win32),
            [r"C:\Program Files (x86)\Vendor\tip.dll"]
        );
        assert_eq!(intra.win32[0].description, DUAL_GUID);
    }

    #[test]
    fn offline_exact_dll_match_beats_cross_view_substring_and_ignores_comments() {
        let views = OfflineTipViews {
            win64: vec![TipEntry {
                clsid: SOGOU,
                description: "Sogou 64".into(),
                dll_path: r"C:\windows\system32\Sogou.ime".into(),
            }],
            win32: vec![TipEntry {
                clsid: WETYPE,
                description: "Sogou 32".into(),
                dll_path: r"C:\windows\syswow64\SogouTSF.ime".into(),
            }],
        };
        assert_eq!(
            detect_tip_views(&views, None, None, Some("Sogou.ime")).unwrap(),
            ONLY_WIN64
        );
        assert_eq!(
            detect_tip_views(&views, None, None, Some("Sogou")).unwrap(),
            ViewHits {
                win64: true,
                win32: true
            }
        );

        // Unquoted lines containing `"=` must not parse as registry values.
        assert_eq!(split_value_line(r#";Description"="Fake""#), None);
        assert_eq!(split_value_line(r#"xDescription"="Fake""#), None);

        // Comments, directives, and section headers ending in `\` must not swallow the next line.
        let prefix = TempPrefix::new("comment-backslash");
        prefix.write(
            "system.reg",
            &reg(&[
                HEADER,
                "; trailing path C:\\Windows\\\n",
                inproc(
                    false,
                    SOGOU_GUID,
                    "\"C:\\\\windows\\\\system32\\\\SogouTSF.ime\"",
                )
                .as_str(),
                "#time=1234\\\n",
                desc(SOGOU_GUID, "\"Sogou Comment Test\"").as_str(),
            ]),
        );
        let scanned = prefix.scan();
        assert_eq!(dlls(&scanned.win64), [r"C:\windows\system32\SogouTSF.ime"]);
        assert_eq!(scanned.win64[0].description, "Sogou Comment Test");
    }

    #[test]
    fn offline_reads_hex2_continuations_and_ignores_other_types() {
        let prefix = TempPrefix::new("hex");
        prefix.write(
            "system.reg",
            &reg(&[
                HEADER,
                desc(JA_GUID, "hex(2):41,00,6d,00,70,00,20,00,5c,00,5c,00,\\\n  22,00,51,00,00,00").as_str(),
                inproc(false, JA_GUID, "hex(7):43,00,3a,00,00,00").as_str(),
                format!(
                    "[Software\\\\Classes\\\\CLSID\\\\{JA_GUID}\\\\InProcServer32]\n\"ThreadingModel\"=\"Apartment\"\n"
                )
                .as_str(),
                "[Software\\\\Wow6432Node\\\\Classes\\\\CLSID\\\\{01234567-89AB-CDEF-0123-456789ABCDEF}\\\\InProcServer32] 1\n",
                "@=hex(2):25,00,50,00,72,00,6f,00,67,00,72,00,61,00,6d,00,46,00,69,00,6c,00,65,00,73,00,25,00,5c,00,49,00,4d,00,45,00,2e,00,64,00,6c,00,6c,00,00,00\n",
                profile(JA_GUID, "0x00000411", "{22222222-3333-4444-5555-666666666666}", r"\x30B0\x30FC\x30B0\x30EB\x65E5\x672C\x8A9E\x5165\x529B").as_str(),
            ]),
        );
        let views = prefix.scan();
        assert!(views.win64.is_empty(), "hex(7) is not a string DLL path");
        assert_eq!(dlls(&views.win32), [r"C:\Program Files (x86)\IME.dll"]);
        assert_eq!(views.win32[0].description, "グーグル日本語入力");
        assert_eq!(
            hits(&prefix, None, Some("日本語"), Some("ime.dll")),
            ONLY_WIN32
        );
        assert_eq!(
            joined_lines("a\\\n  b\n\\\nno\n\nlast\\").join("|"),
            "ab|no||last"
        );
        assert_eq!(
            split_value_line(r#""Na\"me"=str(2):"x""#),
            Some(("na\"me".into(), "str(2):\"x\""))
        );
        assert_eq!(split_value_line("#time=1dcc"), None);
        assert_eq!(split_value_line(r#""unterminated=x"#), None);
        assert_eq!(split_value_line("@=\"\""), Some(("@".into(), "\"\"")));
    }

    #[test]
    fn offline_omits_empty_inproc_and_lists_each_profile() {
        let prefix = TempPrefix::new("empty_inproc");
        prefix.write(
            "system.reg",
            &reg(&[
                HEADER,
                profile(
                    SOGOU_GUID,
                    "0x00000804",
                    "{22222222-3333-4444-5555-666666666666}",
                    "Sogou Pinyin",
                )
                .as_str(),
                profile(
                    SOGOU_GUID,
                    "0x00000804",
                    "{33333333-4444-5555-6666-777777777777}",
                    "Sogou Pinyin Five",
                )
                .as_str(),
                format!("[Software\\\\Microsoft\\\\CTF\\\\TIP\\\\{WETYPE_GUID}] 1\n").as_str(),
                desc(WETYPE_GUID, "\"WeType\"").as_str(),
                inproc(false, WETYPE_GUID, "\"\"").as_str(),
                inproc(
                    false,
                    SOGOU_GUID,
                    "\"C:\\\\windows\\\\system32\\\\SogouTSF.ime\"",
                )
                .as_str(),
            ]),
        );
        let views = prefix.scan();
        assert_eq!(dlls(&views.win64), [r"C:\windows\system32\SogouTSF.ime"; 2]);
        assert_eq!(
            descriptions(&views.win64),
            ["Sogou Pinyin", "Sogou Pinyin Five"]
        );
        assert_eq!(
            hits(&prefix, Some(WETYPE_GUID), None, None),
            ViewHits::default()
        );
        assert_eq!(
            hits(&prefix, None, Some("wetype"), None),
            ViewHits::default()
        );
    }

    #[test]
    fn offline_fallback_clsid_requires_tip_dll_name_and_splits_views() {
        let prefix = TempPrefix::new("fallback");
        prefix.write(
            "system.reg",
            &reg(&[
                HEADER,
                "[Software\\\\Classes\\\\Wow6432Node\\\\Microsoft\\\\CTF\\\\TIP] 1\n",
                inproc(false, "{00000000-0000-0000-0000-000000000001}", "\"C:\\\\windows\\\\system32\\\\TextInput.dll\"").as_str(),
                inproc(false, "{00000000-0000-0000-0000-000000000002}", "\"C:\\\\windows\\\\system32\\\\ole32.dll\"").as_str(),
                "[Software\\\\Wow6432Node\\\\Classes\\\\CLSID\\\\{00000000-0000-0000-0000-000000000003}\\\\InProcServer32] 1\n@=str(2):\"%SystemRoot%\\\\syswow64\\\\QQ.ime\"\n",
            ]),
        );
        let views = prefix.scan();
        assert_eq!(dlls(&views.win64), [r"C:\windows\system32\TextInput.dll"]);
        assert_eq!(
            views.win64[0].description,
            "{00000000-0000-0000-0000-000000000001}"
        );
        assert_eq!(dlls(&views.win32), [r"C:\Windows\syswow64\QQ.ime"]);
        assert_eq!(hits(&prefix, None, None, Some("qq.ime")), ONLY_WIN32);
        assert_eq!(
            hits(
                &prefix,
                None,
                Some("{00000000-0000-0000-0000-000000000001}"),
                None
            ),
            ONLY_WIN64
        );
        assert_eq!(hits(&prefix, None, None, Some("textinput.dll")), ONLY_WIN64);
    }

    #[test]
    fn offline_entries_resolve_like_live_discovery() {
        let prefix = TempPrefix::new("parity");
        prefix.write(
            "system.reg",
            &reg(&[
                HEADER,
                desc(SOGOU_GUID, CJK_DESC).as_str(),
                inproc(
                    false,
                    SOGOU_GUID,
                    "\"C:\\\\windows\\\\system32\\\\SogouTSF.ime\"",
                )
                .as_str(),
                inproc(
                    false,
                    WETYPE_GUID,
                    "\"C:\\\\windows\\\\system32\\\\wetype_tip.dll\"",
                )
                .as_str(),
                desc(WETYPE_GUID, "\"WeType\"").as_str(),
            ]),
        );
        let views = prefix.scan();
        let discover = || views.win64.clone();
        let by_name = resolve_from_tips(None, Some("搜狗"), None, discover).unwrap();
        assert_eq!((by_name.clsid, by_name.dll), (SOGOU, None));
        assert_eq!(
            resolve_from_tips(None, None, Some("wetype_tip.dll"), discover)
                .unwrap()
                .clsid,
            WETYPE
        );
        assert_eq!(
            resolve_from_tips(Some(WETYPE_GUID), None, Some("wetype_tip.dll"), discover)
                .unwrap()
                .description
                .as_deref(),
            Some("WeType")
        );
        assert!(
            resolve_from_tips(Some(SOGOU_GUID), None, Some("wetype_tip.dll"), discover).is_err()
        );
        assert_eq!(
            detect_tip_views(&views, None, Some("wetype"), None).unwrap(),
            ONLY_WIN64
        );
        assert_eq!(WETYPE, parse_guid(WETYPE_GUID).unwrap());
    }
}
