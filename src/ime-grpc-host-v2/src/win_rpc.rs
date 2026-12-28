//! v2 conversions shared by the Windows EXE and the Linux reactor.
use crate::proto::rime_service_v2 as rpc;
use crate::win_model;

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
