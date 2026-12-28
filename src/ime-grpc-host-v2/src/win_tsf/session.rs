//! One STA-owned TSF document, its input state and its pending commits.

use super::apartment::Apartment;
use super::diag::tsf_step;
use super::profile::{
    initialize_keyboard_compartments, log_compartment_snapshot, set_compartment_i4,
};
use super::text_store::{TextStoreAcp, TextStoreInner};
use super::{host_context, registry, tsf_candidates};
use crate::proto::rime_service_v2::{KeyEvent, RimeContextProto};
use crate::win_keymap;
use std::sync::Arc;
use windows::core::Interface;
use windows::Win32::UI::TextServices::{
    ITextStoreACP, ITfCompartmentMgr, ITfContext, ITfDocumentMgr, ITfKeystrokeMgr,
    GUID_COMPARTMENT_EMPTYCONTEXT, GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION,
    GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, TF_CONVERSIONMODE_NATIVE,
};
use xkeysym::key;

pub(super) struct TsfSession {
    doc_mgr: ITfDocumentMgr,
    context: ITfContext,
    #[allow(dead_code)]
    text_store: ITextStoreACP,
    pub(super) text: Arc<TextStoreInner>,
    pub(super) pending_commit: Option<String>,
    pages: tsf_candidates::PageState,
    pub(super) capture_editor: bool,
    // Drop all document interfaces before deactivating the TIP and uninitializing COM.
    pub(super) sta: Apartment,
}

impl TsfSession {
    // Read only text the TIP left in the scratch document after editing. A cleared
    // composition, highlighted candidate, or successful selection isn't a commit.
    pub(super) fn collect_commit(&mut self, editor: Option<String>) {
        if let Some(text) = self.text.take_final_text().or(editor) {
            tsf_step(format!("[tsf-text] committed {} bytes", text.len()));
            self.pending_commit
                .get_or_insert_with(String::new)
                .push_str(&text);
        }
    }
}

