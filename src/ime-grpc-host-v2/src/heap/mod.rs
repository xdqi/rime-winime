//! Process-local Wine heap routing for the matching Winelib companion only.
//! The reactor stays entirely on Linux. No Windows work may be started until
//! this owner-thread operation returns. Nothing here supports live detach.
mod arena;
use arena::Arena;
use ime_companion_abi as abi;
use retour::GenericDetour;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::sync::OnceLock;
use std::{ptr, sync::RwLock};

type P = *mut c_void;
type Alloc = unsafe extern "system" fn(P, u32, usize) -> P;
type Free = unsafe extern "system" fn(P, u32, P) -> u8;
type Size = unsafe extern "system" fn(P, u32, P) -> usize;
type Realloc = unsafe extern "system" fn(P, u32, P, usize) -> P;
type Create = unsafe extern "system" fn(u32, P, usize, usize, P, P) -> P;
type Destroy = unsafe extern "system" fn(P) -> P;
type Walk = unsafe extern "system" fn(P, P) -> i32;
type GetInfo = unsafe extern "system" fn(P, u32, P, P, P) -> u8;
type SetValue = unsafe extern "system" fn(P, u32, P, P) -> u8;
type SetFlags = unsafe extern "system" fn(P, u32, P, u32, u32) -> u8;
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleExA(flags: u32, address: *const u8, module: *mut P) -> i32;
    fn GetProcessHeap() -> P;
    fn TerminateProcess(handle: P, status: u32) -> i32;
    fn GetModuleHandleA(name: *const u8) -> P;
    fn GetProcAddress(module: P, name: *const u8) -> P;
    fn TlsGetValue(n: u32) -> P;
    fn TlsSetValue(n: u32, p: P) -> i32;
    fn GetLastError() -> u32;
    fn SetLastError(e: u32);
}
#[link(name = "ntdll")]
extern "system" {
    fn RtlSetLastWin32ErrorAndNtStatusFromNtStatus(status: i32);
    fn RtlLockHeap(h: P) -> u8;
    fn RtlUnlockHeap(h: P) -> u8;
    fn RtlDllShutdownInProgress() -> u8;
}
struct Hooks {
    arena: Arena,
    process: usize,
    cutoff: usize,
    alloc: GenericDetour<Alloc>,
    free: GenericDetour<Free>,
    resize: GenericDetour<Realloc>,
    size: GenericDetour<Size>,
    create: GenericDetour<Create>,
    destroy: GenericDetour<Destroy>,
    validate: GenericDetour<Free>,
    walk: GenericDetour<Walk>,
    info: GenericDetour<GetInfo>,
    value: GenericDetour<SetValue>,
    flags: GenericDetour<SetFlags>,
}
static HOOKS: OnceLock<Hooks> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static ROUTED: AtomicUsize = AtomicUsize::new(0);
static FALLBACK: AtomicUsize = AtomicUsize::new(0);
const ZERO: u32 = 8;
const IN_PLACE: u32 = 16;
const NO_SERIALIZE: u32 = 1;
const INVALID_PARAMETER: i32 = 0xc000000du32 as i32;
const NO_MEMORY: i32 = 0xc0000017u32 as i32;

// Only ordinary private heaps observed from creation are eligible. Slots are
// recycled after a successful retirement; excess heaps simply remain native.
// Readers cover managed operations, not native frees, lookups or resizes.
#[derive(Clone, Copy)]
struct Owner {
    handle: usize,
    retiring: bool,
}
const EMPTY: Owner = Owner {
    handle: 0,
    retiring: false,
};
type Owners = [Owner; 128];
static OWNERS: RwLock<Owners> = RwLock::new([EMPTY; 128]);
static PINS: [AtomicUsize; 128] = [const { AtomicUsize::new(0) }; 128];

