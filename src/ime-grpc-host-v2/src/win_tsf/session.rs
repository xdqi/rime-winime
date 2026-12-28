//! One STA-owned TSF document, its input state and its pending commits.

mod keystroke;
mod selection;

use super::apartment::Apartment;
use super::diag::tsf_step;
use super::profile::{
    initialize_keyboard_compartments, log_compartment_snapshot, set_compartment_i4,
};
use super::readiness::Readiness;
use super::text_store::{TextStoreAcp, TextStoreInner};
use super::tip_policy::{self, ThreadMode};
use super::{host_context, tsf_candidates};
use crate::win_model::Context;
use std::sync::Arc;
use windows::core::Interface;
use windows::Win32::UI::TextServices::{
    ITextStoreACP, ITfCompartmentMgr, ITfContext, ITfDocumentMgr, ITfKeystrokeMgr,
    GUID_COMPARTMENT_EMPTYCONTEXT, GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION,
    GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
};

pub(super) struct TsfSession {
    doc_mgr: ITfDocumentMgr,
    context: ITfContext,
    #[allow(dead_code)]
    text_store: ITextStoreACP,
    pub(super) text: Arc<TextStoreInner>,
    pub(super) pending_commit: Option<String>,
    pages: tsf_candidates::PageState,
    readiness: Option<Readiness>,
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

            let text_inner = TextStoreInner::new_with_activity(self.state.activity.clone());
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
            let (doc_mgr, ctx) = host_context::adapt(
                doc_mgr,
                ctx,
                &store_iface,
                self.state.tip_clsid,
                self.state.activity.clone(),
            )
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
            match tip_policy::thread_mode(self.state.tip_clsid) {
                ThreadMode::Unchanged => {}
                ThreadMode::InitializeKeyboard => {
                    if let Ok(thread) = self.thread_mgr.cast::<ITfCompartmentMgr>() {
                        log_compartment_snapshot("thread.before", &thread);
                        initialize_keyboard_compartments(&thread, self.client_id);
                    }
                }
                ThreadMode::OpenWithConversion(mode) => {
                    if let Ok(thread) = self.thread_mgr.cast::<ITfCompartmentMgr>() {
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
                readiness: self.ui_less.then(Readiness::default),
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
    // External clear sends Escape and reads only the commit. Also check before
    // the next down, not just on GetContext. EnumUIElements uses this registry:
    // requiring it to be empty avoids interpreting a failed menu read as idle.
    fn recover_readiness(&mut self, preedit: &str) {
        if let Some(readiness) = &mut self.readiness {
            let state = &self.sta.state;
            readiness.recover_if_ended(state.activity.revision(), || {
                preedit.is_empty()
                    && !self.text.is_composing()
                    && self.pending_commit.is_none()
                    && state
                        .ui_elements
                        .try_lock()
                        .is_ok_and(|elements| elements.is_empty())
            });
        }
    }

    fn snapshot(&self) -> Option<tsf_candidates::Snapshot> {
        unsafe { tsf_candidates::snapshot(&self.sta.thread_mgr, Some(&self.doc_mgr)) }
    }

    pub(super) fn get_context(&mut self) -> Context {
        self.sta.pump_thread_messages("get_context_pre");
        self.collect_commit(None);
        let s = self.text.snapshot_utf8();
        self.recover_readiness(&s);
        let mut menu = self.snapshot().map(|page| page.menu);
        if let Some(menu) = &mut menu {
            self.pages.apply(menu);
        }
        Context {
            composition: if s.is_empty() {
                None
            } else {
                Some(crate::win_model::Composition {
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
}
