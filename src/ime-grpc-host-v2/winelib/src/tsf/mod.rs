//! Single-apartment TSF engine. Only owned Rust values reach the reactor.
use super::api;
use crate::{
    keys,
    win_menu::PageState,
    win_model::{Context, KeyEvent, Menu},
};
use std::{ffi::c_void, ptr};
use api::{tip, w};
use w::{mem, GUID};
mod storage;
use storage::*;
mod candidates;
mod delegate;
mod ui;
mod ui_less;
use thread_mgr_wrap::{ComThreadMgr as Host, TsfHostState};
type Obj = *mut c_void;
type Out = *mut Slot;
use delegate::{Delegates, COMPARTMENTS, SOURCE};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use w::com::{self, Interface};
use w::TF_PRESERVEDKEY as Preserved;
pub(crate) const WETYPE: u128 = crate::registry_core::WETYPE;
const GOOGLE_JA: u128 = 0xd5a86fd5_5308_47ea_ad16_9c4eb160ec3c;
const SOGOU: u128 = 0xe7ea138e_69f8_11d7_a6ea_00065b844310;
const UNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;

const NOT_IMPL: i32 = 0x80004001u32 as i32;
fn value(g: &GUID) -> u128 {
    ((g.data1 as u128) << 96)
        | ((g.data2 as u128) << 80)
        | ((g.data3 as u128) << 64)
        | u64::from_be_bytes(g.data4) as u128
}

macro_rules! stubs {($($name:ident($($arg:ty),*);)*)=>{$(
 #[api::callback] unsafe fn $name(_:Obj,$(_:$arg),*)->i32{NOT_IMPL}
)*};}
unsafe fn discard(slot: &Cell<Obj>) {
    let old = slot.replace(ptr::null_mut());
    if !old.is_null() {
        w::IUnknown_Release(old);
    }
}
macro_rules! unused {
    ($($method:ident($($arg:ty),*);)*) => {$(
        unsafe fn $method(&self, $(_: $arg),*) -> i32 {

            NOT_IMPL
        }
    )*};
}

// The pasting target is created as a message-only window.
api::on_win32! {
    const HWND_MESSAGE: w::HWND = winelib::wow64::Handle(-3isize as usize);
}
api::on_win64! {
    const HWND_MESSAGE: w::HWND = -3isize as w::HWND;
}
// Native x64 TIP factories and the desktop system menu item only exist on Win64.
api::on_win64! {
    type FactoriesSlot = Option<factories::Factories>;
    mod factories;
}
api::on_win32! {
    type FactoriesSlot = ();
}