// During process shutdown an abruptly terminated thread may have left a
// lock held. Never wait indefinitely or forward an unverified arena pointer.
unsafe fn read_owners() -> std::sync::RwLockReadGuard<'static, Owners> {
    if RtlDllShutdownInProgress() != 0 {
        OWNERS.try_read().unwrap_or_else(|_| fatal())
    } else {
        OWNERS.read().unwrap_or_else(|_| fatal())
    }
}
unsafe fn write_owners() -> std::sync::RwLockWriteGuard<'static, Owners> {
    if RtlDllShutdownInProgress() != 0 {
        OWNERS.try_write().unwrap_or_else(|_| fatal())
    } else {
        OWNERS.write().unwrap_or_else(|_| fatal())
    }
}

struct Pin(&'static AtomicUsize);
impl Drop for Pin {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Release);
    }
}

fn fatal() -> ! {
    // Never invoke CRT exit handlers through a partially installed table.
    unsafe {
        TerminateProcess(usize::MAX as P, 1);
    }
    std::process::abort()
}
fn hooks() -> &'static Hooks {
    HOOKS.get().unwrap_or_else(|| fatal())
}

impl Hooks {
    // A recursion guard suppresses new diversion, never ownership checks.
    unsafe fn enter(&self) -> P {
        let saved = TlsGetValue(self.arena.guard);
        if TlsSetValue(self.arena.guard, ptr::null_mut()) == 0 {
            fatal();
        }
        saved
    }
    unsafe fn leave(&self, saved: P, err: u32) {
        if TlsSetValue(self.arena.guard, saved) == 0 {
            fatal();
        }
        SetLastError(err);
    }
    fn admits(&self, h: P, owners: &[Owner]) -> bool {
        !h.is_null()
            && (h as usize == self.process
                || owners.iter().any(|o| o.handle == h as usize && !o.retiring))
    }
    // Respect application HeapLock. Never wait for a native heap while
    // holding the registry: a heap owner may itself need the registry.
    // As with Windows, callers must not destroy a heap still in use.
    unsafe fn access<T>(&self, h: P, f: u32, op: impl FnOnce() -> Option<T>) -> Option<T> {
        // The slot cannot be retired between lookup and native unlock. A
        // concurrent destroy fails rather than blocking a caller of HeapLock.
        let _pin = if h as usize == self.process {
            None
        } else {
            let owners = read_owners();
            let index = owners
                .iter()
                .position(|o| !h.is_null() && o.handle == h as usize && !o.retiring)?;
            let count = &PINS[index];
            count.fetch_add(1, Relaxed);
            Some(Pin(count))
        };
        let lock = f & NO_SERIALIZE == 0 && RtlDllShutdownInProgress() == 0;
        if lock && RtlLockHeap(h) == 0 {
            return None;
        }
        let result = {
            let _owners = read_owners();
            op()
        };
        if lock && RtlUnlockHeap(h) == 0 {
            fatal();
        }
        result
    }
    unsafe fn managed<T>(&self, h: P, f: u32, op: impl FnOnce(bool) -> Option<T>) -> Option<T> {
        let err = GetLastError();
        let saved = self.enter();
        let result = self.access(h, f, || {
            op(!saved.is_null() && ACTIVE.load(Acquire) && RtlDllShutdownInProgress() == 0)
        });
        self.leave(saved, err);
        if result.is_none() {
            RtlSetLastWin32ErrorAndNtStatusFromNtStatus(INVALID_PARAMETER);
        }
        result
    }
}
unsafe extern "system" fn alloc(h: P, f: u32, n: usize) -> P {
    let t = hooks();
    if n > 0
        && n <= t.cutoff
        && f & !ZERO == 0
        && ACTIVE.load(Acquire)
        && RtlDllShutdownInProgress() == 0
    {
        let err = GetLastError();
        let saved = t.enter();
        let mut p = ptr::null_mut();
        if !saved.is_null() {
            if let Some(q) = t.access(h, f, || {
                ACTIVE
                    .load(Acquire)
                    .then(|| t.arena.allocate(h, n, f & ZERO != 0))
            }) {
                p = q;
                if p.is_null() {
                    FALLBACK.fetch_add(1, Relaxed);
                } else {
                    ROUTED.fetch_add(1, Relaxed);
                }
            }
        }
        t.leave(saved, err);
        if !p.is_null() {
            return p;
        }
    }
    t.alloc.call(h, f, n)
}
unsafe extern "system" fn free(h: P, f: u32, p: P) -> u8 {
    let t = hooks();
    if !t.arena.contains(p) {
        return t.free.call(h, f, p);
    }
    t.managed(h, f, |_| t.arena.free(h, p).then_some(()))
        .is_some() as u8
}
unsafe extern "system" fn size(h: P, f: u32, p: P) -> usize {
    let t = hooks();
    if !t.arena.contains(p) {
        return t.size.call(h, f, p);
    }
    t.managed(h, f, |_| t.arena.size(h, p))
        .unwrap_or(usize::MAX)
}
unsafe extern "system" fn resize(h: P, f: u32, p: P, n: usize) -> P {
    let t = hooks();
    if !t.arena.contains(p) {
        // Special flags (including HEAP_GENERATE_EXCEPTIONS) already
        // disqualify the nested allocation. Never carry our TLS guard across
        // an operation that can raise a Windows exception.
        if f & !ZERO != 0 || n > t.cutoff || n == 0 {
            return t.resize.call(h, f, p, n);
        }
        // Wine's native resize may call RtlAllocateHeap internally. A native
        // block must remain native even when shrinking below the cutoff.
        let err = GetLastError();
        let saved = t.enter();
        SetLastError(err);
        let result = t.resize.call(h, f, p, n);
        t.leave(saved, GetLastError());
        return result;
    }
    let q = t.managed(h, f, |allow| {
        if f & !(ZERO | NO_SERIALIZE | IN_PLACE) != 0 || t.arena.size(h, p).is_none() {
            return None;
        }
        Some(t.arena.resize(h, p, n, f, allow))
    });
    if q == Some(ptr::null_mut()) {
        RtlSetLastWin32ErrorAndNtStatusFromNtStatus(NO_MEMORY);
    }
    q.unwrap_or(ptr::null_mut())
}
unsafe extern "system" fn create(f: u32, a: P, n: usize, c: usize, l: P, r: P) -> P {
    let t = hooks();
    let h = t.create.call(f, a, n, c, l, r);
    if !h.is_null()
        && ACTIVE.load(Acquire)
        && f & !2 == 0 // Wine adds HEAP_GROWABLE when total_size is zero.
        && a.is_null()
        && n == 0
        && l.is_null()
        && r.is_null()
    {
        let err = GetLastError();
        let saved = t.enter();
        if !saved.is_null() {
            let mut owners = write_owners();
            if !owners.iter().any(|o| o.handle == h as usize) {
                if let Some(o) = owners.iter_mut().find(|o| o.handle == 0) {
                    o.handle = h as usize;
                }
            }
        }
        t.leave(saved, err);
    }
    h
}
unsafe extern "system" fn destroy(h: P) -> P {
    let t = hooks();
    if h.is_null() || h as usize == t.process {
        return t.destroy.call(h);
    }
    let err = GetLastError();
    let saved = t.enter();
    let slot = {
        let mut owners = write_owners();
        let i = owners.iter().position(|o| o.handle == h as usize);
        if let Some(i) = i {
            if owners[i].retiring || PINS[i].load(Acquire) != 0 {
                t.leave(saved, err);
                return h;
            }
            owners[i].retiring = true;
        }
        i
    };
    // Do not hold the registry across Wine calls. If the handle is reused
    // before retirement completes the new heap stays native.
    SetLastError(err);
    let result = t.destroy.call(h);
    let err = GetLastError();
    if let Some(i) = slot {
        let mut owners = write_owners();
        if result.is_null() {
            t.arena.reclaim(h);
            owners[i] = EMPTY;
        } else {
            owners[i].retiring = false;
        }
    }
    t.leave(saved, err);
    result
}
unsafe extern "system" fn validate(h: P, f: u32, p: P) -> u8 {
    let t = hooks();
    if !p.is_null() {
        if !t.arena.contains(p) {
            return t.validate.call(h, f, p);
        }
        return t.managed(h, f, |_| t.arena.size(h, p)).is_some() as u8;
    }
    if t.validate.call(h, f, p) == 0 {
        return 0;
    }
    let owners = write_owners();
    (!t.admits(h, &*owners)
        || t.arena
            .blocks(h, ptr::null_mut())
            .all(|q| t.arena.size(h, q).is_some())) as u8
}