impl Apartment {
    pub(super) fn open_document(self) -> Option<TsfSession> {
        tsf_step(format!(
            "[tsf] open_session: begin client_id={}",
            self.client_id
        ));
        unsafe {
            tsf_step("[tsf] open_session: CreateDocumentMgr");
            let doc_mgr = match self.thread_mgr.CreateDocumentMgr() {
                Ok(d) => d,
                Err(e) => {
                    tracing::error!("CreateDocumentMgr: {:?}", e);
                    return None;
                }
            };
            tsf_step("[tsf] open_session: CreateDocumentMgr ok");

            let text_inner = TextStoreInner::new();
            let store = TextStoreAcp::with_inner(text_inner.clone());
            let store_iface: ITextStoreACP = store.into();
            let hwnd = text_inner.hwnd();
            let unk = match store_iface.cast::<windows::core::IUnknown>() {
                Ok(u) => u,
                Err(e) => {
                    tracing::error!("cast ITextStoreACP to IUnknown: {:?}", e);
                    return None;
                }
            };

            let mut ctx_opt = None;
            let mut cookie = 0u32;
            tsf_step("[tsf] open_session: CreateContext");
            if let Err(e) =
                doc_mgr.CreateContext(self.client_id, 0, &unk, &mut ctx_opt, &mut cookie)
            {
                tracing::error!("CreateContext: {:?}", e);
                return None;
            }
            tsf_step("[tsf] open_session: CreateContext ok");

            let ctx = match ctx_opt {
                Some(c) => c,
                None => {
                    tracing::error!("CreateContext returned null context");
                    return None;
                }
            };

            if let Ok(comp_mgr) = ctx.cast::<ITfCompartmentMgr>() {
                set_compartment_i4(&comp_mgr, self.client_id, &GUID_COMPARTMENT_EMPTYCONTEXT, 0);
                initialize_keyboard_compartments(&comp_mgr, self.client_id);
                tsf_step("[tsf] open_session: initialized context compartments");
                log_compartment_snapshot("context.after_init", &comp_mgr);
            }

            if let Ok(global_mgr) = self.thread_mgr.GetGlobalCompartment() {
                initialize_keyboard_compartments(&global_mgr, self.client_id);
                tsf_step("[tsf] open_session: initialized global TSF compartments");
                log_compartment_snapshot("global.after_init", &global_mgr);
            }

            tsf_step("[tsf] open_session: Push");
            if let Err(e) = doc_mgr.Push(&ctx) {
                tracing::error!("Push: {:?}", e);
                return None;
            }
            let (doc_mgr, ctx) =
                host_context::adapt(doc_mgr, ctx, &store_iface, self.state.tip_clsid)
                    .map_err(|e| tracing::error!("TSF context adapter: {e}"))
                    .ok()?;
            self.state.set_active_context(Some(ctx.clone()));
            self.state.notify_push_context(&ctx);
            tsf_step(format!(
                "[tsf] open_session: AssociateFocus hwnd={:?}",
                hwnd
            ));
            if let Err(e) = self.thread_mgr.AssociateFocus(hwnd, Some(&doc_mgr)) {
                tracing::warn!("AssociateFocus: {:?}", e);
            }
            tsf_step("[tsf] open_session: SetFocus");
            if let Err(e) = self.thread_mgr.SetFocus(Some(&doc_mgr)) {
                tracing::error!("SetFocus: {:?}", e);
                return None;
            }
            tsf_step("[tsf] open_session: SetFocus ok");
            if let Ok(current_focus) = self.thread_mgr.GetFocus() {
                tsf_step(format!(
                    "[tsf] open_session: current focus raw={:p} matches_doc_mgr={}",
                    current_focus.as_raw(),
                    current_focus.as_raw() == doc_mgr.as_raw()
                ));
            }
            if let Ok(ks) = self.thread_mgr.cast::<ITfKeystrokeMgr>() {
                tsf_step(format!(
                    "[tsf] open_session: GetForeground -> {:?}",
                    ks.GetForeground()
                ));
            }
            if self.state.tip_clsid == registry::WETYPE {
                if let Ok(thread) = self.thread_mgr.cast::<ITfCompartmentMgr>() {
                    log_compartment_snapshot("thread.before", &thread);
                    initialize_keyboard_compartments(&thread, self.client_id);
                }
            } else if self.state.tip_clsid == registry::GOOGLE_JA {
                // Japanese TIPs can start closed at thread scope even when the
                // document and global compartments already advertise native mode.
                use windows::Win32::UI::TextServices::{
                    TF_CONVERSIONMODE_FULLSHAPE, TF_CONVERSIONMODE_ROMAN,
                };
                if let Ok(thread) = self.thread_mgr.cast::<ITfCompartmentMgr>() {
                    let mode = TF_CONVERSIONMODE_NATIVE
                        | TF_CONVERSIONMODE_FULLSHAPE
                        | TF_CONVERSIONMODE_ROMAN;
                    set_compartment_i4(
                        &thread,
                        self.client_id,
                        &GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION,
                        mode as i32,
                    );
                    set_compartment_i4(
                        &thread,
                        self.client_id,
                        &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
                        1,
                    );
                }
            }
            self.settle_focus_async("open_session_set_focus");

            Some(TsfSession {
                doc_mgr,
                context: ctx,
                text_store: store_iface,
                capture_editor: text_inner.is_headless_editor(),
                text: text_inner,
                pending_commit: None,
                pages: Default::default(),
                sta: self,
            })
        }
    }
}

impl Drop for TsfSession {
    fn drop(&mut self) {
        self.sta.state.set_active_context(None);
        unsafe {
            let _ = self.sta.thread_mgr.SetFocus(None);
            if !self.text.hwnd().is_invalid() {
                let _ = self.sta.thread_mgr.AssociateFocus(self.text.hwnd(), None);
            }
            self.sta.state.notify_pop_context(&self.context);
            let _ = self.doc_mgr.Pop(0);
        }
        self.sta.pump_thread_messages("destroy_session_clear_focus");
    }
}

impl TsfSession {
    fn snapshot(&self) -> Option<tsf_candidates::Snapshot> {
        unsafe { tsf_candidates::snapshot(&self.sta.thread_mgr, Some(&self.doc_mgr)) }
    }

