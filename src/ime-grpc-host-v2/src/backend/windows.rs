//! The Windows executable's v2 adapter. IMM runs on this thread; the TSF
//! caller must remain cancellable while its STA finishes a submitted job.

use super::RimeBackend;
use crate::proto::rime_service_v2 as rpc;
#[cfg(feature = "imm-backend")]
use crate::win_backend::WindowsBackend;
#[cfg(feature = "imm-backend")]
use crate::win_imm::ImmRimeAdapter;
use crate::win_model;
use crate::win_tsf::TsfRimeAdapter;

impl From<&rpc::KeyEvent> for win_model::KeyEvent {
    fn from(key: &rpc::KeyEvent) -> Self {
        Self {
            keycode: key.keycode,
            modifier: key.modifier,
        }
    }
}

impl From<win_model::Menu> for rpc::MenuProto {
    fn from(m: win_model::Menu) -> Self {
        Self {
            page_size: m.page_size,
            page_no: m.page_no,
            is_last_page: m.is_last_page,
            highlighted_candidate_index: m.highlighted_candidate_index,
            num_candidates: m.num_candidates,
            select_keys: m.select_keys,
            candidates: m
                .candidates
                .into_iter()
                .map(|c| rpc::CandidateProto {
                    text: c.text,
                    comment: c.comment,
                    quality: c.quality,
                })
                .collect(),
        }
    }
}

// Preserve the original public helpers while native dispatch uses owned menus.
#[cfg(feature = "imm-backend")]
pub fn get_candidate_list(himc: windows::Win32::UI::Input::Ime::HIMC) -> Option<rpc::MenuProto> {
    crate::win_imm::imm_ops::candidate_menu(himc).map(Into::into)
}

/// # Safety
/// Both COM interfaces must be valid for use on the calling apartment.
pub unsafe fn menu_from_ui_element_mgr(
    thread_mgr: &windows::Win32::UI::TextServices::ITfThreadMgr,
    doc: Option<&windows::Win32::UI::TextServices::ITfDocumentMgr>,
) -> Option<rpc::MenuProto> {
    unsafe { crate::win_tsf::tsf_candidates::native_menu(thread_mgr, doc) }.map(Into::into)
}

impl From<win_model::Context> for rpc::RimeContextProto {
    fn from(context: win_model::Context) -> Self {
        Self {
            composition: context.composition.map(|c| rpc::CompositionProto {
                length: c.length,
                cursor_pos: c.cursor_pos,
                sel_start: c.sel_start,
                sel_end: c.sel_end,
                preedit: c.preedit,
            }),
            menu: context.menu.map(Into::into),
            commit_text_preview: context.commit_text_preview,
        }
    }
}

#[cfg(feature = "imm-backend")]
impl ImmRimeAdapter {
    /// Preserve the direct test API without making native dispatch asynchronous.
    pub async fn process_vk(
        &mut self,
        session_id: usize,
        vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY,
        modifiers: u32,
        is_keyup: bool,
    ) -> bool {
        self.dispatch_vk(session_id, vk, modifiers, is_keyup)
    }
}

#[cfg(feature = "imm-backend")]
#[tonic::async_trait]
impl RimeBackend for ImmRimeAdapter {
    async fn open_session(&mut self) -> Option<usize> {
        self.open()
    }

    async fn destroy_session(&mut self, id: usize) {
        self.close(id);
    }

    async fn process_key(&mut self, id: usize, key: &rpc::KeyEvent) -> bool {
        self.key(id, &key.into())
    }

    async fn get_context(&mut self, id: usize) -> rpc::RimeContextProto {
        self.context(id).into()
    }

    async fn get_commit(&mut self, id: usize) -> Option<String> {
        self.take_commit(id)
    }

    async fn select_candidate(&mut self, id: usize, index: usize) -> bool {
        self.select(id, index)
    }
}

#[tonic::async_trait]
impl RimeBackend for TsfRimeAdapter {
    async fn open_session(&mut self) -> Option<usize> {
        self.open_async().await
    }

    async fn destroy_session(&mut self, id: usize) {
        self.close_async(id).await;
    }

    async fn process_key(&mut self, id: usize, key: &rpc::KeyEvent) -> bool {
        self.key_async(id, &key.into()).await
    }

    async fn get_context(&mut self, id: usize) -> rpc::RimeContextProto {
        self.context_async(id).await.into()
    }

    async fn get_commit(&mut self, id: usize) -> Option<String> {
        self.take_commit_async(id).await
    }

    async fn select_candidate(&mut self, id: usize, index: usize) -> bool {
        self.select_async(id, index).await
    }
}