// Wine 12.0-rc3's RtlWalkHeap layout differs from PROCESS_HEAP_ENTRY on
// x64. Return ordinary busy entries after the last native entry. Never
// pass a synthetic cursor back into the native walker.
#[repr(C)]
struct WalkEntry {
    data: P,
    len: usize,
    overhead: u8,
    region: u8,
    flags: u16,
    details: [usize; if usize::BITS == 64 { 3 } else { 4 }],
}
unsafe extern "system" fn walk(h: P, p: P) -> i32 {
    const END: i32 = 0x8000001au32 as i32;
    if p.is_null() {
        return INVALID_PARAMETER;
    }
    let t = hooks();
    let entry = p.cast::<WalkEntry>();
    let cursor = (*entry).data;
    let managed = t.arena.contains(cursor);
    if !managed {
        let status = t.walk.call(h, p);
        if status != END {
            return status;
        }
    }
    let owners = write_owners();
    if !t.admits(h, &*owners) {
        return END;
    }
    if managed && t.arena.size(h, cursor).is_none() {
        return INVALID_PARAMETER;
    }
    let after = if managed { cursor } else { ptr::null_mut() };
    let Some(data) = t.arena.blocks(h, after).next() else {
        return END;
    };
    let Some(len) = t.arena.size(h, data) else {
        return INVALID_PARAMETER;
    };
    entry.write(WalkEntry {
        data,
        len,
        overhead: 16,
        region: 0,
        flags: 0x4011,
        details: Default::default(),
    });
    0
}
// HEAP_ADD_USER_INFO allocations never enter the arena. Match Wine's
// behavior for ordinary blocks without reading a native heap header.
unsafe extern "system" fn info(h: P, f: u32, p: P, a: P, b: P) -> u8 {
    let t = hooks();
    if !t.arena.contains(p) {
        return t.info.call(h, f, p, a, b);
    }
    if b.is_null() {
        return 0;
    }
    b.cast::<u32>().write(0);
    validate(h, f, p)
}
unsafe extern "system" fn value(h: P, f: u32, p: P, a: P) -> u8 {
    let t = hooks();
    if t.arena.contains(p) {
        0
    } else {
        t.value.call(h, f, p, a)
    }
}
unsafe extern "system" fn flags(h: P, f: u32, p: P, a: u32, b: u32) -> u8 {
    let t = hooks();
    if t.arena.contains(p) {
        0
    } else {
        t.flags.call(h, f, p, a, b)
    }
}

