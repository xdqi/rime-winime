//! Synchronous PE entry points. One trusted caller and one engine per process.
#![cfg(windows)]

#[cfg(test)]
mod companion_tests;

#[cfg(feature = "heap-routing")]
mod heap;

pub mod win_backend;
pub mod win_imm;
pub mod win_keymap;
pub mod win_model;
pub mod win_tsf;

use ime_companion_abi as abi;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, TryLockError};
use win_backend::WindowsBackend;
use windows::Win32::System::Threading::GetCurrentThreadId;

trait Companion: WindowsBackend + Send {
    fn ready(&self) -> bool {
        true
    }
    // A separate slot on the existing owner. None means no such live session.
    fn delivery(&mut self, id: usize) -> Option<&mut Option<String>>;
    fn shutdown(&mut self) -> Result<(), i32> {
        Ok(())
    }
}

enum State {
    New,
    #[cfg(feature = "heap-routing")]
    Prepared(u32),
    Live {
        owner: u32,
        backend: Box<dyn Companion>,
    },
    Stopped,
}

static STATE: Mutex<State> = Mutex::new(State::New);
static TERMINATED: AtomicBool = AtomicBool::new(false);

fn mark_terminal() {
    #[cfg(feature = "heap-routing")]
    heap::disable();
    TERMINATED.store(true, Ordering::Release);
}

// Also notice a panic while a worker is starting, pumping idle messages or exiting.
struct StaGuard;
impl Drop for StaGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            mark_terminal();
        }
    }
}

fn check_alive() -> Result<(), i32> {
    if TERMINATED.load(Ordering::Acquire) {
        Err(abi::TERMINAL)
    } else {
        Ok(())
    }
}

fn guarded(f: impl FnOnce(&mut State) -> Result<i64, i32> + std::panic::UnwindSafe) -> i64 {
    let result = std::panic::catch_unwind(|| {
        check_alive()?;
        let mut state = STATE.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => abi::BUSY,
            TryLockError::Poisoned(_) => abi::TERMINAL,
        })?;
        if let State::Live { owner, .. } = &*state {
            if unsafe { GetCurrentThreadId() } != *owner {
                return Err(abi::BUSY);
            }
        }
        let value = f(&mut state);
        check_alive()?;
        value
    });
    match result {
        Ok(result) => result.unwrap_or_else(i64::from),
        Err(payload) => {
            mark_terminal();
            // Even dropping an arbitrary panic payload could unwind across FFI.
            std::mem::forget(payload);
            i64::from(abi::TERMINAL)
        }
    }
}

unsafe fn start(state: &mut State, options: *const abi::Options) -> Result<i64, i32> {
    match state {
        State::New => {}
        #[cfg(feature = "heap-routing")]
        State::Prepared(owner) => {
            if *owner != unsafe { GetCurrentThreadId() } {
                return Err(abi::BUSY);
            }
            // An attempted prepared start is terminal even for bad options.
            *state = State::Stopped;
        }
        _ => return Err(abi::FAILED),
    }
    let o = &unsafe { abi::checked_slice(options, 1)? }[0];
    if o.flags & !(abi::VISIBLE | abi::UI_LESS | abi::WINE_COMPAT) != 0 {
        return Err(abi::INVALID);
    }
    let visible = o.flags & abi::VISIBLE != 0;
    let [path, clsid, name, dll] = [o.ime_path, o.tip_clsid, o.tip_name, o.tip_dll];
    let (path, clsid, name, dll) =
        unsafe { (path.read()?, clsid.read()?, name.read()?, dll.read()?) };
    if [path, clsid, name, dll]
        .into_iter()
        .flatten()
        .any(|s| s.contains('\0'))
    {
        return Err(abi::INVALID);
    }
    if clsid.is_some_and(|s| win_tsf::registry::parse_guid(s).is_none()) {
        return Err(abi::INVALID);
    }
    // Native setup can have process-wide side effects even if it fails.
    *state = State::Stopped;
    let backend: Box<dyn Companion> = match o.backend {
        abi::IMM
            if o.flags & !abi::VISIBLE == 0
                && clsid.is_none()
                && name.is_none()
                && dll.is_none() =>
        {
            let path = path.filter(|s| !s.is_empty()).ok_or(abi::INVALID)?;
            Box::new(win_imm::ImmRimeAdapter::new(path, visible))
        }
        abi::TSF if path.is_none() => {
            let adapter = unsafe {
                win_tsf::TsfRimeAdapter::from_options_with_compat(
                    clsid,
                    name,
                    dll,
                    o.flags & abi::UI_LESS != 0,
                    o.flags & abi::WINE_COMPAT != 0,
                )
            }
            .map_err(|_| abi::FAILED)?;
            Box::new(adapter.with_visible_editor(visible))
        }
        _ => return Err(abi::INVALID),
    };
    if !backend.ready() {
        return Err(abi::FAILED);
    }
    check_alive()?;
    *state = State::Live {
        owner: unsafe { GetCurrentThreadId() },
        backend,
    };
    Ok(1)
}

