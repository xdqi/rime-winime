//! Native x64 Wine factory adapter for the two explicitly opted-in TIPs.
//! Keep the same checked binding lifetime as the Windows EXE. A COM face
//! belongs to its worker, never to the shared image registration.
use super::*;
use std::ffi::CStr;
use std::mem::size_of;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

#[path = "../../../src/win_tsf/wine_compat/imports.rs"]
mod imports;
use imports::Imports;

thread_local! {
    static BAR: RefCell<Option<Rc<com::ITfLangBarItemMgr>>> = const { RefCell::new(None) };
}
const POINTER: i32 = 0x80004003u32 as i32;
const UNEXPECTED: i32 = 0x8000ffffu32 as i32;

#[winelib::callback]
unsafe fn category(out: Out) -> i32 {
    let Some(out) = out.as_mut() else {
        return POINTER;
    };
    *out = ptr::null_mut();
    if !winelib::thread::active() {
        return UNEXPECTED;
    }
    match create::<com::ITfCategoryMgr>(profile::CATEGORY_MGR) {
        Ok(mgr) => {
            *out = mgr.into_raw();
            0
        }
        Err(hr) => hr,
    }
}

#[winelib::callback]
unsafe fn language_bar(out: Out) -> i32 {
    let Some(out) = out.as_mut() else {
        return POINTER;
    };
    *out = ptr::null_mut();
    let bar = BAR
        .try_with(|b| b.try_borrow().ok()?.clone())
        .ok()
        .flatten();
    let Some(bar) = bar else { return UNEXPECTED };
    *out = (*bar).clone().into_raw();
    0
}

// A vendor thread may also look up unrelated exports. Forward directly to
// Wine on the calling Windows thread without entering the application STA.
type Lookup = unsafe extern "win64" fn(w::HMODULE, w::PCSTR) -> w::FARPROC;
static LOOKUP: OnceLock<Lookup> = OnceLock::new();
static MSCTF: AtomicUsize = AtomicUsize::new(0);

#[winelib::callback]
unsafe fn wetype_lookup(module: w::HMODULE, name: w::PCSTR) -> w::FARPROC {
    if module as usize == MSCTF.load(Ordering::Acquire) && name as usize > u16::MAX as usize {
        let factory = match CStr::from_ptr(name.cast()).to_bytes() {
            b"TF_CreateCategoryMgr" => Some(category as *const ()),
            b"TF_CreateLangBarItemMgr" => Some(language_bar as *const ()),
            _ => None,
        };
        if let Some(factory) = factory {
            return std::mem::transmute::<*const (), w::FARPROC>(factory);
        }
    }
    LOOKUP.get()?(module, name)
}

pub(super) struct Factories(w::HMODULE);
impl Factories {
    pub(super) unsafe fn attach(clsid: u128, host: &com::ComObject<Host>) -> Result<Self, String> {
        let name = match clsid {
            WETYPE => winelib::w!("wetype_tip_core.dll"),
            GOOGLE_JA => winelib::w!("GoogleIMEJaTIP64.dll"),
            _ => return Err("unsupported Wine TSF compatibility profile".into()),
        };
        let bar = host
            .cast::<com::ITfLangBarItemMgr>()
            .map_err(|e| format!("TIP language bar: {e:#x}"))?;
        if BAR.with(|b| b.borrow().is_some()) {
            return Err("a TIP already owns this STA's language bar".into());
        }
        let mut module = ptr::null_mut();
        if w::GetModuleHandleExW(0, name, &mut module) == 0 {
            return Err(format!("TIP compatibility module: {}", w::GetLastError()));
        }
        if let Err(e) = Imports::acquire(module as usize, clsid == WETYPE) {
            w::FreeLibrary(module);
            return Err(e);
        }
        BAR.with(|b| b.replace(Some(Rc::new(bar))));
        Ok(Self(module))
    }
}
impl Drop for Factories {
    fn drop(&mut self) {
        drop(BAR.with(|b| b.take()));
        Imports::release(self.0 as usize);
        unsafe { w::FreeLibrary(self.0) };
    }
}

unsafe fn protect(slot: usize, flags: u32) -> Result<u32, String> {
    let mut old = 0;
    if w::VirtualProtect(slot as Obj, size_of::<usize>(), flags, &mut old) == 0 {
        return Err(format!("TIP import protection: {}", w::GetLastError()));
    }
    Ok(old)
}

unsafe fn import_directory(module: usize) -> Result<(usize, usize, usize), String> {
    const IMAGE_DIRECTORY_ENTRY_IAT: u16 = 12;
    let mut info = w::MODULEINFO::default();
    if w::K32GetModuleInformation(
        w::GetCurrentProcess(),
        module as w::HMODULE,
        &mut info,
        size_of::<w::MODULEINFO>() as u32,
    ) == 0
        || info.lpBaseOfDll as usize != module
    {
        return Err("unavailable TIP image bounds".into());
    }
    let mut bytes = 0;
    let table =
        w::ImageDirectoryEntryToData(module as Obj, 1, IMAGE_DIRECTORY_ENTRY_IAT, &mut bytes);
    Ok((table as usize, bytes as usize, info.SizeOfImage as usize))
}

unsafe fn factory_imports(wetype: bool) -> Result<Vec<(Option<usize>, usize)>, String> {
    let msctf = w::GetModuleHandleW(winelib::w!("msctf.dll"));
    if msctf.is_null() {
        return Err("MSCTF is not loaded".into());
    }
    if wetype {
        let kernel = w::GetModuleHandleW(winelib::w!("kernel32.dll"));
        let original = w::GetProcAddress(kernel, c"GetProcAddress".as_ptr().cast())
            .ok_or("Wine resolver unavailable")?;
        let lookup = std::mem::transmute::<unsafe extern "win64" fn() -> isize, Lookup>(original);
        if !std::ptr::fn_addr_eq(*LOOKUP.get_or_init(|| lookup), lookup) {
            return Err("Wine resolver changed".into());
        }
        MSCTF.store(msctf as usize, Ordering::Release);
        Ok(vec![(
            Some(original as usize),
            wetype_lookup as *const () as usize,
        )])
    } else {
        let find = |name: &CStr| w::GetProcAddress(msctf, name.as_ptr().cast()).map(|f| f as usize);
        Ok(vec![
            (
                find(c"TF_CreateCategoryMgr"),
                category as *const () as usize,
            ),
            (
                find(c"TF_CreateLangBarItemMgr"),
                language_bar as *const () as usize,
            ),
        ])
    }
}