// The only other host thread at this boundary is the Linux-only reactor.
// Do not install if a Windows worker already exists (or enumeration fails).
unsafe fn only_owner() -> bool {
    use windows::Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES},
        System::{
            Diagnostics::ToolHelp::*,
            Threading::{GetCurrentProcessId, GetCurrentThreadId},
        },
    };
    let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
        return false;
    };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut seen = false;
    let mut item = Thread32First(snapshot, &mut entry);
    while item.is_ok() {
        if entry.th32OwnerProcessID == GetCurrentProcessId() {
            if entry.th32ThreadID != GetCurrentThreadId() {
                seen = false;
                break;
            }
            seen = true;
        }
        item = Thread32Next(snapshot, &mut entry);
    }
    let complete = item.is_err_and(|e| e.code() == ERROR_NO_MORE_FILES.to_hresult());
    let _ = CloseHandle(snapshot);
    seen && complete
}

pub(super) unsafe fn prepare(cutoff: u32) -> Result<(), i32> {
    if HOOKS.get().is_some() {
        return Err(abi::FAILED);
    }
    let m = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
    if m.is_null() {
        return Err(abi::FAILED);
    }
    let version = GetProcAddress(m, c"wine_get_version".as_ptr().cast());
    if version.is_null() {
        return Err(abi::FAILED);
    }
    let version = std::mem::transmute::<P, unsafe extern "C" fn() -> *const i8>(version);
    if std::ffi::CStr::from_ptr(version()) != c"12.0-rc3" {
        return Err(abi::FAILED);
    }
    let mut pin = ptr::null_mut();
    if GetModuleHandleExA(1 | 4, prepare as *const u8, &mut pin) == 0 || !only_owner() {
        return Err(abi::FAILED);
    }
    let arena = Arena::new().ok_or(abi::FAILED)?;
    macro_rules! heap_entry {
        ($symbol:literal,$tp:ty,$replacement:ident) => {{
            let p = GetProcAddress(m, concat!($symbol, "\0").as_ptr());
            if p.is_null() {
                return Err(abi::FAILED);
            }
            let original = std::mem::transmute::<P, $tp>(p);
            match GenericDetour::<$tp>::new(original, $replacement as $tp) {
                Ok(h) => h,
                Err(_) => return Err(abi::FAILED),
            }
        }};
    }
    let table = Hooks {
        arena,
        process: GetProcessHeap() as usize,
        cutoff: cutoff as usize,
        alloc: heap_entry!("RtlAllocateHeap", Alloc, alloc),
        free: heap_entry!("RtlFreeHeap", Free, free),
        resize: heap_entry!("RtlReAllocateHeap", Realloc, resize),
        size: heap_entry!("RtlSizeHeap", Size, size),
        create: heap_entry!("RtlCreateHeap", Create, create),
        destroy: heap_entry!("RtlDestroyHeap", Destroy, destroy),
        validate: heap_entry!("RtlValidateHeap", Free, validate),
        walk: heap_entry!("RtlWalkHeap", Walk, walk),
        info: heap_entry!("RtlGetUserInfoHeap", GetInfo, info),
        value: heap_entry!("RtlSetUserValueHeap", SetValue, value),
        flags: heap_entry!("RtlSetUserFlagsHeap", SetFlags, flags),
    };
    // Preparation may have initialized libraries. Recheck immediately before
    // modifying code, while the owner still excludes new Windows work.
    if !only_owner() || HOOKS.set(table).is_err() {
        return Err(abi::FAILED);
    }
    let t = hooks();
    // A panic in a dependency must not unwind through a partially installed
    // table into the normal companion startup error/cleanup path.
    struct Installing;
    impl Drop for Installing {
        fn drop(&mut self) {
            fatal();
        }
    }
    let installing = Installing;
    if t.free.enable().is_err()
        || t.resize.enable().is_err()
        || t.size.enable().is_err()
        || t.validate.enable().is_err()
        || t.create.enable().is_err()
        || t.destroy.enable().is_err()
        || t.walk.enable().is_err()
        || t.info.enable().is_err()
        || t.value.enable().is_err()
        || t.flags.enable().is_err()
        || t.alloc.enable().is_err()
    {
        fatal();
    }
    std::mem::forget(installing);
    t.arena.attach();
    ACTIVE.store(true, Release);
    Ok(())
}

pub(super) fn disable() {
    ACTIVE.store(false, Release);
}

pub(super) fn stop() {
    // Drain existing publishers without requiring a lock from a panic path.
    if ACTIVE.swap(false, AcqRel) {
        drop(unsafe { write_owners() });
    }
}

pub(super) fn stats() -> u64 {
    ((ROUTED.load(Relaxed) as u64) << 32) | (FALLBACK.load(Relaxed) as u32 as u64)
}
