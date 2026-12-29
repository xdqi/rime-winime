//! Opt-in Wine compatibility for the two TSF factories which abort in Wine 12-rc3.
//! Only the in-process TIP uses these bindings. Do not change Wine's loader,
//! the system MSCTF image, or the DLLs on disk.
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::{size_of, transmute};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use windows::core::{s, w, Interface, GUID, HRESULT, PCSTR};
use windows::Win32::Foundation::{
    FreeLibrary, BOOLEAN, E_POINTER, E_UNEXPECTED, FARPROC, HMODULE, S_OK,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Diagnostics::Debug::{
    ImageDirectoryEntryToData, IMAGE_DIRECTORY_ENTRY_IAT,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleExW, GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{VirtualProtect, PAGE_PROTECTION_FLAGS, PAGE_READWRITE};
use windows::Win32::System::ProcessStatus::{K32GetModuleInformation, MODULEINFO};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, ITfCategoryMgr, ITfLangBarItemMgr, ITfThreadMgr,
};

use super::tip_policy::{GOOGLE_JA, WETYPE};

thread_local! {
    // Never move COM interfaces between the STA workers.
    static LANGUAGE_BAR: RefCell<Option<ITfLangBarItemMgr>> = const { RefCell::new(None) };
}

unsafe extern "system" fn category(out: *mut *mut c_void) -> HRESULT {
    let Some(out) = out.as_mut() else {
        return E_POINTER;
    };
    *out = std::ptr::null_mut();
    match CoCreateInstance::<_, ITfCategoryMgr>(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER) {
        Ok(mgr) => {
            *out = mgr.into_raw();
            S_OK
        }
        Err(e) => e.code(),
    }
}

unsafe extern "system" fn language_bar(out: *mut *mut c_void) -> HRESULT {
    let Some(out) = out.as_mut() else {
        return E_POINTER;
    };
    *out = std::ptr::null_mut();
    let mgr = LANGUAGE_BAR
        .try_with(|slot| slot.try_borrow().ok()?.clone())
        .ok()
        .flatten();
    if let Some(mgr) = mgr {
        *out = mgr.into_raw();
        S_OK
    } else {
        E_UNEXPECTED
    }
}

// WeType resolves the factories dynamically from the *system* MSCTF handle.
// Keep that handle and all other lookups intact, including ordinal requests.
static MSCTF: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn wetype_lookup(module: HMODULE, name: PCSTR) -> FARPROC {
    if module.0 as usize == MSCTF.load(Ordering::Acquire) && (name.0 as usize) > u16::MAX as usize {
        let factory = match name.as_bytes() {
            b"TF_CreateCategoryMgr" => Some(category as *const ()),
            b"TF_CreateLangBarItemMgr" => Some(language_bar as *const ()),
            _ => None,
        };
        if let Some(factory) = factory {
            return transmute::<*const (), FARPROC>(factory);
        }
    }
    GetProcAddress(module, name)
}

// The DLL image is shared across STAs. Keep a loader reference and restore
// the bindings only after the last TIP on this image has been deactivated.
struct Imports {
    module: usize,
    users: usize,
    slots: Vec<(usize, usize, usize)>,
}
static ACTIVE: Mutex<Vec<Imports>> = Mutex::new(Vec::new());

pub(super) struct Factories {
    module: usize,
}

pub(super) fn is_x64_wine() -> bool {
    cfg!(target_arch = "x86_64")
        && unsafe {
            GetModuleHandleW(w!("ntdll.dll"))
                .is_ok_and(|ntdll| GetProcAddress(ntdll, s!("wine_get_version")).is_some())
        }
}

impl Factories {
    pub(super) unsafe fn attach(clsid: GUID, manager: &ITfThreadMgr) -> Result<Self, String> {
        if !is_x64_wine() {
            return Err("TSF Wine compatibility requires x64 Wine".into());
        }
        let name = match clsid {
            WETYPE => w!("wetype_tip_core.dll"),
            GOOGLE_JA => w!("GoogleIMEJaTIP64.dll"),
            _ => {
                return Err(
                    "TSF Wine compatibility is only for WeType and Google Japanese Input".into(),
                )
            }
        };
        let bar: ITfLangBarItemMgr = manager.cast().map_err(|e| e.to_string())?;
        let mut module = HMODULE::default();
        GetModuleHandleExW(0, name, &mut module)
            .map_err(|e| format!("TIP module {name:?}: {e}"))?;
        let key = module.0 as usize;
        let mut active = ACTIVE.lock().unwrap();
        if let Some(entry) = active.iter_mut().find(|e| e.module == key) {
            entry.users += 1;
        } else {
            match Imports::bind(module, clsid) {
                Ok(entry) => active.push(entry),
                Err(e) => {
                    drop(active);
                    let _ = FreeLibrary(module);
                    return Err(e);
                }
            }
        }
        drop(active);
        LANGUAGE_BAR.with(|slot| slot.replace(Some(bar)));
        Ok(Self { module: key })
    }
}

impl Drop for Factories {
    fn drop(&mut self) {
        LANGUAGE_BAR.with(|slot| slot.take());
        let mut active = ACTIVE.lock().unwrap();
        if let Some(i) = active.iter().position(|e| e.module == self.module) {
            active[i].users -= 1;
            if active[i].users == 0 {
                active.swap_remove(i).restore();
            }
        }
        drop(active);
        unsafe {
            let _ = FreeLibrary(HMODULE(self.module as *mut c_void));
        }
    }
}

impl Imports {
    // Called only for a loaded, referenced x64 TIP, serialized under ACTIVE.
    unsafe fn bind(module: HMODULE, clsid: GUID) -> Result<Self, String> {
        let msctf = GetModuleHandleW(w!("msctf.dll")).map_err(|e| e.to_string())?;
        let kernel = GetModuleHandleW(w!("kernel32.dll")).map_err(|e| e.to_string())?;
        let mut info = MODULEINFO::default();
        K32GetModuleInformation(
            GetCurrentProcess(),
            module,
            &mut info,
            size_of::<MODULEINFO>() as u32,
        )
        .ok()
        .map_err(|e| e.to_string())?;
        let mut bytes = 0;
        let table =
            ImageDirectoryEntryToData(module.0, BOOLEAN(1), IMAGE_DIRECTORY_ENTRY_IAT, &mut bytes)
                as usize;
        let end = table
            .checked_add(bytes as usize)
            .ok_or("invalid TIP import size")?;
        let base = module.0 as usize;
        if table < base
            || end - base > info.SizeOfImage as usize
            || !table.is_multiple_of(size_of::<usize>())
            || bytes == 0
            || !bytes.is_multiple_of(8)
        {
            return Err("invalid TIP import directory".into());
        }
        let mut entry = Self {
            module: base,
            users: 1,
            slots: Vec::new(),
        };
        let imports = if clsid == WETYPE {
            MSCTF.store(msctf.0 as usize, Ordering::Release);
            vec![(
                GetProcAddress(kernel, s!("GetProcAddress")),
                wetype_lookup as *const (),
            )]
        } else {
            vec![
                (
                    GetProcAddress(msctf, s!("TF_CreateCategoryMgr")),
                    category as *const (),
                ),
                (
                    GetProcAddress(msctf, s!("TF_CreateLangBarItemMgr")),
                    language_bar as *const (),
                ),
            ]
        };
        for (original, host) in imports {
            let original = original.ok_or("TSF import unavailable")? as usize;
            let mut found = (table..end)
                .step_by(size_of::<usize>())
                .filter(|&addr| (addr as *const usize).read() == original);
            let slot = found
                .next()
                .ok_or("TIP does not import the expected factory or resolver")?;
            if found.next().is_some() {
                return Err("ambiguous TIP factory binding".into());
            }
            entry.slots.push((slot, original, host as usize));
        }
        for &(slot, original, host) in &entry.slots {
            if let Err(e) = Self::replace(slot, original, host) {
                entry.restore();
                return Err(e);
            }
        }
        Ok(entry)
    }

    // Only ever change pointer-sized, validated import data, not code pages.
    unsafe fn replace(slot: usize, from: usize, to: usize) -> Result<(), String> {
        let ptr = slot as *mut usize;
        let mut protection = PAGE_PROTECTION_FLAGS::default();
        VirtualProtect(
            ptr.cast(),
            size_of::<usize>(),
            PAGE_READWRITE,
            &mut protection,
        )
        .map_err(|e| e.to_string())?;
        let result = AtomicUsize::from_ptr(ptr).compare_exchange(
            from,
            to,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        VirtualProtect(
            ptr.cast(),
            size_of::<usize>(),
            protection,
            &mut PAGE_PROTECTION_FLAGS::default(),
        )
        .map_err(|e| e.to_string())?;
        result
            .map(|_| ())
            .map_err(|_| "TIP import changed during binding".into())
    }

    fn restore(&self) {
        for &(slot, original, host) in self.slots.iter().rev() {
            // A failed partial installation may not have changed every slot.
            unsafe {
                if AtomicUsize::from_ptr(slot as *mut usize).load(Ordering::Acquire) == host {
                    if let Err(e) = Self::replace(slot, host, original) {
                        tracing::error!("could not release TSF factory binding: {e}");
                    }
                }
            }
        }
    }
}
