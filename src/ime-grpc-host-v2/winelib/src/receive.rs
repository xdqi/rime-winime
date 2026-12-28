//! Copy while PE storage is still valid. A failed copy is not an acceptance.
use crate::win_model::{Candidate, Composition, Context, Menu};
use ime_companion_abi as abi;
use std::ffi::c_void;

#[derive(Debug, PartialEq)]
pub enum Owned {
    Context(Context),
    Commit(Option<String>),
}

unsafe fn copy(view: &abi::Snapshot, op: u32) -> Result<Owned, i32> {
    if op == abi::COMMIT {
        return match (view.flags, unsafe { view.commit.read()? }) {
            (0, None) => Ok(Owned::Commit(None)),
            (abi::HAS_COMMIT, Some(s)) => Ok(Owned::Commit(Some(s.to_owned()))),
            _ => Err(abi::INVALID),
        };
    }
    let text = |s: &abi::Text| unsafe { s.read() }.map(|s| s.unwrap_or_default().to_owned());
    if op != abi::CONTEXT
        || view.flags & !(abi::HAS_COMPOSITION | abi::HAS_MENU | abi::LAST_PAGE) != 0
    {
        return Err(abi::INVALID);
    }
    let mut context = Context {
        commit_text_preview: text(&view.preview)?,
        ..Default::default()
    };
    if view.flags & abi::HAS_COMPOSITION != 0 {
        context.composition = Some(Composition {
            preedit: text(&view.preedit)?,
            length: view.length,
            cursor_pos: view.cursor,
            sel_start: view.start,
            sel_end: view.end,
        });
    }
    if view.flags & abi::HAS_MENU != 0 {
        let source = unsafe { abi::checked_slice(view.items, view.count)? };
        let mut candidates = Vec::new();
        candidates
            .try_reserve_exact(source.len())
            .map_err(|_| abi::INVALID)?;
        for c in source {
            candidates.push(Candidate {
                text: text(&c.text)?,
                comment: text(&c.comment)?,
                quality: c.quality,
            });
        }
        context.menu = Some(Menu {
            candidates,
            page_size: view.page_size,
            page_no: view.page,
            is_last_page: view.flags & abi::LAST_PAGE != 0,
            highlighted_candidate_index: view.highlight,
            num_candidates: view.total,
            select_keys: text(&view.select_keys)?,
        });
    } else if view.count != 0 || view.flags & abi::LAST_PAGE != 0 {
        return Err(abi::INVALID);
    }
    Ok(Owned::Context(context))
}

pub struct Receiver<'a> {
    pub op: u32,
    pub accept: &'a dyn Fn() -> bool,
    pub value: Option<Owned>,
}

#[winelib::callback]
pub unsafe fn observe(cookie: *mut c_void, result: *const abi::Snapshot) -> i32 {
    let outcome = std::panic::catch_unwind(|| {
        if cookie.is_null() || !cookie.cast::<Receiver>().is_aligned() {
            return 0;
        }
        // The caller owns this slot on the entry thread for the duration of the call.
        let receiver = unsafe { &mut *cookie.cast::<Receiver>() };
        if receiver.value.is_some() {
            return 0;
        }
        let Ok(snapshot) = (unsafe { abi::checked_slice(result, 1) }) else {
            return 0;
        };
        let Ok(owned) = (unsafe { copy(&snapshot[0], receiver.op) }) else {
            return 0;
        };
        receiver.value = Some(owned);
        (receiver.accept)() as i32
    });
    outcome.unwrap_or_else(|payload| {
        std::mem::forget(payload);
        abi::TERMINAL
    })
}
const _: abi::Observe = observe;

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    fn receive(view: &abi::Snapshot, op: u32) -> Option<Owned> {
        let mut slot = Receiver {
            op,
            accept: &|| true,
            value: None,
        };
        let accepted = unsafe { observe(ptr::from_mut(&mut slot).cast(), view) };
        assert_eq!(accepted, slot.value.is_some() as i32);
        slot.value
    }

    #[test]
    fn owns_strings_and_keeps_page_metadata() {
        let preedit = String::from("ni'hao");
        let text = String::from("你好\r\n世界");
        let item = abi::Candidate {
            text: abi::Text::borrowed(&text),
            comment: abi::Text::borrowed("note"),
            quality: 0.25,
        };
        let view = abi::Snapshot {
            preedit: abi::Text::borrowed(&preedit),
            preview: abi::Text::borrowed("preview"),
            select_keys: abi::Text::borrowed("abc"),
            items: &item,
            count: 1,
            flags: abi::HAS_COMPOSITION | abi::HAS_MENU | abi::LAST_PAGE,
            length: 6,
            cursor: 3,
            start: 1,
            end: 4,
            page_size: 3,
            page: 2,
            highlight: 0,
            total: 1,
            ..Default::default()
        };
        let Some(Owned::Context(context)) = receive(&view, abi::CONTEXT) else {
            panic!("lost context")
        };
        drop(text);
        drop(preedit);
        assert_eq!(context.commit_text_preview, "preview");
        assert_eq!(
            context.composition.unwrap(),
            Composition {
                preedit: "ni'hao".into(),
                length: 6,
                cursor_pos: 3,
                sel_start: 1,
                sel_end: 4
            }
        );
        assert_eq!(
            context.menu.unwrap(),
            Menu {
                candidates: vec![Candidate {
                    text: "你好\r\n世界".into(),
                    comment: "note".into(),
                    quality: 0.25
                }],
                page_size: 3,
                page_no: 2,
                is_last_page: true,
                highlighted_candidate_index: 0,
                num_candidates: 1,
                select_keys: "abc".into()
            }
        );
    }

    #[test]
    fn missing_and_empty_commits_are_distinct() {
        let mut view = abi::Snapshot::default();
        assert_eq!(receive(&view, abi::COMMIT), Some(Owned::Commit(None)));
        view.flags = abi::HAS_COMMIT;
        view.commit = abi::Text::borrowed("");
        assert_eq!(
            receive(&view, abi::COMMIT),
            Some(Owned::Commit(Some(String::new())))
        );
    }

    #[test]
    fn inconsistent_commit_presence_is_rejected() {
        let mut view = abi::Snapshot {
            commit: abi::Text::borrowed("unacknowledged"),
            ..Default::default()
        };
        assert_eq!(receive(&view, abi::COMMIT), None);
        view.commit = abi::Text::borrowed("");
        assert_eq!(receive(&view, abi::COMMIT), None);
        view.flags = abi::HAS_COMMIT;
        view.commit = abi::Text::default();
        assert_eq!(receive(&view, abi::COMMIT), None);
    }

    #[test]
    fn invalid_snapshots_are_not_accepted() {
        let mut view = abi::Snapshot {
            flags: abi::HAS_MENU,
            count: 1,
            ..Default::default()
        };
        assert_eq!(receive(&view, abi::CONTEXT), None);
        view.items = ptr::dangling();
        view.count = usize::MAX;
        assert_eq!(receive(&view, abi::CONTEXT), None);
        let bad = [0xff];
        view = abi::Snapshot {
            flags: abi::HAS_COMMIT,
            commit: abi::Text {
                data: bad.as_ptr(),
                len: 1,
            },
            ..Default::default()
        };
        assert_eq!(receive(&view, abi::CONTEXT), None);
        assert_eq!(receive(&view, abi::COMMIT), None);
    }
}
