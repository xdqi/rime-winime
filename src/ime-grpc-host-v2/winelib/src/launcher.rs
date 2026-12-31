//! Pre-Wine launcher for the dual-target single-ELF host.
//!
//! Everything here runs before `WINEPREFIX` is handed to Wine, before any
//! `dlopen` of `ntdll.so`, and strictly single-threaded: no Win32, no Tokio.
//! It ports `scripts/ime-host`: argument and environment parsing, prefix
//! validation, IME architecture selection (PE header probing and offline TIP
//! registry scan), `WINE_LIBDIR` derivation and the WoW64 `WINEARCH` override.
//!
//! `WINEPREFIX` is never rewritten so `ime-host-stop.py` keeps matching the
//! initial `/proc/<pid>/environ`.

use crate::registry_core::{self, is_absolute_windows_path};
use crate::transport::Endpoint;
use clap::{Parser, ValueEnum};
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Process environment snapshot. Tests build their own maps so that no
/// launcher logic depends on global environment mutation.
pub(crate) type EnvMap = BTreeMap<String, String>;

pub(crate) fn env_map() -> EnvMap {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arch {
    Win64,
    Wow64,
}

/// Architecture compiled into a single-architecture build.
#[cfg(winelib_target = "x86_64")]
#[cfg_attr(test, allow(dead_code))]
pub(crate) const COMPILED_ARCH: Arch = Arch::Win64;
#[cfg(winelib_target = "wow64")]
#[cfg_attr(test, allow(dead_code))]
pub(crate) const COMPILED_ARCH: Arch = Arch::Wow64;

impl Arch {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "win64" | "x64" | "x86_64" | "64" => Ok(Self::Win64),
            "wow64" | "win32" | "x86" | "32" => Ok(Self::Wow64),
            _ => Err(format!(
                "unsupported architecture {raw:?}; expected win64 or wow64"
            )),
        }
    }
}

/// `--arch` value parser shared by the CLI and `GRPC_IME_ARCH`.
pub(crate) fn parse_arch(raw: &str) -> Result<Arch, String> {
    Arch::parse(raw)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum Backend {
    Imm,
    Tsf,
}

// Command line of the host.
//
// `GRPC_*` environment variables carry the same options, but they are merged
// into the command line by `effective_argv` instead of clap's `env` support:
// clap would read the live process environment while building the parser,
// which breaks the pure `plan_dual_with` planning before Wine starts and
// rejects the `1`/`yes` boolean spellings accepted by the launcher.
#[derive(Clone, Debug, Parser)]
#[command(
    name = "ime_winelib",
    version,
    about = "Serve one Windows IME via Linux gRPC v2. Use a dedicated Wine prefix.",
    long_about = None
)]
pub(crate) struct Args {
    /// IP:PORT, vsock::PORT (CID ANY) or vsock:1:PORT (local only). Repeat for both transports.
    #[arg(long, value_delimiter = ',', default_value = "127.0.0.1:50051")]
    pub(crate) bind: Vec<Endpoint>,
    #[arg(long, value_enum, default_value = "imm")]
    pub(crate) ime_type: Backend,
    #[arg(long, default_value = r"C:\Windows\system32\SogouPY.ime")]
    pub(crate) ime_path: String,
    /// TSF TIP CLSID (e.g. "{E7EA138E-69F8-11D7-A6EA-00065B844310}").
    #[arg(long)]
    pub(crate) tip_clsid: Option<String>,
    /// TSF TIP display name substring to resolve from the Wine registry.
    #[arg(long)]
    pub(crate) tip_name: Option<String>,
    /// TIP DLL file name (resolved from registry), or full Windows path.
    #[arg(long)]
    pub(crate) tip_dll: Option<String>,
    #[arg(long)]
    pub(crate) tsf_ui_less: bool,
    /// Use the native x64 Wine factories for WeType or Google Japanese Input.
    #[arg(long)]
    pub(crate) tsf_wine_compat: bool,
    /// Show the host window on a private desktop. Headless Wine TSF can capture pastes without it.
    #[arg(long)]
    pub(crate) show_window: bool,
    /// Host architecture (dual builds only): win64 or wow64. Defaults to GRPC_IME_ARCH or auto-detection.
    #[arg(long, value_parser = parse_arch)]
    pub(crate) arch: Option<Arch>,
    /// Run the standalone TSF controls check instead of serving gRPC.
    #[cfg(tsf_controls)]
    #[arg(long)]
    pub(crate) check_tsf: bool,
}

#[derive(Debug)]
pub(crate) enum LaunchMode {
    Serve(Args),
    #[cfg(tsf_controls)]
    CheckTsf,
}

/// What `main` must do before Wine starts.
#[cfg_attr(any(test, not(winelib_target = "dual")), allow(dead_code))]
pub(crate) enum DualPlan {
    /// Print and exit before Wine starts.
    Exit {
        code: i32,
        stdout: Option<String>,
        stderr: Option<String>,
    },
    /// Continue into the selected Wine ABI.
    Launch {
        arch: Arch,
        mode: LaunchMode,
        wine_libdir: Option<PathBuf>,
        set_winearch_wow64: bool,
    },
}

/// Result of the single clap pass. The environment values are merged into the
/// command line first, so the parse never depends on the process environment.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
enum Parsed {
    /// `--help` / `--version`: clap rendered its message to stdout.
    Help(String),
    Mode {
        mode: LaunchMode,
        args: Args,
    },
}

const VALUE_ENV: [(&str, &str); 6] = [
    ("GRPC_BIND_ADDR", "--bind"),
    ("GRPC_IME_TYPE", "--ime-type"),
    ("GRPC_IME_PATH", "--ime-path"),
    ("GRPC_TIP_CLSID", "--tip-clsid"),
    ("GRPC_TIP_NAME", "--tip-name"),
    ("GRPC_TIP_DLL", "--tip-dll"),
];
const FLAG_ENV: [(&str, &str); 3] = [
    ("GRPC_TSF_UI_LESS", "--tsf-ui-less"),
    ("GRPC_TSF_WINE_COMPAT", "--tsf-wine-compat"),
    ("GRPC_SHOW_WINDOW", "--show-window"),
];
const ENV_TRUE: [&str; 5] = ["1", "true", "yes", "y", "on"];
const ENV_FALSE: [&str; 6] = ["", "0", "false", "no", "n", "off"];

/// `ime-host` boolean environment convention.
fn parse_bool_env(env: &EnvMap, name: &str) -> Result<bool, String> {
    match env.get(name) {
        None => Ok(false),
        Some(raw) => {
            let low = raw.trim().to_ascii_lowercase();
            if ENV_TRUE.contains(&low.as_str()) {
                Ok(true)
            } else if ENV_FALSE.contains(&low.as_str()) {
                Ok(false)
            } else {
                Err(format!("invalid boolean value for {name}: {raw:?}"))
            }
        }
    }
}

/// Merge environment values into `argv` as explicit options. Options given on
/// the command line win, options after `--` are positional and never count,
/// and `--help`/`--version` before `--` short-circuit before env validation.
fn effective_argv(argv: &[String], env: &EnvMap) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(argv.len() + VALUE_ENV.len() + FLAG_ENV.len());
    let mut seen = HashSet::new();
    let mut dd_pos = None;
    let mut i = 1;
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--" {
            dd_pos = Some(i);
            break;
        }
        if matches!(arg.as_str(), "-h" | "--help" | "-V" | "--version") {
            return Ok(argv.to_vec());
        }
        if arg == "--arch" {
            if i + 1 >= argv.len() {
                return Err("--arch requires a value (win64 or wow64)".into());
            }
            seen.insert("--arch");
            // Match clap's default (allow_hyphen_values = false): do not swallow
            // a leading-hyphen token such as `--help` or `--` as an option value.
            i += if argv[i + 1].starts_with('-') { 1 } else { 2 };
            continue;
        }
        if arg.starts_with("--arch=") {
            seen.insert("--arch");
            i += 1;
            continue;
        }
        if let Some((_, option)) = VALUE_ENV.iter().find(|(_, option)| arg == *option) {
            if i + 1 >= argv.len() {
                return Err(format!("{option} requires a value"));
            }
            seen.insert(*option);
            i += if argv[i + 1].starts_with('-') { 1 } else { 2 };
            continue;
        }
        if let Some((_, option)) = VALUE_ENV
            .iter()
            .find(|(_, option)| arg.starts_with(&format!("{option}=")))
        {
            seen.insert(*option);
            i += 1;
            continue;
        }
        if let Some((_, flag)) = FLAG_ENV.iter().find(|(_, flag)| arg == *flag) {
            seen.insert(*flag);
            i += 1;
            continue;
        }
        i += 1;
    }
    let insert_at = dd_pos.unwrap_or(argv.len());
    out.extend_from_slice(&argv[..insert_at]);
    for (name, option) in VALUE_ENV {
        if !seen.contains(option) {
            if let Some(value) = env.get(name) {
                out.push(format!("{option}={value}"));
            }
        }
    }
    for (name, flag) in FLAG_ENV {
        if !seen.contains(flag) && parse_bool_env(env, name)? {
            out.push(flag.to_owned());
        }
    }
    out.extend_from_slice(&argv[insert_at..]);
    Ok(out)
}