struct Observer {
    callback: abi::Observe,
    cookie: *mut c_void,
}

impl Observer {
    fn deliver(&self, view: &abi::Snapshot) -> Result<i64, i32> {
        check_alive()?;
        // The entry point guarantees a synchronous, non-unwinding callback.
        match unsafe { (self.callback)(self.cookie, view) } {
            1 => Ok(1),
            abi::TERMINAL => {
                mark_terminal();
                Err(abi::TERMINAL)
            }
            _ => Err(abi::REJECTED),
        }
    }

    fn context(&self, c: win_model::Context) -> Result<i64, i32> {
        use abi::Text;
        let mut view = abi::Snapshot {
            preview: Text::borrowed(&c.commit_text_preview),
            ..Default::default()
        };
        if let Some(comp) = &c.composition {
            view.flags |= abi::HAS_COMPOSITION;
            view.preedit = Text::borrowed(&comp.preedit);
            view.length = comp.length;
            view.cursor = comp.cursor_pos;
            view.start = comp.sel_start;
            view.end = comp.sel_end;
        }
        let items: Vec<abi::Candidate>;
        if let Some(menu) = &c.menu {
            view.flags |= abi::HAS_MENU;
            if menu.is_last_page {
                view.flags |= abi::LAST_PAGE;
            }
            view.select_keys = Text::borrowed(&menu.select_keys);
            view.page_size = menu.page_size;
            view.page = menu.page_no;
            view.highlight = menu.highlighted_candidate_index;
            view.total = menu.num_candidates;
            items = menu
                .candidates
                .iter()
                .map(|item| abi::Candidate {
                    text: Text::borrowed(&item.text),
                    comment: Text::borrowed(&item.comment),
                    quality: item.quality,
                })
                .collect();
            view.items = items.as_ptr();
            view.count = items.len();
        }
        self.deliver(&view)
    }

    fn commit(&self, backend: &mut dyn Companion, id: usize) -> Result<i64, i32> {
        if backend.delivery(id).ok_or(abi::UNKNOWN_SESSION)?.is_none() {
            let text = backend.take_commit(id);
            *backend.delivery(id).ok_or(abi::UNKNOWN_SESSION)? = text;
        }
        let slot = backend.delivery(id).ok_or(abi::UNKNOWN_SESSION)?;
        let mut view = abi::Snapshot::default();
        if let Some(text) = slot.as_deref() {
            view.flags = abi::HAS_COMMIT;
            view.commit = abi::Text::borrowed(text);
        }
        self.deliver(&view)?;
        *slot = None;
        Ok(1)
    }
}