#[cfg(tsf_controls)]
pub(crate) mod controls;
mod editor;
mod events;
mod langbar;
mod paste;
mod profile;
#[path = "../../../src/win_tsf/readiness.rs"]
mod readiness;
pub(crate) mod registry;
mod selection;
mod thread_mgr_wrap;
fn guid(value: u128) -> GUID {
    let bytes = value.to_be_bytes();
    GUID {
        data1: (value >> 96) as u32,
        data2: (value >> 80) as u16,
        data3: (value >> 64) as u16,
        data4: bytes[8..].try_into().unwrap(),
    }
}
const CLSID_TM: u128 = 0x529a9e6b_6587_4f23_ab9e_9c7d683e3c50;
const OOM: i32 = 0x8007000eu32 as i32;
fn output(f: impl FnOnce(Out) -> i32) -> com::Result<Obj> {
    let mut out = mem::new(Slot::default()).map_err(|_| OOM)?;
    ok(f(&mut *out))?;
    let p = unpack(*out);
    if p.is_null() {
        return Err(0x80004003u32 as i32);
    }
    Ok(p)
}
fn ok(hr: i32) -> com::Result<()> {
    if hr == 0 {
        Ok(())
    } else {
        Err(hr)
    }
}
unsafe fn qi(o: Obj, iid: u128) -> com::Result<Obj> {
    let id = mem::new(guid(iid)).map_err(|_| OOM)?;
    output(|p| w::IUnknown_QueryInterface(o, &*id, p))
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { w::CoUninitialize() };
    }
}
unsafe fn create<T: Interface>(clsid: u128) -> com::Result<T> {
    let clsid = mem::new(guid(clsid)).map_err(|_| OOM)?;
    let iid = mem::new(T::IID).map_err(|_| OOM)?;
    T::from_raw(output(|p| {
        w::CoCreateInstance(&*clsid, ptr::null_mut(), 1, &*iid, p)
    })?)
}
unsafe fn load_tip(clsid: u128, path: Option<&str>) -> Result<com::ITfTextInputProcessor, String> {
    let Some(path) = path else {
        return create(clsid).map_err(|hr| format!("CoCreateInstance(TIP): {hr:#x}"));
    };
    let server = tip::Factory::load_resident(path).map_err(|e| e.to_string())?;
    let cls = mem::new(guid(clsid)).map_err(|e| e.to_string())?;
    let iid = mem::new(com::IClassFactory::IID).map_err(|e| e.to_string())?;
    let mut slot = mem::new(0 as _).map_err(|e| e.to_string())?;
    ok(server.DllGetClassObject(
        ptr::from_ref(&*cls).cast(),
        ptr::from_ref(&*iid).cast(),
        &mut *slot,
    ))
    .map_err(|hr| format!("DllGetClassObject: {hr:#x}"))?;
    let factory =
        com::IClassFactory::from_raw(*slot as usize as Obj).map_err(|_| "null class factory")?;
    let iid = mem::new(com::ITfTextInputProcessor::IID).map_err(|e| e.to_string())?;
    let tip = output(|out| {
        w::IClassFactory_CreateInstance(factory.as_raw(), ptr::null_mut(), &*iid, out)
    })
    .map_err(|hr| format!("CreateInstance(TIP): {hr:#x}"))?;
    com::ITfTextInputProcessor::from_raw(tip).map_err(|_| "null TIP".into())
}