/// Parse one command line; every `Err` belongs on stderr with exit code 1.
fn parse_launch(argv: &[String], env: &EnvMap, compiled: Option<Arch>) -> Result<Parsed, String> {
    if argv.is_empty() {
        return Err("missing argv[0]".into());
    }
    let effective = effective_argv(argv, env)?;
    // clap would otherwise read `env` attributes from the live process
    // environment; `effective_argv` already merged `env`, so drop them to
    // keep this parse a pure function of `argv` and `env`.
    let args = match Args::try_parse_from(&effective) {
        Ok(args) => args,
        Err(e) if e.use_stderr() => return Err(e.to_string()),
        Err(e) => return Ok(Parsed::Help(e.to_string())),
    };
    if let Some(compiled) = compiled {
        if let Some(given) = explicit_arch(&args, env)? {
            if given != compiled {
                return Err(format!(
                    "--arch {} conflicts with this single-architecture {} host",
                    if given == Arch::Win64 {
                        "win64"
                    } else {
                        "wow64"
                    },
                    if compiled == Arch::Win64 {
                        "win64"
                    } else {
                        "wow64"
                    }
                ));
            }
        }
    }
    #[cfg(tsf_controls)]
    if args.check_tsf {
        return Ok(Parsed::Mode {
            mode: LaunchMode::CheckTsf,
            args,
        });
    }
    Ok(Parsed::Mode {
        mode: LaunchMode::Serve(args.clone()),
        args,
    })
}

fn explicit_arch(args: &Args, env: &EnvMap) -> Result<Option<Arch>, String> {
    if args.arch.is_some() {
        return Ok(args.arch);
    }
    match env.get("GRPC_IME_ARCH").map(|s| s.trim()) {
        Some(raw) if !raw.is_empty() => parse_arch(raw).map(Some),
        _ => Ok(None),
    }
}

/// Validate arguments for a single-architecture build against `compiled`.
/// `Ok(None)` means `--help` / `--version` was handled and printed.
#[cfg_attr(any(test, winelib_target = "dual"), allow(dead_code))]
pub(crate) fn parse_single_arch(
    argv: Vec<String>,
    compiled: Arch,
) -> Result<Option<LaunchMode>, String> {
    let env = env_map();
    parse_single_arch_with(&argv, &env, compiled)
}

#[cfg_attr(any(test, winelib_target = "dual"), allow(dead_code))]
fn parse_single_arch_with(
    argv: &[String],
    env: &EnvMap,
    compiled: Arch,
) -> Result<Option<LaunchMode>, String> {
    match parse_launch(argv, env, Some(compiled)) {
        Ok(Parsed::Help(message)) => {
            print!("{message}");
            Ok(None)
        }
        Ok(Parsed::Mode { mode, .. }) => Ok(Some(mode)),
        Err(message) => Err(message),
    }
}

fn validate_prefix(env: &EnvMap) -> Result<PathBuf, String> {
    let raw = env.get("WINEPREFIX").map(String::as_str).unwrap_or("");
    if !raw.starts_with('/') {
        return Err("set WINEPREFIX to an absolute, dedicated prefix".into());
    }
    let prefix = Path::new(raw);
    if !prefix.join("system.reg").is_file() {
        return Err("prefix not provisioned".into());
    }
    Ok(prefix.to_path_buf())
}

fn validate_wine_compat(args: &Args, explicit: Option<Arch>) -> Result<(), String> {
    if args.ime_type == Backend::Imm && args.tsf_wine_compat {
        return Err("--tsf-wine-compat requires TSF".into());
    }
    if explicit == Some(Arch::Wow64) && args.tsf_wine_compat {
        return Err("--tsf-wine-compat requires Win64".into());
    }
    Ok(())
}

fn normalize_windows_path(win_path: &str) -> String {
    registry_core::expand_windows_env(win_path.trim().trim_matches('"'), false).replace('/', "\\")
}

/// Map a Windows path into the prefix with case-insensitive component lookup.
fn resolve_windows_path(prefix: &Path, win_path: &str) -> Option<PathBuf> {
    if win_path.is_empty() || win_path.contains('\0') {
        return None;
    }
    let normalized = normalize_windows_path(win_path);
    let bytes = normalized.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'\\'
    {
        return None;
    }
    let drive = bytes[0].to_ascii_lowercase() as char;
    let parts: Vec<&str> = normalized[3..]
        .split('\\')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.contains(&"..") {
        return None;
    }
    let mut root = prefix.join("dosdevices").join(format!("{drive}:"));
    if !root.exists() {
        if drive == 'c' && prefix.join("drive_c").is_dir() {
            root = prefix.join("drive_c");
        } else {
            return None;
        }
    }
    let mut cur = root;
    for part in parts {
        let direct = cur.join(part);
        if direct.exists() {
            cur = direct;
            continue;
        }
        let target = part.to_ascii_lowercase();
        let entries = std::fs::read_dir(&cur).ok()?;
        let found = entries
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().to_ascii_lowercase() == target)?;
        cur = cur.join(found.file_name());
    }
    cur.is_file().then_some(cur)
}

fn pe_arch(path: &Path) -> Option<Arch> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut dos = [0u8; 64];
    file.read_exact(&mut dos).ok()?;
    if &dos[..2] != b"MZ" {
        return None;
    }
    let e_lfanew = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]) as usize;
    file.seek(SeekFrom::Start(e_lfanew as u64)).ok()?;
    let mut pe = [0u8; 6];
    file.read_exact(&mut pe).ok()?;
    if &pe[..4] != b"PE\0\0" {
        return None;
    }
    match u16::from_le_bytes([pe[4], pe[5]]) {
        0x8664 => Some(Arch::Win64),
        0x014c => Some(Arch::Wow64),
        _ => None,
    }
}

const SYSTEM32_MARKER: &str = ":\\windows\\system32\\";

/// Probe a Windows path in the prefix. Under WoW64 `C:\windows\system32\...`
/// resolves to `syswow64` when the file is absent from `system32`, so that
/// fallback is tried second and only accepted for PE32 files.
fn detect_dll_arch(prefix: &Path, win_path: &str) -> (Option<Arch>, Option<PathBuf>) {
    if let Some(resolved) = resolve_windows_path(prefix, win_path) {
        return (pe_arch(&resolved), Some(resolved));
    }
    let norm = normalize_windows_path(win_path);
    let low = norm.to_ascii_lowercase();
    if let Some(idx) = low.find(SYSTEM32_MARKER) {
        if idx == 1 {
            let marker_end = idx + SYSTEM32_MARKER.len();
            let alt = format!(
                "{}\\windows\\syswow64\\{}",
                &norm[..idx + 1],
                &norm[marker_end..]
            );
            if let Some(alt_path) = resolve_windows_path(prefix, &alt) {
                if pe_arch(&alt_path) == Some(Arch::Wow64) {
                    return (Some(Arch::Wow64), Some(alt_path));
                }
            }
        }
    }
    (None, None)
}