    pub(super) fn process_key(&mut self, key: &KeyEvent) -> bool {
        self.sta.pump_thread_messages("process_key_pre");
        let down = key.modifier & (1 << 30) == 0;
        let navigation = matches!(
            key.keycode,
            key::Prior
                | key::Next
                | key::equal
                | key::minus
                | key::Left
                | key::Right
                | key::Up
                | key::Down
        );
        let before = if down && navigation && key.modifier & (1 | 4 | 8) == 0 {
            self.snapshot()
        } else {
            None
        };
        let preedit = self.text.snapshot_utf8();
        let handled = self.dispatch_key(key);
        if handled && down {
            if preedit != self.text.snapshot_utf8() {
                self.pages = Default::default();
            } else if let Some(before) = before {
                if let Some(after) = self.snapshot() {
                    self.pages.observe(key.keycode, &before.menu, &after.menu);
                } else {
                    self.pages = Default::default();
                }
            }
        }
        handled
    }

    fn dispatch_key(&mut self, key: &KeyEvent) -> bool {
        let text = &self.text;
        let rime_mod = key.modifier;
        let is_keyup = (rime_mod & (1 << 30)) != 0;
        let is_alt = (rime_mod & 8) != 0;
        let is_ctrl = (rime_mod & 4) != 0;
        if (is_ctrl || is_alt) && !(is_ctrl && is_alt) {
            tsf_step("[tsf] process_key: plain Ctrl/Alt chord ignored");
            return false;
        }

        let vk = win_keymap::rime_to_vk(key.keycode);
        let lparam = win_keymap::make_l_key_data(vk, is_keyup, is_alt);
        let wparam = windows::Win32::Foundation::WPARAM(vk.0 as usize);
        self.sta.install_key_state(key.keycode, key.modifier);

        let ks: ITfKeystrokeMgr = match self.sta.thread_mgr.cast() {
            Ok(k) => k,
            Err(e) => {
                tsf_step(format!(
                    "[tsf] process_key: QI(ITfKeystrokeMgr) failed: {:?}",
                    e
                ));
                return false;
            }
        };

        if unsafe { self.sta.thread_mgr.GetFocus() }.as_ref().ok() != Some(&self.doc_mgr) {
            tracing::warn!("TSF document lost focus, refusing key");
            return false;
        }

        let lparam = windows::Win32::Foundation::LPARAM(lparam as isize);
        let tested = unsafe {
            if is_keyup {
                ks.TestKeyUp(wparam, lparam)
            } else {
                ks.TestKeyDown(wparam, lparam)
            }
        }
        .map(|b| b.as_bool())
        .unwrap_or(false);

        tsf_step(format!(
            "[tsf] process_key: vk=0x{:X} test_{} -> {}",
            vk.0,
            if is_keyup { "up" } else { "down" },
            tested
        ));

        if !tested {
            return false;
        }

        // An IME can finish a composition by pasting into the focused control
        // instead of writing the text store. Sample only this key's edit, not
        // ambient clipboard contents or text left over from an earlier key.
        let capture_edit = self.capture_editor && !is_keyup && text.is_composing();
        if capture_edit && !text.begin_editor_input() {
            // The TIP may paste to another session even when its own TSF
            // document still has focus. Do not dispatch an unrouteable key.
            tracing::warn!("TSF editor unavailable, refusing key");
            return false;
        }
        let handled = unsafe {
            if is_keyup {
                ks.KeyUp(wparam, lparam)
            } else {
                ks.KeyDown(wparam, lparam)
            }
        }
        .map(|b| b.as_bool())
        .unwrap_or(false);

        tsf_step(format!(
            "[tsf] process_key: key_{} -> {} text='{}'",
            if is_keyup { "up" } else { "down" },
            handled,
            text.snapshot_utf8()
        ));

        if !is_keyup && handled {
            self.sta.settle_focus_async("process_key_post");
        } else {
            self.sta.pump_thread_messages("process_key_post");
        }
        let edited = if capture_edit && handled {
            text.take_editor_input()
        } else {
            None
        };
        self.collect_commit(edited);
        handled
    }

