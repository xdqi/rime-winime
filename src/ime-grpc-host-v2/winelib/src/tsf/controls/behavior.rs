//! Scripted TIP faces, driven through Session::select and real ABI callbacks.
use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Case {
    Deferred,
    Stale,
    Reject,
    Close,
    Vanish,
}

#[derive(Clone, Copy)]
enum Action {
    Begin,
    Highlight(u32),
    Write,
    End,
}

#[winelib::implement(com::ITfEditSession)]
struct Edit {
    ctx: com::ITfContext,
    client: u32,
    action: Cell<Action>,
    selection: Cell<u32>,
    composition: Cell<Option<com::ITfComposition>>,
}
impl Edit {
    unsafe fn apply(&self, cookie: u32) -> com::Result<()> {
        match self.action.get() {
            Action::Highlight(index) => self.selection.set(index),
            Action::End => {
                let c = self.composition.take().ok_or(NOT_IMPL)?;
                ok(w::ITfComposition_EndComposition(c.as_raw(), cookie))?;
            }
            action => {
                let begin = matches!(action, Action::Begin);
                let insert = self.ctx.cast::<com::ITfInsertAtSelection>()?;
                let text = mem::wstr(if begin { "a" } else { "b" }).map_err(|_| OOM)?;
                let range = com::ITfRange::from_raw(output(|out| {
                    w::ITfInsertAtSelection_InsertTextAtSelection(
                        insert.as_raw(),
                        cookie,
                        0,
                        text.as_ptr(),
                        1,
                        out,
                    )
                })?)?;
                if begin {
                    let cc = self.ctx.cast::<com::ITfContextComposition>()?;
                    self.composition
                        .set(Some(com::ITfComposition::from_raw(output(|out| {
                            w::ITfContextComposition_StartComposition(
                                cc.as_raw(),
                                cookie,
                                range.as_raw(),
                                ptr::null_mut(),
                                out,
                            )
                        })?)?));
                }
            }
        }
        Ok(())
    }
}
impl com::ITfEditSession_Impl for Edit {
    unsafe fn DoEditSession(&self, cookie: u32) -> i32 {
        self.apply(cookie).err().unwrap_or(0)
    }
}

#[winelib::implement(com::ITfCandidateListUIElementBehavior)]
struct List {
    edit: com::ComObject<Edit>,
    ui: com::ITfUIElementMgr,
    registration: Cell<Option<u32>>,
    case: Case,
    requested: Cell<Option<u32>>,
    finalized: Cell<u32>,
}
impl List {
    unsafe fn request(&self, action: Action) -> com::Result<()> {
        self.edit.action.set(action);
        let deferred = matches!(action, Action::Highlight(_));
        let mut status = mem::new(-1i32).map_err(|_| OOM)?;
        ok(w::ITfContext_RequestEditSession(
            self.edit.ctx.as_raw(),
            self.edit.client,
            self.edit.as_raw(),
            if deferred { 6 | 8 } else { 6 | 1 },
            &mut *status,
        ))?;
        if deferred && *status == 0x40300 {
            Ok(())
        } else if deferred {
            Err(NOT_IMPL)
        } else {
            ok(*status)
        }
    }
    unsafe fn close(&self) -> com::Result<()> {
        self.ui
            .EndUIElement(self.registration.take().ok_or(NOT_IMPL)?)
    }
    unsafe fn choose(&self, index: u32) -> com::Result<()> {
        if self.requested.replace(Some(index)).is_some() || index != 3 {
            return Err(NOT_IMPL);
        }
        match self.case {
            Case::Deferred | Case::Reject => self.request(Action::Highlight(index)),
            Case::Stale => Ok(()),
            Case::Close | Case::Vanish => {
                self.edit.selection.set(index);
                if self.case == Case::Close {
                    self.request(Action::Write)?;
                }
                self.close()
            }
        }
    }
}
impl com::ITfCandidateListUIElementBehavior_Impl for List {
    unused! {GetDescription(Out); GetGUID(*mut GUID); Show(i32); IsShown(*mut i32);
    GetUpdatedFlags(*mut u32); GetDocumentMgr(Out); SetPageIndex(*mut u32,u32); Abort();}
    unsafe fn GetCount(&self, count: *mut u32) -> i32 {
        *count = 4;
        0
    }
    unsafe fn GetCurrentPage(&self, page: *mut u32) -> i32 {
        *page = 1;
        0
    }
    unsafe fn GetPageIndex(&self, starts: *mut u32, n: u32, count: *mut u32) -> i32 {
        if n < 2 {
            return NOT_IMPL;
        }
        *starts = 0;
        *starts.add(1) = 2;
        *count = 2;
        0
    }
    unsafe fn GetString(&self, i: u32, out: Out) -> i32 {
        let Ok(s) = com::BSTR::from_wide(&[0x4e00 + i as u16]) else {
            return OOM;
        };
        *out = winelib::abi(s.into_raw());
        0
    }
    unsafe fn GetSelection(&self, out: *mut u32) -> i32 {
        *out = self.edit.selection.get();
        0
    }
    unsafe fn SetSelection(&self, index: u32) -> i32 {
        self.choose(index).err().unwrap_or(0)
    }
    unsafe fn Finalize(&self) -> i32 {
        self.finalized.set(self.finalized.get() + 1);
        if self.case != Case::Deferred || self.edit.selection.get() != 3 {
            return NOT_IMPL;
        }
        self.request(Action::End)
            .and_then(|_| self.close())
            .err()
            .unwrap_or(0)
    }
}

pub(super) unsafe fn exercise(session: &mut Session) -> com::Result<()> {
    use Case::*;
    for case in [Deferred, Stale, Reject, Close, Vanish] {
        let list = List {
            edit: Edit {
                ctx: com::ITfContext::from_borrowed(session.editor.context_face())?,
                client: session.activation.as_ref().unwrap().client,
                action: Cell::new(Action::Begin),
                selection: Cell::new(2),
                composition: Cell::default(),
            }
            .into_com()?,
            ui: session.manager().cast()?,
            registration: Cell::default(),
            case,
            requested: Cell::default(),
            finalized: Cell::default(),
        }
        .into_com()?;
        list.request(Action::Begin)?;
        let mut show = 1;
        let id = list.ui.BeginUIElement(Some(&list.cast()?), &mut show)?;
        list.registration.set(Some(id));
        assert_eq!(show, 0);
        assert!(!session.select(2).unwrap());
        assert_eq!(list.requested.get(), None);
        let result = session.select(1).unwrap();
        assert_eq!(list.requested.get(), Some(3), "{case:?}");
        assert_eq!(
            list.finalized.get(),
            u32::from(matches!(case, Deferred | Reject)),
            "{case:?}"
        );
        assert_eq!(result, matches!(case, Deferred | Close), "{case:?}");
        if case != Deferred {
            assert_eq!(session.take_commit(), None);
            if list.registration.get().is_some() {
                list.close()?;
            }
            list.request(Action::End)?;
        }
        assert_eq!(
            session.take_commit().as_deref(),
            Some(if case == Close { "ab" } else { "a" })
        );
        assert_eq!(session.take_commit(), None);
        assert!(session.host.state.ui.is_empty());
    }
    Ok(())
}