fn probe_target(prefix: &Path, target: &str) -> Result<Option<Arch>, String> {
    let (detected, resolved) = detect_dll_arch(prefix, target);
    match (detected, &resolved) {
        (None, Some(resolved)) => Err(format!(
            "target {} is not a supported x64 or PE32 Windows binary",
            resolved.display()
        )),
        (detected, _) => Ok(detected),
    }
}

fn resolve_dual_views(
    hits: registry_core::ViewHits,
    compat: bool,
    label: &str,
) -> Result<Option<Arch>, String> {
    match (hits.win64, hits.win32) {
        (true, true) if compat => Ok(Some(Arch::Win64)),
        (true, true) => Err(format!(
            "{label} is registered for both 64-bit and 32-bit; specify --arch win64 or --arch wow64"
        )),
        (true, false) => Ok(Some(Arch::Win64)),
        (false, true) => Ok(Some(Arch::Wow64)),
        (false, false) => Ok(None),
    }
}

fn trimmed_or_none(raw: Option<&String>) -> Option<&str> {
    raw.map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn select_arch(
    prefix: &Path,
    args: &Args,
    explicit: Option<Arch>,
    check_tsf: bool,
) -> Result<Arch, String> {
    if check_tsf {
        return explicit.ok_or_else(|| "--check-tsf requires --arch win64 or --arch wow64".into());
    }
    if let Some(explicit) = explicit {
        // Cross-check the explicit target DLL only when it is an absolute
        // path, and skip the WoW64 system32 redirection that moves PE32 files.
        let target_dll = match args.ime_type {
            Backend::Imm => Some(args.ime_path.as_str()),
            Backend::Tsf => args.tip_dll.as_deref(),
        };
        if args.ime_type == Backend::Imm || target_dll.is_some_and(is_absolute_windows_path) {
            let Some(target_dll) = target_dll else {
                return Ok(explicit);
            };
            let norm_low = normalize_windows_path(target_dll).to_ascii_lowercase();
            let is_wow64_redirect = explicit == Arch::Wow64 && norm_low.contains(SYSTEM32_MARKER);
            if !is_wow64_redirect {
                let (detected, resolved) = detect_dll_arch(prefix, target_dll);
                if let (Some(detected), Some(resolved)) = (detected, resolved) {
                    if detected != explicit {
                        return Err(format!(
                            "target {} is {}, conflicting with --arch {}",
                            resolved.display(),
                            if detected == Arch::Win64 {
                                "x64"
                            } else {
                                "wow64"
                            },
                            if explicit == Arch::Win64 {
                                "win64"
                            } else {
                                "wow64"
                            }
                        ));
                    }
                }
            }
        }
        return Ok(explicit);
    }
    let detected = match args.ime_type {
        Backend::Imm => probe_target(prefix, &args.ime_path)?,
        Backend::Tsf => {
            let tip_clsid = trimmed_or_none(args.tip_clsid.as_ref());
            let tip_name = trimmed_or_none(args.tip_name.as_ref());
            let tip_dll = trimmed_or_none(args.tip_dll.as_ref());
            if tip_clsid.is_some() && tip_name.is_some() {
                return Err("specify either --tip-clsid or --tip-name, not both".into());
            }
            if let Some(dll) = tip_dll.filter(|d| is_absolute_windows_path(d)) {
                probe_target(prefix, dll)?
            } else if tip_clsid.is_some() || tip_name.is_some() || tip_dll.is_some() {
                let views = registry_core::scan_offline_tip_views(prefix);
                let hits = registry_core::detect_tip_views(&views, tip_clsid, tip_name, tip_dll)?;
                let label = if tip_clsid.is_some() {
                    "TIP CLSID"
                } else if tip_name.is_some() {
                    "TIP matching --tip-name"
                } else {
                    "TIP matching --tip-dll"
                };
                resolve_dual_views(hits, args.tsf_wine_compat, label)?
            } else {
                return Err(
                    "at least one of --tip-clsid, --tip-name, or --tip-dll is required for TSF"
                        .into(),
                );
            }
        }
    };
    if args.tsf_wine_compat && detected == Some(Arch::Wow64) {
        return Err("--tsf-wine-compat requires Win64".into());
    }
    detected.ok_or_else(|| {
        "cannot determine IME architecture (missing DLL or unregistered TIP); \
         check path/CLSID/name or specify --arch win64 or --arch wow64"
            .into()
    })
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn which_wine(env: &EnvMap) -> Option<PathBuf> {
    env.get("PATH")
        .into_iter()
        .flat_map(|paths| paths.split(':'))
        .filter(|dir| !dir.is_empty())
        .map(Path::new)
        .map(|dir| dir.join("wine"))
        .find(|candidate| is_executable(candidate))
}

/// `WINE_LIBDIR` -> `WINELOADER` -> `wine` on `PATH`. Returns the directory
/// to export, `None` when nothing needs to be exported.
fn derive_wine_libdir(env: &EnvMap) -> Result<Option<PathBuf>, String> {
    if let Some(explicit) = env.get("WINE_LIBDIR") {
        let dir = Path::new(explicit);
        if !dir.is_absolute() || !dir.is_dir() {
            return Err("WINE_LIBDIR must be an absolute directory".into());
        }
        return Ok(Some(dir.to_path_buf()));
    }
    let loader = match env.get("WINELOADER").filter(|l| !l.is_empty()) {
        Some(loader) => {
            let path = Path::new(loader);
            if !path.is_absolute() || !is_executable(path) {
                return Err("WINELOADER must be an absolute executable path".into());
            }
            path.to_path_buf()
        }
        None => match which_wine(env) {
            Some(found) => found,
            None => return Ok(None),
        },
    };
    let mut candidates = vec![loader.clone()];
    if let Ok(canonical) = loader.canonicalize() {
        candidates.push(canonical);
    }
    for candidate in candidates {
        let Some(bin) = candidate.parent() else {
            continue;
        };
        if bin.file_name().is_none_or(|name| name != "bin") {
            continue;
        }
        let Some(root) = bin.parent() else {
            continue;
        };
        for rel in ["lib/wine", "lib64/wine", "lib/x86_64-linux-gnu/wine"] {
            let libdir = root.join(rel);
            if libdir.join("x86_64-unix/ntdll.so").is_file() {
                return Ok(Some(libdir));
            }
        }
    }
    Ok(None)
}

fn should_set_winearch_wow64(arch: Arch, env: &EnvMap) -> bool {
    arch == Arch::Wow64
        && env
            .get("WINEARCH")
            .map(|s| s.trim().to_ascii_lowercase())
            .is_none_or(|s| s.is_empty() || s == "win64")
}

/// Export the pre-Wine plan into the process environment.
///
/// `WINEPREFIX` is deliberately never touched.
#[cfg_attr(any(test, not(winelib_target = "dual")), allow(dead_code))]
pub(crate) fn apply_env_plan(wine_libdir: Option<&Path>, set_winearch_wow64: bool) {
    if let Some(dir) = wine_libdir {
        std::env::set_var("WINE_LIBDIR", dir);
    }
    if set_winearch_wow64 {
        std::env::set_var("WINEARCH", "wow64");
    }
}

/// Read the process arguments and environment, and plan the Wine launch.
#[cfg_attr(any(test, not(winelib_target = "dual")), allow(dead_code))]
pub(crate) fn plan_dual_from_env() -> DualPlan {
    plan_dual_with(std::env::args().collect(), &env_map())
}

/// Pure dual-target plan: nothing reads or mutates the process environment.
#[cfg_attr(any(test, not(winelib_target = "dual")), allow(dead_code))]
pub(crate) fn plan_dual_with(argv: Vec<String>, env: &EnvMap) -> DualPlan {
    let exit = |code: i32, stdout: Option<String>, stderr: Option<String>| DualPlan::Exit {
        code,
        stdout,
        stderr,
    };
    let fail = |message: String| exit(1, None, Some(format!("ime-host: {message}")));
    let (mode, args) = match parse_launch(&argv, env, None) {
        Ok(Parsed::Help(message)) => return exit(0, Some(message), None),
        Ok(Parsed::Mode { mode, args }) => (mode, args),
        Err(message) => return fail(message),
    };
    let check_tsf = match &mode {
        #[cfg(tsf_controls)]
        LaunchMode::CheckTsf => true,
        LaunchMode::Serve(_) => false,
    };
    let plan = validate_prefix(env)
        .and_then(|prefix| {
            let explicit = explicit_arch(&args, env)?;
            if !check_tsf {
                validate_wine_compat(&args, explicit)?;
            }
            let arch = select_arch(&prefix, &args, explicit, check_tsf)?;
            Ok((arch, should_set_winearch_wow64(arch, env)))
        })
        .and_then(|(arch, set_winearch_wow64)| {
            derive_wine_libdir(env).map(|libdir| (arch, set_winearch_wow64, libdir))
        });
    match plan {
        Ok((arch, set_winearch_wow64, wine_libdir)) => DualPlan::Launch {
            arch,
            mode,
            wine_libdir,
            set_winearch_wow64,
        },
        Err(message) => fail(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOGOU_GUID: &str = "{E7EA138E-69F8-11D7-A6EA-00065B844310}";
    const LEGACY_GUID: &str = "{11111111-2222-3333-4444-555555555555}";
    const DUAL_GUID: &str = "{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}";

    const PE64: u16 = 0x8664;
    const PE32: u16 = 0x014c;
    const REG_HEADER: &str = "WINE REGISTRY Version 2\n";

    fn env_with(pairs: &[(&str, &str)]) -> EnvMap {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn plan(argv: &[&str], env: &EnvMap) -> DualPlan {
        let mut full = vec!["ime_winelib.dll".to_owned()];
        full.extend(argv.iter().map(|s| (*s).to_owned()));
        plan_dual_with(full, env)
    }

    fn launch(plan: DualPlan) -> (Arch, bool, Option<PathBuf>) {
        match plan {
            DualPlan::Launch {
                arch,
                set_winearch_wow64,
                wine_libdir,
                ..
            } => (arch, set_winearch_wow64, wine_libdir),
            DualPlan::Exit {
                code,
                stdout,
                stderr,
            } => {
                panic!("unexpected exit {code} stdout={stdout:?} stderr={stderr:?}")
            }
        }
    }

    fn arch_of(plan: DualPlan) -> Arch {
        launch(plan).0
    }

    fn exit_of(plan: DualPlan) -> (i32, Option<String>, Option<String>) {
        match plan {
            DualPlan::Exit {
                code,
                stdout,
                stderr,
            } => (code, stdout, stderr),
            DualPlan::Launch { .. } => panic!("expected exit, got a launch"),
        }
    }

    fn error_of(plan: DualPlan) -> String {
        let (code, stdout, stderr) = exit_of(plan);
        assert_eq!((code, stdout), (1, None));
        let stderr = stderr.unwrap();
        assert!(stderr.starts_with("ime-host: "), "{stderr}");
        stderr["ime-host: ".len()..].to_owned()
    }

    #[cfg(tsf_controls)]
    fn is_check_tsf(plan: &DualPlan) -> bool {
        match plan {
            #[cfg(tsf_controls)]
            DualPlan::Launch {
                mode: LaunchMode::CheckTsf,
                ..
            } => true,
            DualPlan::Launch { .. } => false,
            DualPlan::Exit { .. } => panic!("expected launch"),
        }
    }

    /// Disposable prefix, wine tree and bundle directory under the temp dir.
    struct Fixture {
        root: PathBuf,
        prefix: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("launcher_{tag}_{}_{}", std::process::id(), seq));
            let _ = std::fs::remove_dir_all(&root);
            let prefix = root.join("prefix");
            std::fs::create_dir_all(prefix.join("drive_c/windows/system32")).unwrap();
            std::fs::create_dir_all(prefix.join("drive_c/windows/syswow64")).unwrap();
            std::fs::create_dir_all(prefix.join("dosdevices")).unwrap();
            std::os::unix::fs::symlink("../drive_c", prefix.join("dosdevices/c:")).unwrap();
            std::fs::write(prefix.join("system.reg"), REG_HEADER).unwrap();
            Self { root, prefix }
        }

        fn env(&self) -> EnvMap {
            env_with(&[("WINEPREFIX", &self.prefix.display().to_string())])
        }

        fn write_pe(&self, rel: &str, machine: u16) {
            let path = self.prefix.join("drive_c").join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut bytes = vec![0u8; 64];
            bytes[..2].copy_from_slice(b"MZ");
            bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
            bytes.extend_from_slice(b"PE\0\0");
            bytes.extend_from_slice(&machine.to_le_bytes());
            std::fs::write(path, bytes).unwrap();
        }

        fn registry(&self, text: &str) {
            std::fs::write(
                self.prefix.join("system.reg"),
                format!("{REG_HEADER}{text}"),
            )
            .unwrap();
        }

        fn install_wine(&self, rel_libdir: &str) -> PathBuf {
            let wine = self.root.join("wine");
            std::fs::create_dir_all(wine.join("bin")).unwrap();
            let loader = wine.join("bin/wine");
            std::fs::write(&loader, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&loader, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            let unix_dir = wine.join(rel_libdir).join("x86_64-unix");
            std::fs::create_dir_all(&unix_dir).unwrap();
            std::fs::write(unix_dir.join("ntdll.so"), b"").unwrap();
            wine
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn inproc(wow64: bool, clsid: &str, dll: &str) -> String {
        let node = if wow64 { "Wow6432Node\\\\" } else { "" };
        format!(
            "[Software\\\\Classes\\\\{node}CLSID\\\\{clsid}\\\\InProcServer32] 1\n@=\"{dll}\"\n"
        )
    }

    fn dual_registry() -> String {
        format!(
            "[Software\\\\Microsoft\\\\CTF\\\\TIP\\\\{DUAL_GUID}\\\\LanguageProfile\\\\0x00000804\\\\{{BBBBBBBB-CCCC-DDDD-EEEE-FFFFFFFFFFFF}}] 1\n\
             \"Description\"=\"Dual TIP\"\n{}{}",
            inproc(false, DUAL_GUID, r"C:\\windows\\system32\\DualTip.ime"),
            inproc(true, DUAL_GUID, r"C:\\windows\\syswow64\\DualTip.ime")
        )
    }

    fn mixed_registry() -> String {
        format!(
            "{}{}{}\
             [Software\\\\Microsoft\\\\CTF\\\\TIP\\\\{LEGACY_GUID}\\\\LanguageProfile\\\\0x00000804\\\\{{22222222-3333-4444-5555-666666666666}}] 1\n\
             \"Description\"=\"Legacy 32-bit Input\"\n\
             [Software\\\\Classes\\\\Wow6432Node\\\\CLSID\\\\{LEGACY_GUID}\\\\InProcServer32] 1\n\
             @=\"C:\\\\windows\\\\syswow64\\\\LegacyTip.ime\"\n",
            "[Software\\\\Microsoft\\\\CTF\\\\TIP\\\\{E7EA138E-69F8-11D7-A6EA-00065B844310}\\\\Category] 1\n",
            "[Software\\\\Classes\\\\CLSID\\\\{E7EA138E-69F8-11D7-A6EA-00065B844310}] 1\n",
            "@=\"\\x641c\\x72d7\\x62fc\\x97f3\\x8f93\\x5165\\x6cd5\"\n"
        ) + &inproc(false, SOGOU_GUID, r"%SystemRoot%\\system32\\SogouTSF.ime")
            .replace("@=\"", "@=str(2):\"")
    }

    #[test]
    fn help_and_version_exit_before_validating_the_prefix() {
        let empty = EnvMap::new();
        for flag in ["--help", "--version", "-h", "-V"] {
            let (code, stdout, stderr) = exit_of(plan(&[flag], &empty));
            assert_eq!((code, stderr), (0, None), "{flag}");
            let stdout = stdout.unwrap();
            assert!(stdout.contains("ime_winelib"), "{flag}: {stdout}");
        }
    }

    #[test]
    fn parse_errors_exit_one_without_wine() {
        let empty = EnvMap::new();
        assert!(error_of(plan(&["--bogus"], &empty)).contains("unexpected argument"));
        assert_eq!(
            error_of(plan(&["--arch"], &empty)),
            "--arch requires a value (win64 or wow64)"
        );
        assert_eq!(
            error_of(plan(&["--tip-dll"], &empty)),
            "--tip-dll requires a value"
        );
        assert!(error_of(plan(&["--arch=arm"], &empty)).contains("unsupported architecture"));
        assert!(error_of(plan(&["--ime-type", "grpc"], &empty)).contains("invalid value"));
        assert!(error_of(plan(&["--bind", "localhost:1"], &empty)).contains("expected IP:PORT"));
        assert!(error_of(plan(&["--arch", "win64", "--arch", "wow64"], &empty)).contains("--arch"));
    }

    #[test]
    fn prefix_must_be_absolute_and_provisioned() {
        assert_eq!(
            error_of(plan(&["--arch", "win64"], &EnvMap::new())),
            "set WINEPREFIX to an absolute, dedicated prefix"
        );
        assert_eq!(
            error_of(plan(
                &["--arch", "win64"],
                &env_with(&[("WINEPREFIX", "relative/prefix")])
            )),
            "set WINEPREFIX to an absolute, dedicated prefix"
        );
        let fixture = Fixture::new("prefix");
        std::fs::remove_file(fixture.prefix.join("system.reg")).unwrap();
        assert_eq!(
            error_of(plan(&["--arch", "win64"], &fixture.env())),
            "prefix not provisioned"
        );
    }

    #[test]
    fn arch_aliases_and_grpc_ime_arch() {
        let fixture = Fixture::new("arch");
        let base = fixture.env();
        for (alias, arch) in [
            ("win64", Arch::Win64),
            ("x64", Arch::Win64),
            ("x86_64", Arch::Win64),
            ("64", Arch::Win64),
            ("WoW64", Arch::Wow64),
            ("win32", Arch::Wow64),
            ("x86", Arch::Wow64),
            ("32", Arch::Wow64),
        ] {
            assert_eq!(arch_of(plan(&["--arch", alias], &base)), arch, "{alias}");
            assert_eq!(arch_of(plan(&["--arch=win64"], &base)), Arch::Win64);
        }
        assert_eq!(arch_of(plan(&["--arch", "wow64"], &base)), Arch::Wow64);
        for (raw, arch) in [
            ("x64", Arch::Win64),
            (" 32 ", Arch::Wow64),
            ("WOW64", Arch::Wow64),
        ] {
            let env = env_with(&[
                ("WINEPREFIX", &fixture.prefix.display().to_string()),
                ("GRPC_IME_ARCH", raw),
            ]);
            assert_eq!(arch_of(plan(&[], &env)), arch, "{raw}");
        }
        // Empty or whitespace-only GRPC_IME_ARCH is unset: auto-detection
        // then fails closed because the default IMM path is absent.
        for raw in ["", "   "] {
            let env = env_with(&[
                ("WINEPREFIX", &fixture.prefix.display().to_string()),
                ("GRPC_IME_ARCH", raw),
            ]);
            assert_eq!(
                error_of(plan(&[], &env)),
                "cannot determine IME architecture (missing DLL or unregistered TIP); \
                 check path/CLSID/name or specify --arch win64 or --arch wow64"
            );
        }
        let conflicting = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("GRPC_IME_ARCH", "x64"),
        ]);
        assert_eq!(
            arch_of(plan(&["--arch", "wow64"], &conflicting)),
            Arch::Wow64
        );
        let invalid = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("GRPC_IME_ARCH", "arm"),
        ]);
        assert!(error_of(plan(&[], &invalid)).contains("unsupported architecture"));
    }

    #[test]
    fn imm_selects_arch_from_pe_header_and_falls_back_to_syswow64() {
        let fixture = Fixture::new("imm");
        let env = fixture.env();
        fixture.write_pe("windows/system32/SogouPY.ime", PE64);
        fixture.write_pe("windows/syswow64/QQPinyin.ime", PE32);
        assert_eq!(
            arch_of(plan(
                &[
                    "--ime-type",
                    "imm",
                    "--ime-path",
                    r"C:\Windows\System32\sogoupy.ime"
                ],
                &env
            )),
            Arch::Win64
        );
        assert_eq!(
            arch_of(plan(
                &[
                    "--ime-type=imm",
                    r"--ime-path=c:/windows/syswow64/qqpinyin.ime"
                ],
                &env
            )),
            Arch::Wow64
        );
        // Environment-sourced values behave like the command line.
        let from_env = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("GRPC_IME_PATH", r"C:\Windows\System32\sogoupy.ime"),
        ]);
        assert_eq!(arch_of(plan(&[], &from_env)), Arch::Win64);

        // system32 -> syswow64 redirection only for PE32 files.
        std::fs::remove_file(fixture.prefix.join("drive_c/windows/system32/QQPinyin.ime")).ok();
        std::fs::remove_file(fixture.prefix.join("drive_c/windows/syswow64/SogouPY.ime")).ok();
        assert_eq!(
            arch_of(plan(
                &["--ime-path", r"C:\windows\system32\QQPinyin.ime"],
                &env
            )),
            Arch::Wow64
        );
        std::fs::remove_file(fixture.prefix.join("drive_c/windows/syswow64/QQPinyin.ime")).ok();
        assert!(error_of(plan(
            &["--ime-path", r"C:\windows\system32\QQPinyin.ime"],
            &env
        ))
        .starts_with("cannot determine IME architecture"));

        std::fs::write(
            fixture.prefix.join("drive_c/windows/system32/NotPe.ime"),
            b"MZ not a PE file",
        )
        .unwrap();
        assert_eq!(
            error_of(plan(
                &["--ime-path", r"C:\windows\system32\NotPe.ime"],
                &env
            )),
            format!(
                "target {} is not a supported x64 or PE32 Windows binary",
                fixture
                    .prefix
                    .join("dosdevices/c:/windows/system32/NotPe.ime")
                    .display()
            )
        );
        // A PE64 file under system32 wins over the syswow64 fallback.
        fixture.write_pe("windows/system32/Dual.ime", PE64);
        fixture.write_pe("windows/syswow64/Dual.ime", PE32);
        assert_eq!(
            arch_of(plan(&["--ime-path", r"C:\windows\system32\Dual.ime"], &env)),
            Arch::Win64
        );
    }

    #[test]
    fn explicit_arch_conflicts_with_pe_but_allows_redirection() {
        let fixture = Fixture::new("conflict");
        let env = fixture.env();
        fixture.write_pe("windows/syswow64/QQPinyin.ime", PE32);
        let err = error_of(plan(
            &[
                "--arch=win64",
                "--ime-path",
                r"C:\windows\syswow64\QQPinyin.ime",
            ],
            &env,
        ));
        assert!(
            err.ends_with("is wow64, conflicting with --arch win64"),
            "{err}"
        );
        assert!(err.contains("syswow64/QQPinyin.ime"), "{err}");
        // The same file is unreachable for --arch win64 through system32:
        // the redirect probe is skipped for explicit WoW64 only.
        assert_eq!(
            arch_of(plan(
                &[
                    "--arch",
                    "wow64",
                    "--ime-path",
                    r"C:\Windows\System32\QQPinyin.ime"
                ],
                &env
            )),
            Arch::Wow64
        );
        assert_eq!(
            arch_of(plan(
                &[
                    "--arch",
                    "win64",
                    "--ime-path",
                    r"C:\Windows\System32\Missing.ime"
                ],
                &env
            )),
            Arch::Win64
        );
        // A PE64 file outside system32 conflicts with --arch wow64.
        fixture.write_pe("Program Files/IME/SogouPY.ime", PE64);
        assert!(error_of(plan(
            &[
                "--arch",
                "wow64",
                "--ime-path",
                r"C:\Program Files\IME\SogouPY.ime"
            ],
            &env
        ))
        .contains("is x64, conflicting with --arch wow64"));
        assert_eq!(
            arch_of(plan(
                &[
                    "--arch",
                    "Win64",
                    "--ime-path",
                    r"C:\Program Files\IME\SogouPY.ime"
                ],
                &env
            )),
            Arch::Win64
        );
    }

    #[test]
    fn tsf_selects_single_view_from_registry_or_absolute_dll() {
        let fixture = Fixture::new("tsf_single");
        let env = fixture.env();
        fixture.write_pe("windows/system32/SogouTSF.ime", PE64);
        assert_eq!(
            arch_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tip-clsid",
                    SOGOU_GUID,
                    "--tip-dll",
                    r"C:\windows\system32\SogouTSF.ime",
                    "--tsf-ui-less",
                ],
                &env
            )),
            Arch::Win64
        );

        fixture.registry(&inproc(
            true,
            LEGACY_GUID,
            r"C:\\windows\\syswow64\\LegacyTip.ime",
        ));
        assert_eq!(
            arch_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tip-clsid",
                    "11111111-2222-3333-4444-555555555555"
                ],
                &env
            )),
            Arch::Wow64
        );
        assert!(error_of(plan(
            &[
                "--ime-type",
                "tsf",
                "--tip-clsid",
                "{00000000-0000-0000-0000-000000000009}"
            ],
            &env
        ))
        .starts_with("cannot determine IME architecture"));
        assert_eq!(
            error_of(plan(
                &["--ime-type", "tsf", "--tip-clsid", "not-a-guid"],
                &env
            )),
            "invalid TIP CLSID"
        );
        assert_eq!(
            error_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tip-clsid",
                    "Sogou",
                    "--tip-name",
                    "Sogou"
                ],
                &env
            )),
            "specify either --tip-clsid or --tip-name, not both"
        );

        fixture.registry(&mixed_registry());
        assert_eq!(
            arch_of(plan(&["--ime-type", "tsf", "--tip-name", "搜狗"], &env)),
            Arch::Win64
        );
        assert_eq!(
            arch_of(plan(
                &["--ime-type", "tsf", "--tip-name", "legacy 32-bit"],
                &env
            )),
            Arch::Wow64
        );
        assert_eq!(
            arch_of(plan(
                &["--ime-type", "tsf", "--tip-dll", "SogouTSF.ime"],
                &env
            )),
            Arch::Win64
        );
        assert_eq!(
            arch_of(plan(
                &["--ime-type", "tsf", "--tip-dll", "legacytip.ime"],
                &env
            )),
            Arch::Wow64
        );
        assert_eq!(
            arch_of(plan(
                &[
                    "--arch",
                    "win64",
                    "--ime-type",
                    "tsf",
                    "--tip-dll",
                    "LegacyTip.ime"
                ],
                &env
            )),
            Arch::Win64
        );
        assert_eq!(
            arch_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tip-name",
                    "搜狗",
                    "--tip-dll",
                    "SogouTSF.ime"
                ],
                &env
            )),
            Arch::Win64
        );
        assert!(error_of(plan(
            &[
                "--ime-type",
                "tsf",
                "--tip-name",
                "搜狗",
                "--tip-dll",
                "LegacyTip.ime"
            ],
            &env
        ))
        .starts_with("cannot determine IME architecture"));
        let from_env = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("GRPC_IME_TYPE", "tsf"),
            ("GRPC_TIP_NAME", "搜狗"),
        ]);
        assert_eq!(arch_of(plan(&[], &from_env)), Arch::Win64);
        assert_eq!(
            error_of(plan(&["--ime-type", "tsf"], &env)),
            "at least one of --tip-clsid, --tip-name, or --tip-dll is required for TSF"
        );

        // An absolute --tip-dll is probed directly, ignoring the registry.
        fixture.write_pe("windows/syswow64/AbsTip.ime", PE32);
        assert_eq!(
            arch_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tip-dll",
                    r"C:\windows\syswow64\AbsTip.ime"
                ],
                &env
            )),
            Arch::Wow64
        );
        assert!(error_of(plan(
            &[
                "--ime-type",
                "tsf",
                "--tip-dll",
                r"C:\windows\system32\Absent.ime"
            ],
            &env
        ))
        .starts_with("cannot determine IME architecture"));
    }

    #[test]
    fn tsf_dual_registration_fails_closed_unless_pinned() {
        let fixture = Fixture::new("tsf_dual");
        let env = fixture.env();
        fixture.registry(&dual_registry());
        let both = "is registered for both 64-bit and 32-bit; specify --arch win64 or --arch wow64";
        assert_eq!(
            error_of(plan(&["--ime-type", "tsf", "--tip-name", "Dual TIP"], &env)),
            format!("TIP matching --tip-name {both}")
        );
        assert_eq!(
            error_of(plan(
                &["--ime-type", "tsf", "--tip-dll", "DualTip.ime"],
                &env
            )),
            format!("TIP matching --tip-dll {both}")
        );
        assert_eq!(
            error_of(plan(&["--ime-type", "tsf", "--tip-clsid", DUAL_GUID], &env)),
            format!("TIP CLSID {both}")
        );
        assert_eq!(
            arch_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tip-name",
                    "Dual TIP",
                    "--tsf-wine-compat"
                ],
                &env
            )),
            Arch::Win64
        );
        assert_eq!(
            arch_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tip-clsid",
                    DUAL_GUID,
                    "--arch",
                    "wow64"
                ],
                &env
            )),
            Arch::Wow64
        );
        assert_eq!(
            arch_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tip-dll",
                    "syswow64\\DualTip.ime",
                    "--arch",
                    "win64"
                ],
                &env
            )),
            Arch::Win64
        );
        let compat_env = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("GRPC_TSF_WINE_COMPAT", "yes"),
            ("GRPC_IME_TYPE", "tsf"),
            ("GRPC_TIP_CLSID", DUAL_GUID),
        ]);
        assert_eq!(arch_of(plan(&[], &compat_env)), Arch::Win64);
        // Boolean environment conventions follow the Python launcher.
        let bogus = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("GRPC_TSF_WINE_COMPAT", "maybe"),
        ]);
        assert_eq!(
            error_of(plan(&["--arch", "win64"], &bogus)),
            "invalid boolean value for GRPC_TSF_WINE_COMPAT: \"maybe\""
        );
        let off = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("GRPC_TSF_WINE_COMPAT", "0"),
        ]);
        assert_eq!(arch_of(plan(&["--arch", "win64"], &off)), Arch::Win64);
    }

    #[test]
    fn tsf_wine_compat_requires_tsf_and_win64() {
        let fixture = Fixture::new("compat");
        let env = fixture.env();
        assert_eq!(
            error_of(plan(&["--tsf-wine-compat", "--arch", "win64"], &env)),
            "--tsf-wine-compat requires TSF"
        );
        assert_eq!(
            error_of(plan(
                &["--tsf-wine-compat", "--ime-type", "tsf", "--arch", "32"],
                &env
            )),
            "--tsf-wine-compat requires Win64"
        );
        fixture.write_pe("windows/syswow64/AbsTip.ime", PE32);
        assert_eq!(
            error_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tsf-wine-compat",
                    "--tip-dll",
                    r"C:\windows\syswow64\AbsTip.ime"
                ],
                &env
            )),
            "--tsf-wine-compat requires Win64"
        );
        assert_eq!(
            error_of(plan(
                &[
                    "--ime-type",
                    "tsf",
                    "--tsf-wine-compat",
                    "--arch",
                    "wow64",
                    "--tip-dll",
                    r"C:\windows\syswow64\Absent.ime"
                ],
                &env
            )),
            "--tsf-wine-compat requires Win64"
        );
    }

    #[cfg(tsf_controls)]
    #[test]
    fn check_tsf_requires_explicit_arch_in_dual_mode() {
        let fixture = Fixture::new("check_tsf");
        let env = fixture.env();
        assert_eq!(
            error_of(plan(&["--check-tsf"], &env)),
            "--check-tsf requires --arch win64 or --arch wow64"
        );
        for (alias, arch) in [("32", Arch::Wow64), ("x64", Arch::Win64)] {
            let plan = plan(&["--arch", alias, "--check-tsf"], &env);
            assert!(is_check_tsf(&plan));
            assert_eq!(launch(plan).0, arch);
        }
        // No PE cross-check or registry scan runs for --check-tsf.
        assert!(is_check_tsf(&plan(
            &["--arch", "wow64", "--check-tsf", "--tsf-wine-compat"],
            &env
        )));
    }

    #[test]
    fn wine_libdir_derivation_order_and_validation() {
        let fixture = Fixture::new("libdir");
        let wine = fixture.install_wine("lib/wine");
        let loader = wine.join("bin/wine");
        let libdir = wine.join("lib/wine");

        // Nothing to derive.
        assert_eq!(
            launch(plan(&["--arch", "win64"], &fixture.env())),
            (Arch::Win64, false, None)
        );

        // Explicit WINE_LIBDIR wins and is validated.
        let explicit = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("WINE_LIBDIR", libdir.display().to_string().leak()),
        ]);
        assert_eq!(
            launch(plan(&["--arch", "win64"], &explicit)).2.as_deref(),
            Some(libdir.as_path())
        );
        for (raw, expected) in [
            ("relative/dir", "WINE_LIBDIR must be an absolute directory"),
            (
                "/nonexistent/lib",
                "WINE_LIBDIR must be an absolute directory",
            ),
        ] {
            let env = env_with(&[
                ("WINEPREFIX", &fixture.prefix.display().to_string()),
                ("WINE_LIBDIR", raw),
            ]);
            assert_eq!(error_of(plan(&["--arch", "win64"], &env)), expected);
        }

        // WINELOADER: absolute executable, then its canonical path.
        let loader_env = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("WINELOADER", loader.display().to_string().leak()),
        ]);
        assert_eq!(
            launch(plan(&["--arch", "win64"], &loader_env)).2.as_deref(),
            Some(libdir.as_path())
        );
        let link = fixture.root.join("wine-link");
        std::os::unix::fs::symlink(&loader, &link).unwrap();
        let link_env = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("WINELOADER", link.display().to_string().leak()),
        ]);
        assert_eq!(
            launch(plan(&["--arch", "win64"], &link_env)).2.as_deref(),
            Some(libdir.as_path())
        );
        for (raw, _) in [("wine", 0), ("/etc/hostname", 0)] {
            let env = env_with(&[
                ("WINEPREFIX", &fixture.prefix.display().to_string()),
                ("WINELOADER", raw),
            ]);
            assert_eq!(
                error_of(plan(&["--arch", "win64"], &env)),
                "WINELOADER must be an absolute executable path"
            );
        }
        let non_exec = fixture.root.join("loader.txt");
        std::fs::write(&non_exec, "x").unwrap();
        let non_exec_env = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("WINELOADER", non_exec.display().to_string().leak()),
        ]);
        assert_eq!(
            error_of(plan(&["--arch", "win64"], &non_exec_env)),
            "WINELOADER must be an absolute executable path"
        );

        // PATH discovery when WINELOADER is empty or absent.
        let path_env = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("PATH", wine.join("bin").display().to_string().leak()),
        ]);
        assert_eq!(
            launch(plan(&["--arch", "win64"], &path_env)).2.as_deref(),
            Some(libdir.as_path())
        );
        let no_wine = env_with(&[
            ("WINEPREFIX", &fixture.prefix.display().to_string()),
            ("PATH", "/nonexistent"),
        ]);
        assert_eq!(launch(plan(&["--arch", "win64"], &no_wine)).2, None);

        // Search order over lib layouts.
        for rel in ["lib64/wine", "lib/x86_64-linux-gnu/wine"] {
            let other = Fixture::new("libdir_layout");
            let wine = other.install_wine(rel);
            let env = env_with(&[
                ("WINEPREFIX", &other.prefix.display().to_string()),
                (
                    "WINELOADER",
                    wine.join("bin/wine").display().to_string().leak(),
                ),
            ]);
            assert_eq!(
                launch(plan(&["--arch", "win64"], &env)).2.as_deref(),
                Some(wine.join(rel).as_path())
            );
        }
        let loader_only = Fixture::new("libdir_loader_only");
        let wine = loader_only.install_wine("share/wine");
        let env = env_with(&[
            ("WINEPREFIX", &loader_only.prefix.display().to_string()),
            (
                "WINELOADER",
                wine.join("bin/wine").display().to_string().leak(),
            ),
        ]);
        assert_eq!(launch(plan(&["--arch", "win64"], &env)).2, None);
    }

    #[test]
    fn wow64_overrides_empty_or_win64_winearch_only() {
        let fixture = Fixture::new("winearch");
        let prefix = fixture.prefix.display().to_string();
        for (raw, expected) in [
            (None, true),
            (Some(""), true),
            (Some(" win64 "), true),
            (Some("wow64"), false),
            (Some("arm64"), false),
        ] {
            let mut pairs = vec![("WINEPREFIX", prefix.as_str())];
            let owned;
            if let Some(raw) = raw {
                owned = raw.to_owned();
                pairs.push(("WINEARCH", owned.as_str()));
            }
            let env = env_with(&pairs);
            assert_eq!(
                launch(plan(&["--arch", "wow64"], &env)).1,
                expected,
                "WINEARCH={raw:?}"
            );
        }
        let win64_env = env_with(&[("WINEPREFIX", prefix.as_str()), ("WINEARCH", "win64")]);
        assert!(!launch(plan(&["--arch", "win64"], &win64_env)).1);
        #[cfg(tsf_controls)]
        assert!(launch(plan(&["--arch", "wow64", "--check-tsf"], &fixture.env())).1);
    }

    #[test]
    fn apply_env_plan_exports_without_touching_wineprefix() {
        static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        struct EnvRestore(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                for (k, v) in &self.0 {
                    match v {
                        Some(val) => std::env::set_var(k, val),
                        None => std::env::remove_var(k),
                    }
                }
            }
        }
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _restore = EnvRestore(
            ["WINEPREFIX", "WINEARCH", "WINE_LIBDIR"]
                .into_iter()
                .map(|k| (k, std::env::var_os(k)))
                .collect(),
        );
        std::env::set_var("WINEPREFIX", "/sentinel/prefix");
        std::env::set_var("WINEARCH", "win64");
        std::env::remove_var("WINE_LIBDIR");
        apply_env_plan(None, false);
        assert!(std::env::var_os("WINE_LIBDIR").is_none());
        assert_eq!(std::env::var("WINEARCH").unwrap(), "win64");
        apply_env_plan(Some(Path::new("/opt/wine-staging/lib/wine")), true);
        assert_eq!(
            std::env::var("WINE_LIBDIR").unwrap(),
            "/opt/wine-staging/lib/wine"
        );
        assert_eq!(std::env::var("WINEARCH").unwrap(), "wow64");
        assert_eq!(std::env::var("WINEPREFIX").unwrap(), "/sentinel/prefix");
        std::env::set_var("WINEARCH", "win64");
        apply_env_plan(None, false);
        assert_eq!(std::env::var("WINEARCH").unwrap(), "win64");
    }

    #[test]
    fn parse_single_arch_validates_the_compiled_target() {
        assert_eq!(parse_arch("x86_64"), Ok(Arch::Win64));
        assert_eq!(parse_arch("32"), Ok(Arch::Wow64));
        assert!(parse_arch("arm")
            .unwrap_err()
            .contains("unsupported architecture"));

        let empty_env = EnvMap::new();
        let make_argv = |argv: &[&str]| -> Vec<String> {
            std::iter::once("ime_winelib_x64.dll")
                .chain(argv.iter().copied())
                .map(str::to_owned)
                .collect()
        };
        let serve = |argv: &[&str], env: &EnvMap, compiled| {
            match parse_single_arch_with(&make_argv(argv), env, compiled) {
                Ok(Some(LaunchMode::Serve(args))) => (args.arch, args.ime_path),
                other => panic!("expected Serve, got {other:?}"),
            }
        };
        let served = serve(&["--arch", "64"], &empty_env, Arch::Win64);
        assert_eq!(served.0, Some(Arch::Win64));
        assert_eq!(served.1, r"C:\Windows\system32\SogouPY.ime");
        assert_eq!(serve(&[], &empty_env, Arch::Win64).0, None);
        assert!(parse_single_arch_with(
            &make_argv(&["--arch", "win32", "--arch", "x86"]),
            &empty_env,
            Arch::Wow64
        )
        .unwrap_err()
        .contains("cannot be used multiple times"));
        assert_eq!(
            serve(&["--arch=x64", "--ime-path", r"C:\x.ime"], &empty_env, Arch::Win64).1,
            r"C:\x.ime"
        );
        let mismatch = |argv: &[&str], env: &EnvMap, compiled: Arch| {
            parse_single_arch_with(&make_argv(argv), env, compiled).unwrap_err()
        };
        assert!(mismatch(&["--arch", "wow64"], &empty_env, Arch::Win64)
            .contains("conflicts with this single-architecture win64 host"));
        assert!(mismatch(&["--arch=64"], &empty_env, Arch::Wow64)
            .contains("conflicts with this single-architecture wow64 host"));
        assert!(mismatch(&["--bogus"], &empty_env, Arch::Win64).contains("unexpected argument"));
        assert!(mismatch(&["--arch"], &empty_env, Arch::Win64).contains("requires a value"));

        // GRPC_IME_ARCH is validated fail-closed in single-architecture builds too.
        let env_wow64 = env_with(&[("GRPC_IME_ARCH", "wow64")]);
        let env_win64 = env_with(&[("GRPC_IME_ARCH", "win64")]);
        let env_bad = env_with(&[("GRPC_IME_ARCH", "arm")]);
        assert!(mismatch(&[], &env_wow64, Arch::Win64)
            .contains("conflicts with this single-architecture win64 host"));
        assert!(mismatch(&[], &env_win64, Arch::Wow64)
            .contains("conflicts with this single-architecture wow64 host"));
        assert!(mismatch(&[], &env_bad, Arch::Win64).contains("unsupported architecture"));
        assert_eq!(serve(&[], &env_win64, Arch::Win64).0, None);
        assert_eq!(serve(&["--arch", "win64"], &env_wow64, Arch::Win64).0, Some(Arch::Win64));

        let help = |argv: &[&str], compiled| {
            parse_single_arch_with(&make_argv(argv), &empty_env, compiled).unwrap()
        };
        assert!(help(&["--help"], Arch::Win64).is_none());
        assert!(help(&["--version"], Arch::Wow64).is_none());
        #[cfg(tsf_controls)]
        assert!(matches!(
            help(&["--arch", "wow64", "--check-tsf"], Arch::Wow64),
            Some(LaunchMode::CheckTsf)
        ));
        #[cfg(tsf_controls)]
        assert!(matches!(
            help(&["--check-tsf"], Arch::Win64),
            Some(LaunchMode::CheckTsf)
        ));
    }

    #[test]
    fn effective_argv_merges_environment_behind_explicit_options() {
        let env = env_with(&[
            ("GRPC_BIND_ADDR", "127.0.0.1:6000"),
            ("GRPC_IME_PATH", r"C:\env.ime"),
            ("GRPC_TIP_DLL", "env.dll"),
            ("GRPC_TSF_UI_LESS", "on"),
            ("GRPC_SHOW_WINDOW", "0"),
        ]);
        let argv = |parts: &[&str]| -> Vec<String> {
            std::iter::once("ime_winelib")
                .chain(parts.iter().copied())
                .map(str::to_owned)
                .collect()
        };
        let merged = effective_argv(&argv(&["--tip-dll", "cli.dll"]), &env).unwrap();
        assert!(!merged.contains(&"--tip-dll=env.dll".to_owned()));
        assert!(merged.contains(&"cli.dll".to_owned()));
        assert!(merged.contains(&"--ime-path=C:\\env.ime".to_owned()));
        assert!(merged.contains(&"--tsf-ui-less".to_owned()));
        assert!(!merged.contains(&"--show-window".to_owned()));
        assert!(merged.contains(&"--bind=127.0.0.1:6000".to_owned()));

        // Passing a CLI boolean switch alongside a truthy GRPC_* env must not duplicate it.
        let both_true = env_with(&[("GRPC_TSF_UI_LESS", "1"), ("GRPC_SHOW_WINDOW", "yes")]);
        match parse_launch(&argv(&["--tsf-ui-less", "--show-window"]), &both_true, None).unwrap() {
            Parsed::Mode { args, .. } => {
                assert!(args.tsf_ui_less);
                assert!(args.show_window);
            }
            Parsed::Help(_) => panic!("expected Mode"),
        }

        // Option values containing `--` or `--arch` via `=` parse cleanly and do
        // not trigger end-of-options or `--arch` detection.
        match parse_launch(
            &argv(&["--tip-name=--", "--ime-type", "tsf"]),
            &env_with(&[("GRPC_IME_TYPE", "imm")]),
            None,
        )
        .unwrap()
        {
            Parsed::Mode { args, .. } => {
                assert_eq!(args.tip_name.as_deref(), Some("--"));
                assert_eq!(args.ime_type, Backend::Tsf);
            }
            Parsed::Help(_) => panic!("expected Mode"),
        }
        match parse_launch(&argv(&["--tip-name=--arch"]), &EnvMap::new(), None).unwrap() {
            Parsed::Mode { args, .. } => assert_eq!(args.tip_name.as_deref(), Some("--arch")),
            Parsed::Help(_) => panic!("expected Mode"),
        }

        // Env options are injected before `--`, so a bare `--` parses cleanly.
        match parse_launch(&argv(&["--"]), &env, None).unwrap() {
            Parsed::Mode { args, .. } => {
                assert_eq!(args.tip_dll.as_deref(), Some("env.dll"));
                assert!(args.tsf_ui_less);
            }
            Parsed::Help(_) => panic!("expected Mode"),
        }
        let after_dd = effective_argv(&argv(&["--", "--tip-dll"]), &env).unwrap();
        let dd_idx = after_dd.iter().position(|s| s == "--").unwrap();
        let env_idx = after_dd
            .iter()
            .position(|s| s == "--tip-dll=env.dll")
            .unwrap();
        assert!(env_idx < dd_idx);

        // `--help` / `--version` take precedence over invalid GRPC_* env or trailing args.
        let bad_bool = env_with(&[("GRPC_SHOW_WINDOW", "maybe")]);
        assert!(matches!(
            parse_launch(&argv(&["--help"]), &bad_bool, None).unwrap(),
            Parsed::Help(_)
        ));
        assert!(matches!(
            parse_launch(&argv(&["--version"]), &bad_bool, None).unwrap(),
            Parsed::Help(_)
        ));
        assert!(matches!(
            parse_launch(&argv(&["--help", "--arch"]), &bad_bool, None).unwrap(),
            Parsed::Help(_)
        ));
        assert!(matches!(
            parse_launch(&argv(&["--tip-name", "foo", "--help"]), &bad_bool, None).unwrap(),
            Parsed::Help(_)
        ));
        // A leading-hyphen token right after a value option is not swallowed by
        // `effective_argv`, so clap reports the missing value instead of env noise.
        assert!(parse_launch(&argv(&["--tip-name", "--help"]), &bad_bool, None)
            .unwrap_err()
            .contains("--tip-name"));

        assert_eq!(
            effective_argv(&argv(&["--tip-dll"]), &env).unwrap_err(),
            "--tip-dll requires a value"
        );
        assert_eq!(
            effective_argv(&argv(&["--arch"]), &env).unwrap_err(),
            "--arch requires a value (win64 or wow64)"
        );
        assert_eq!(
            effective_argv(&argv(&[]), &bad_bool).unwrap_err(),
            "invalid boolean value for GRPC_SHOW_WINDOW: \"maybe\""
        );
    }

    #[test]
    fn quoted_and_env_expanded_system32_paths_fallback_to_syswow64() {
        let fixture = Fixture::new("quoted-syswow64");
        fixture.write_pe("windows/syswow64/QQPinyin.ime", PE32);
        let quoted = r#""C:\Windows\system32\QQPinyin.ime""#;
        let expanded = r"%SystemRoot%\system32\QQPinyin.ime";
        assert_eq!(
            launch(plan(&["--ime-path", quoted], &fixture.env())).0,
            Arch::Wow64
        );
        assert_eq!(
            launch(plan(&["--ime-path", expanded], &fixture.env())).0,
            Arch::Wow64
        );
        // When system32 also holds a PE64 file, explicit --arch wow64 must still
        // honor WoW64 redirection for quoted and %SystemRoot% paths.
        fixture.write_pe("windows/system32/QQPinyin.ime", PE64);
        assert_eq!(
            launch(plan(&["--arch", "wow64", "--ime-path", quoted], &fixture.env())).0,
            Arch::Wow64
        );
        assert_eq!(
            launch(plan(&["--arch", "wow64", "--ime-path", expanded], &fixture.env())).0,
            Arch::Wow64
        );
    }
}