fn dispatch(
    state: &mut State,
    op: u32,
    id: u64,
    arg: u32,
    mask: u32,
    callback: Option<abi::Observe>,
    cookie: *mut c_void,
) -> Result<i64, i32> {
    let State::Live { backend, .. } = state else {
        return Err(abi::FAILED);
    };
    let read = matches!(op, abi::CONTEXT | abi::COMMIT);
    if !(abi::OPEN..=abi::STOP).contains(&op)
        || (op != abi::KEY && mask != 0)
        || (!matches!(op, abi::KEY | abi::SELECT) && arg != 0)
        || callback.is_some() != read
        || cookie.is_null() == read
    {
        return Err(abi::INVALID);
    }
    if matches!(op, abi::OPEN | abi::STOP) {
        if id != 0 {
            return Err(abi::INVALID);
        }
        if op == abi::STOP {
            #[cfg(feature = "heap-routing")]
            heap::stop();
            backend.shutdown()?;
            *state = State::Stopped;
            return Ok(1);
        }
        let new_id = backend.open().ok_or(abi::FAILED)?;
        if let Ok(id @ 1..) = i64::try_from(new_id) {
            return Ok(id);
        }
        backend.close(new_id);
        return Err(abi::FAILED);
    }
    let id = usize::try_from(id).map_err(|_| abi::UNKNOWN_SESSION)?;
    let pending = backend.delivery(id).ok_or(abi::UNKNOWN_SESSION)?.is_some();
    if pending && matches!(op, abi::KEY | abi::SELECT) {
        return Err(abi::UNACKED);
    }
    match op {
        abi::KEY => {
            let key = win_model::KeyEvent {
                keycode: arg,
                modifier: mask,
            };
            Ok(if !backend.key(id, &key) {
                0
            } else if backend.wants_key_up(&key) {
                abi::ACCEPTED_WITH_RELEASE
            } else {
                1
            })
        }
        abi::SELECT => Ok(backend.select(id, arg as usize) as i64),
        abi::CLOSE => {
            backend.close(id);
            Ok(1)
        }
        abi::CONTEXT | abi::COMMIT => {
            let observer = Observer {
                callback: callback.ok_or(abi::INVALID)?,
                cookie,
            };
            if op == abi::CONTEXT {
                observer.context(backend.context(id))
            } else {
                observer.commit(backend.as_mut(), id)
            }
        }
        _ => Err(abi::INVALID),
    }
}

macro_rules! exports {
    ($cc:literal) => {
        #[no_mangle]
        pub extern $cc fn ime_abi_v1() -> u64 { abi::SIGNATURE }

        #[cfg(feature = "heap-routing")]
        #[no_mangle]
        pub extern $cc fn ime_heap_stats_v1() -> u64 { heap::stats() }

        /// # Safety
        /// Only the Winelib owner may call this, once, before engine startup.
        /// No other thread may enter Windows during preparation.
        #[cfg(feature = "heap-routing")]
        #[no_mangle]
        pub unsafe extern $cc fn ime_prepare_heap_v1(cutoff: u32) -> i32 {
            guarded(|state| {
                if !matches!(state, State::New) { return Err(abi::FAILED); }
                if !abi::valid_heap_cutoff(cutoff) { return Err(abi::INVALID); }
                *state = State::Stopped;
                unsafe { heap::prepare(cutoff)?; }
                *state = State::Prepared(unsafe { GetCurrentThreadId() });
                Ok(1)
            }) as i32
        }

        /// # Safety
        /// Options and its buffers must be readable for this call.
        #[no_mangle]
        pub unsafe extern $cc fn ime_start_v1(options: *const abi::Options) -> i32 {
            guarded(|state| {
                let result = unsafe { start(state, options) };
                #[cfg(feature = "heap-routing")]
                if result.is_err() && matches!(state, State::Stopped) { heap::stop(); }
                result
            }) as i32
        }

        /// # Safety
        /// The observer and cookie must be paired and live until return. Do not
        /// unwind, retain borrowed pointers or mutate the supplied snapshot.
        #[no_mangle]
        pub unsafe extern $cc fn ime_call_v1(
            op: u32,
            id: u64,
            arg: u32,
            mask: u32,
            observe: Option<abi::Observe>,
            cookie: *mut c_void,
        ) -> i64 {
            let status = guarded(|state| dispatch(state, op, id, arg, mask, observe, cookie));
            // Legacy callers only understand a boolean key result. Do not
            // collapse a matching numeric Open ID or any negative status.
            if op == abi::KEY && status == abi::ACCEPTED_WITH_RELEASE { 1 } else { status }
        }

        #[no_mangle]
        pub extern $cc fn ime_key_v1(id: u64, keycode: u32, mask: u32) -> i64 {
            guarded(|state| dispatch(state, abi::KEY, id, keycode, mask, None, std::ptr::null_mut()))
        }
    };
}
#[cfg(target_arch = "x86")]
exports!("stdcall");
#[cfg(target_arch = "x86_64")]
exports!("win64");
const _: abi::Abi = ime_abi_v1;
#[cfg(feature = "heap-routing")]
const _: abi::HeapStats = ime_heap_stats_v1;
#[cfg(feature = "heap-routing")]
const _: abi::PrepareHeap = ime_prepare_heap_v1;
const _: abi::Start = ime_start_v1;
const _: abi::Call = ime_call_v1;
const _: abi::Key = ime_key_v1;
