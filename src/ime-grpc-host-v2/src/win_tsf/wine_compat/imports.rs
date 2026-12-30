//! Lifetime and checked import data shared by the Windows and native Winelib
//! adapters. Each caller holds its own reference to the loaded TIP image.
use std::mem::size_of;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

// The DLL image is shared across STAs. Keep a loader reference and restore
// the bindings only after the last TIP on this image has been deactivated.
pub(super) struct Imports {
    module: usize,
    users: usize,
    slots: Vec<(usize, usize, usize)>,
}
static ACTIVE: Mutex<Vec<Imports>> = Mutex::new(Vec::new());

impl Imports {
    pub(super) unsafe fn acquire(module: usize, wetype: bool) -> Result<(), String> {
        let mut active = ACTIVE.lock().unwrap();
        if let Some(entry) = active.iter_mut().find(|e| e.module == module) {
            entry.users += 1;
        } else {
            active.push(Self::bind(module, wetype)?);
        }
        Ok(())
    }

    pub(super) fn release(module: usize) {
        let mut active = ACTIVE.lock().unwrap();
        if let Some(i) = active.iter().position(|e| e.module == module) {
            active[i].users -= 1;
            if active[i].users == 0 {
                active.swap_remove(i).restore();
            }
        }
    }

    unsafe fn bind(module: usize, wetype: bool) -> Result<Self, String> {
        let (table, bytes, image_size) = super::import_directory(module)?;
        let end = table.checked_add(bytes).ok_or("invalid TIP import size")?;
        let base = module;
        if table < base
            || end - base > image_size
            || !table.is_multiple_of(size_of::<usize>())
            || bytes == 0
            || !bytes.is_multiple_of(size_of::<usize>())
        {
            return Err("invalid TIP import directory".into());
        }
        let mut entry = Self {
            module: base,
            users: 1,
            slots: Vec::new(),
        };
        let imports = super::factory_imports(wetype)?;
        for (original, host) in imports {
            let original = original.ok_or("TSF import unavailable")?;
            let mut found = (table..end)
                .step_by(size_of::<usize>())
                .filter(|&addr| (addr as *const usize).read() == original);
            let slot = found
                .next()
                .ok_or("TIP does not import the expected factory or resolver")?;
            if found.next().is_some() {
                return Err("ambiguous TIP factory binding".into());
            }
            entry.slots.push((slot, original, host));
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
        let protection = super::protect(slot, 4)?; // PAGE_READWRITE
        let result = AtomicUsize::from_ptr(ptr).compare_exchange(
            from,
            to,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        super::protect(slot, protection)?;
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
                        eprintln!("could not release TSF factory binding: {e}");
                    }
                }
            }
        }
    }
}