    pub(super) fn get_context(&mut self) -> RimeContextProto {
        self.sta.pump_thread_messages("get_context_pre");
        self.collect_commit(None);
        let s = self.text.snapshot_utf8();
        let mut menu = self.snapshot().map(|page| page.menu);
        if let Some(menu) = &mut menu {
            self.pages.apply(menu);
        }
        RimeContextProto {
            composition: if s.is_empty() {
                None
            } else {
                Some(crate::proto::rime_service_v2::CompositionProto {
                    length: s.len() as i32,
                    cursor_pos: s.len() as i32,
                    sel_start: 0,
                    sel_end: s.len() as i32,
                    preedit: s,
                })
            },
            menu,
            commit_text_preview: self.pending_commit.clone().unwrap_or_default(),
        }
    }

    fn tap(&mut self, keycode: u32) -> bool {
        let handled = self.process_key(&KeyEvent {
            keycode,
            modifier: 0,
        });
        self.process_key(&KeyEvent {
            keycode,
            modifier: 1 << 30,
        });
        handled
    }

    // Numeric keys may extend the composition (e.g. V mode). Move the native
    // highlight one step at a time. Never confirm an unknown or changed page.
    fn move_highlight(
        &mut self,
        page: &mut tsf_candidates::Snapshot,
        index: usize,
        preedit: &str,
    ) -> bool {
        while page.selection != Some(index) {
            let Some(current) = page.selection else {
                return false;
            };
            let (horizontal, vertical, expected) = if current < index {
                (key::Right, key::Down, current + 1)
            } else {
                (key::Left, key::Up, current - 1)
            };
            for arrow in [horizontal, vertical] {
                self.tap(arrow);
                let Some(next) = self.snapshot() else {
                    return false;
                };
                if !page.same_page(&next)
                    || self.text.snapshot_utf8() != preedit
                    || self.pending_commit.is_some()
                {
                    return false;
                }
                if next.selection == Some(expected) {
                    *page = next;
                    break;
                }
                if next.selection != Some(current) || arrow == vertical {
                    return false;
                }
            }
        }
        true
    }

    pub(super) fn select_candidate(&mut self, index: usize) -> bool {
        use windows::Win32::UI::TextServices::ITfCandidateListUIElementBehavior;
        self.sta.pump_thread_messages("select_candidate_pre");
        self.collect_commit(None);
        let Some(mut page) = self.snapshot() else {
            return false;
        };
        if index >= page.menu.candidates.len() || self.pending_commit.is_some() {
            return false;
        }
        let before = self.text.snapshot_utf8();
        // WeType 3.0.5's Finalize writes the selected text but leaves its
        // external engine composing the original input. Choose native keyboard
        // confirmation up front, never a second confirmation after Finalize.
        let behavior = if self.sta.state.tip_clsid == registry::WETYPE {
            None
        } else {
            match page.list.cast::<ITfCandidateListUIElementBehavior>() {
                Ok(behavior) => Some(behavior),
                Err(e) if e.code() == windows::Win32::Foundation::E_NOINTERFACE => None,
                Err(_) => return false,
            }
        };
        let accepted = match behavior {
            Some(behavior) => {
                // Do not retry with keys if a Behavior operation fails: the TIP
                // could already have changed state during SetSelection.
                let ok = unsafe { page.finalize(&behavior, index, || self.snapshot()) };
                self.sta.settle_focus_async("select_candidate_post");
                self.collect_commit(None);
                ok
            }
            None => {
                if !self.move_highlight(&mut page, index, &before) {
                    return false;
                }
                self.tap(key::space)
            }
        };
        // A dismissed UI by itself is not a commit. Partial selection must
        // actually advance the native composition; keep it available to Rime.
        let after = self.text.snapshot_utf8();
        let advanced = accepted
            && !after.is_empty()
            && (before != after || self.snapshot().is_some_and(|next| !page.same_page(&next)));
        if self.pending_commit.is_some() || advanced {
            self.pages = Default::default();
            true
        } else {
            false
        }
    }
}