// Field order keeps the external code and COM apartment live until the last
// owner is gone. Optional fields allow the same teardown on partial startup.
pub(crate) struct Session {
    host: com::ComObject<Host>,
    profile: Option<profile::Profile>,
    activation: Option<ui_less::Activation>,
    tip: Option<com::ITfTextInputProcessor>,
    _factories: FactoriesSlot,
    native: Option<(com::ITfDocumentMgr, com::ITfContext)>,
    focused: bool,
    reusable: bool,
    release_pending: bool,
    editor: Rc<editor::Editor>,
    paste: Option<paste::Target>,
    readiness: Option<readiness::Readiness>,
    pages: PageState,
    pending: Option<String>,
    _apartment: Apartment,
}
impl Session {
    pub(crate) fn open(
        clsid: u128,
        ui_less: bool,
        dll: Option<&str>,
        wine_compat: bool,
        show_window: bool,
    ) -> Result<Self, String> {
        if wine_compat && (!api::IS_WIN64 || !matches!(clsid, WETYPE | GOOGLE_JA)) {
            return Err(
                "--tsf-wine-compat requires native x64 WeType or Google Japanese Input".into(),
            );
        }
        unsafe {
            let hr = w::CoInitializeEx(ptr::null_mut(), 2);
            if hr < 0 {
                return Err(format!("CoInitializeEx: {hr:#x}"));
            }
            let apartment = Apartment;
            let state = create(CLSID_TM)
                .and_then(|manager| TsfHostState::new(manager, clsid))
                .map_err(|hr| format!("TSF manager: {hr:#x}"))?;
            let mut builder = com::Builder::new(Host {
                state,
                subscriptions: Default::default(),
                singles: Default::default(),
            })
            .map_err(|hr| format!("manager tables: {hr:#x}"))?;
            builder
                .add::<com::ITfUIElementMgr>()
                .map_err(|hr| format!("UI manager: {hr:#x}"))?;
            let host = builder
                .build()
                .map_err(|hr| format!("build manager: {hr:#x}"))?;
            let activation = host
                .cast()
                .and_then(|m| ui_less::Activation::start(m, ui_less))
                .map_err(|hr| format!("activate manager: {hr:#x}"))?;
            let profile = profile::Profile::discover(clsid, !wine_compat)
                .or_else(|| profile::Profile::fallback(clsid).filter(|_| wine_compat));
            if let Some(selected) = &profile {
                let _ = profile::category_atom(value(&selected.record().catid));
            }
            api::on_win64! {
                if wine_compat {
                    langbar::system_menu::install(&host.state.langbar)
                        .map_err(|hr| format!("TSF system menu: {hr:#x}"))?;
                }
            }
            let paste = paste::Target::open(show_window)?;
            // Install the teardown guard before calling into the TIP. Even a
            // failed ActivateEx can leave subscriptions on the manager.
            let client = activation.client;
            let editor = editor::Editor::new(host.state.ui.activity.clone(), clsid, wine_compat);
            let mut session = Self {
                host,
                profile: None,
                activation: Some(activation),
                tip: None,
                _factories: api::select_abi! {
                    win32 => (),
                    win64 => None,
                },
                native: None,
                focused: false,
                // Same narrow headless UI-less profile as win_tsf::tip_policy::reusable_sta.
                reusable: !show_window && ui_less && !wine_compat && clsid == SOGOU,
                release_pending: false,
                editor,
                paste,
                readiness: ui_less.then(readiness::Readiness::default),
                pages: Default::default(),
                pending: None,
                _apartment: apartment,
            };
            let tip = load_tip(clsid, dll)?;
            api::on_win64! {
                if wine_compat {
                    session._factories = Some(factories::Factories::attach(clsid, &session.host)?);
                }
            }
            const TF_TMAE_COMLESS: u32 = 8;
            let mut flags = if ui_less { thread_mgr_wrap::UI_ONLY } else { 0 };
            if wine_compat && dll.is_some() {
                flags |= TF_TMAE_COMLESS;
            }
            let manager = session.host.as_raw();
            let hr = if flags != 0 {
                let ex = tip
                    .cast::<com::ITfTextInputProcessorEx>()
                    .map_err(|hr| format!("TIP extension: {hr:#x}"))?;
                w::ITfTextInputProcessorEx_ActivateEx(ex.as_raw(), manager, client, flags)
            } else {
                w::ITfTextInputProcessor_Activate(tip.as_raw(), manager, client)
            };
            ok(hr).map_err(|hr| format!("activate TIP: {hr:#x}"))?;
            session.tip = Some(tip);
            session.profile = profile;
            if let Some(selected) = &session.profile {
                session.host.state.observers.profile(selected, true);
            }
            session
                .attach(client, wine_compat)
                .map_err(|hr| format!("attach TSF document: {hr:#x}"))?;
            if !session.host.state.has_sink() {
                return Err("TIP did not register a key sink".into());
            }
            if show_window {
                if let Some(paste) = &session.paste {
                    paste.show_and_focus();
                }
            }
            tracing::debug!(
                clsid = %crate::registry_core::format_guid(clsid),
                ui_less,
                wine_compat,
                show_window,
                paste_target = session.paste.is_some(),
                "TSF session opened"
            );
            Ok(session)
        }
    }
    fn manager(&self) -> &com::ITfThreadMgrEx {
        &self.activation.as_ref().unwrap().manager
    }
    unsafe fn document(&self) -> com::Result<com::ITfDocumentMgr> {
        com::ITfDocumentMgr::from_borrowed(self.editor.document())
    }
    pub(crate) fn pump_edits(&self) {
        unsafe { pump() };
        if self.native.is_some() {
            self.editor.drain();
        }
    }
    unsafe fn attach(&mut self, client: u32, compat: bool) -> com::Result<()> {
        let doc = self.manager().CreateDocumentMgr()?;
        let mut cookie = mem::new(0u32).map_err(|_| OOM)?;
        let ctx = com::ITfContext::from_raw(output(|out| {
            w::ITfDocumentMgr_CreateContext(
                doc.as_raw(),
                client,
                0,
                self.editor.store(
                    self.paste
                        .as_ref()
                        .map(paste::Target::hwnd)
                        .unwrap_or_default(),
                ),
                out,
                &mut *cookie,
            )
        })?)?;
        profile::keyboard(self.manager(), &ctx, client, compat);
        ok(w::ITfDocumentMgr_Push(doc.as_raw(), ctx.as_raw()))?;
        let target = self.editor.context(ctx.as_raw());
        self.native = Some((doc, ctx));
        self.host
            .state
            .set_active_context(Some(com::ITfContext::from_borrowed(target)?));
        self.host
            .state
            .observers
            .document(self.editor.document(), target, true);
        self.manager().SetFocus(Some(&self.document()?))?;
        self.focused = true;
        if compat {
            profile::focused(self.manager(), client, self.host.state.tip)?;
        }
        self.pump_edits();
        if self.focused_document() {
            Ok(())
        } else {
            Err(NOT_IMPL)
        }
    }
    unsafe fn focused_document(&self) -> bool {
        let Ok(current) = self.manager().GetFocus() else {
            return false;
        };
        self.document()
            .and_then(|doc| candidates::same_document(&current, &doc))
            .unwrap_or(false)
    }
    fn snapshot(&self) -> Option<Menu> {
        self.page().map(|page| page.menu)
    }
    fn page(&self) -> Option<candidates::Snapshot> {
        unsafe {
            let ui = &self.host.state.ui;
            if ui.is_empty() || !self.focused_document() {
                return None;
            }
            let revision = ui.revision.get();
            let menu = candidates::snapshot(self.manager(), &self.document().ok()?)?;
            (ui.revision.get() == revision).then_some(menu)
        }
    }
    fn collect(&mut self) {
        self.collect_with_edit(None);
    }
    fn collect_with_edit(&mut self, edit: Option<String>) {
        if let Some(text) = self.editor.take_commit().or(edit) {
            self.pending.get_or_insert_with(String::new).push_str(&text);
        }
    }
    pub fn take_commit(&mut self) -> Option<String> {
        self.pump_edits();
        self.collect();
        self.pending.take()
    }
    pub fn context(&mut self) -> Result<Context, String> {
        self.pump_edits();
        self.collect();
        self.recover_readiness();
        let mut menu = self.snapshot();
        if let Some(menu) = menu.as_mut() {
            self.pages.apply(menu);
        }
        Ok(Context {
            composition: self.editor.context_snapshot(),
            menu,
            commit_text_preview: self.pending.clone().unwrap_or_default(),
        })
    }
    fn recover_readiness(&mut self) {
        if let Some(state) = &mut self.readiness {
            if state.unresolved() {
                state.recover_if_ended(self.host.state.ui.activity.revision(), || {
                    !self.editor.is_composing()
                        && self.editor.text().is_empty()
                        && self.pending.is_none()
                        && self.host.state.ui.is_empty()
                });
            }
        }
    }
    pub fn key(&mut self, event: KeyEvent) -> Result<bool, String> {
        use xkeysym::key;
        let ctrl = event.modifier & 4 != 0;
        let alt = event.modifier & 8 != 0;
        if ctrl != alt {
            return Ok(false);
        }
        let up = event.modifier & (1 << 30) != 0;
        self.pump_edits();
        self.collect();
        let navigation = matches!(
            event.keycode,
            key::Next
                | key::Prior
                | key::Right
                | key::Left
                | key::Up
                | key::Down
                | key::equal
                | key::minus
        );
        if !up {
            self.recover_readiness();
        }
        let prior = self.editor.text();
        let before = if navigation && !up && event.modifier & 13 == 0 {
            self.snapshot()
        } else {
            None
        };
        let vk = keys::vk(event.keycode);
        let lp = keys::lparam(vk, up, alt) as i32 as isize;
        let mut keyboard = mem::new(keys::state(event)).map_err(|e| e.to_string())?;
        let (handled, edit) = unsafe {
            let ks = self
                .manager()
                .cast::<com::ITfKeystrokeMgr>()
                .map_err(|hr| format!("keystroke manager: {hr:#x}"))?;
            if !self.focused_document() {
                return Ok(false);
            }
            if w::SetKeyboardState(keyboard.as_mut_ptr()) == 0 {
                return Err(format!("SetKeyboardState: {}", w::GetLastError()));
            }
            let activity = &self.host.state.ui.activity;
            let start = activity.revision();
            let tested = if up {
                ks.TestKeyUp(vk as usize, lp)
            } else {
                ks.TestKeyDown(vk as usize, lp)
            };
            if up && event.keycode == key::BackSpace && event.modifier == 1 << 30 && tested.is_ok()
            {
                self.release_pending = false;
            }
            // TestKey can reenter the application and change document focus.
            if tested.map_err(|hr| format!("TSF key test: {hr:#x}"))? == 0
                || !self.focused_document()
            {
                return Ok(false);
            }
            let capture = self
                .paste
                .as_ref()
                .filter(|_| !up && self.editor.is_composing());
            if capture.is_some_and(|target| !target.begin() || !self.focused_document()) {
                return Ok(false);
            }
            let result = if up {
                ks.KeyUp(vk as usize, lp)
            } else {
                ks.KeyDown(vk as usize, lp)
            };
            let dispatched = activity.revision();
            self.pump_edits();
            let handled = result.map_err(|hr| format!("TSF key dispatch: {hr:#x}"))? != 0;
            if handled && !up {
                let mut wait = readiness::FULL_WAIT;
                if let Some(state) = &mut self.readiness {
                    let changed = dispatched.wrote_without_ending_since(start)
                        && self.editor.is_composing()
                        && self.editor.text() != prior;
                    wait = state.wait_after_down(
                        &event,
                        start,
                        dispatched,
                        changed,
                        std::time::Instant::now(),
                    );
                    if activity.revision() != dispatched {
                        wait = readiness::FULL_WAIT;
                    }
                }
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                    self.pump_edits();
                }
            }
            let edit = if handled && !self.editor.is_composing() && self.focused_document() {
                capture.map(paste::Target::take).transpose()?.flatten()
            } else {
                None
            };
            (handled, edit)
        };
        self.collect_with_edit(edit);
        if handled && !up {
            if event.keycode == key::BackSpace && event.modifier == 0 {
                self.release_pending = true;
            }
            if prior != self.editor.text() || !self.editor.is_composing() {
                self.pages = Default::default();
            } else if let Some(before) = before {
                if let Some(after) = self.snapshot() {
                    self.pages.observe(event.keycode, &before, &after);
                } else {
                    self.pages = Default::default();
                }
            }
        }
        Ok(handled)
    }
    fn tap(&mut self, keycode: u32) -> Result<bool, String> {
        let down = self.key(KeyEvent {
            keycode,
            modifier: 0,
        })?;
        self.key(KeyEvent {
            keycode,
            modifier: 1 << 30,
        })?;
        Ok(down)
    }
    fn select_by_key(
        &mut self,
        index: u32,
        mut page: Menu,
        before: String,
    ) -> Result<bool, String> {
        use xkeysym::key;
        while page.highlighted_candidate_index != index as i32 {
            let current = page.highlighted_candidate_index;
            let (arrows, step) = if current < index as i32 {
                ([key::Right, key::Down], 1)
            } else {
                ([key::Left, key::Up], -1)
            };
            for arrow in arrows {
                self.tap(arrow)?;
                if self.pending.is_some() {
                    return Ok(true);
                }
                let Some(next) = self.snapshot() else {
                    return Ok(false);
                };
                if self.editor.text() != before
                    || page.candidates != next.candidates
                    || page.page_no != next.page_no
                {
                    return Ok(false);
                }
                if next.highlighted_candidate_index == current + step {
                    page = next;
                    break;
                }
                if next.highlighted_candidate_index != current || arrow == arrows[1] {
                    return Ok(false);
                }
            }
        }
        let accepted = self.tap(key::space)?;
        let after = self.editor.text();
        let advanced = accepted
            && !after.is_empty()
            && (after != before
                || self
                    .snapshot()
                    .is_some_and(|next| next.candidates != page.candidates));
        Ok(self.pending.is_some() || advanced)
    }

    unsafe fn detach_document(&mut self) -> bool {
        let mut clean = !self.editor.pending();
        if let Some(activation) = &self.activation {
            clean &= self.editor.terminate(activation.client);
        }
        self.host.state.set_active_context(None);
        if self.focused {
            clean &= self.manager().SetFocus(None).is_ok();
            self.focused = false;
        }
        if let Some((doc, _)) = &self.native {
            self.host.state.observers.document(
                self.editor.document(),
                self.editor.context_face(),
                false,
            );
            clean &= w::ITfDocumentMgr_Pop(doc.as_raw(), 1) == 0;
        }
        // Termination, focus sinks and Pop can all enqueue new work after
        // the initial check. Never reuse a TIP after cancelling such work.
        clean &= !self.editor.pending() && !self.editor.is_composing();
        self.editor.detach();
        self.native.take();
        self.paste.take();
        self.pending.take();
        pump();
        clean && self.host.state.ui.is_empty() && self.editor.balanced()
    }

    // Retain only a qualified apartment and TIP, never a live document or
    // pending delivery. A failed check retires this worker instead.
    pub(crate) fn park(&mut self) -> bool {
        if !self.reusable
            || self.release_pending
            || self.paste.is_none()
            || self
                .readiness
                .as_ref()
                .is_some_and(readiness::Readiness::unresolved)
        {
            return false;
        }
        unsafe { self.detach_document() }
    }

    pub(crate) fn reopen(&mut self) -> bool {
        if self.native.is_some() || !self.host.state.ui.is_empty() || !self.editor.balanced() {
            return false;
        }
        let Ok(Some(target)) = paste::Target::open(false) else {
            return false;
        };
        self.paste = Some(target);
        self.host.state.recycled.set(true);
        self.editor = editor::Editor::new(
            self.host.state.ui.activity.clone(),
            self.host.state.tip,
            false,
        );
        self.pages = Default::default();
        self.readiness = Some(readiness::Readiness::default());
        let client = self.activation.as_ref().unwrap().client;
        (unsafe { self.attach(client, false).is_ok() })
            && self.host.state.has_sink()
            && self.host.state.ui.is_empty()
            && !self.editor.is_composing()
            && self.editor.text().is_empty()
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            if self.native.is_some() {
                self.detach_document();
            }
            if let Some(profile) = self.profile.take() {
                self.host.state.observers.profile(&profile, false);
            }
            if let Some(tip) = self.tip.take() {
                w::ITfTextInputProcessor_Deactivate(tip.as_raw());
            }
            self.host.state.disconnect();
            self.host.singles.clear();
            self.activation.take();
            if !self.editor.balanced() {
                // A misbehaving TIP can retain a raw callback beyond deactivation.
                // Do not free the backing tables underneath those references.
                self.editor.defer_release();
            }
        }
    }
}
pub(crate) unsafe fn pump() {
    let Ok(mut msg) = mem::new(w::MSG::default()) else {
        return;
    };
    for _ in 0..128 {
        if w::PeekMessageW(&mut *msg, Window::default(), 0, 0, 1) == 0 {
            break;
        }
        w::TranslateMessage(&*msg);
        w::DispatchMessageW(&*msg);
    }
}
