//! Local notifications use the adapted document and context, never Wine's
//! backing objects. Snapshot Rc handles before any potentially reentrant call.
use super::*;
use std::collections::BTreeMap;
const INVALID: i32 = 0x80070057u32 as i32;
const NO_CONNECTION: i32 = 0x80040200u32 as i32;

#[derive(Default)]
pub(super) struct Observers {
    next: Cell<u32>,
    sinks: RefCell<BTreeMap<u32, Rc<Observer>>>,
}

enum Observer {
    Document(com::ITfThreadMgrEventSink),
    Focus(com::ITfThreadFocusSink),
    Profile(com::ITfInputProcessorProfileActivationSink),
    Language(com::ITfActiveLanguageProfileNotifySink),
    Edit(com::ITfTextEditSink),
}
impl Observers {
    pub unsafe fn advise(
        &self,
        context: bool,
        iid: *const GUID,
        target: Obj,
        out: *mut u32,
    ) -> Option<i32> {
        if iid.is_null() || target.is_null() || out.is_null() {
            return Some(INVALID);
        }
        let id = value(&*iid);
        macro_rules! subscribe {
            ($ty:ident,$variant:ident) => {{
                *out = 0;
                let sink =
                    match com::IUnknown::from_borrowed(target).and_then(|s| s.cast::<com::$ty>()) {
                        Ok(s) => s,
                        Err(e) => return Some(e),
                    };
                Observer::$variant(sink)
            }};
        }
        let observer = if context {
            if id != value(&com::ITfTextEditSink::IID) {
                return None;
            }
            subscribe!(ITfTextEditSink, Edit)
        } else if id == value(&com::ITfThreadMgrEventSink::IID) {
            subscribe!(ITfThreadMgrEventSink, Document)
        } else if id == value(&com::ITfThreadFocusSink::IID) {
            subscribe!(ITfThreadFocusSink, Focus)
        } else if id == value(&com::ITfInputProcessorProfileActivationSink::IID) {
            subscribe!(ITfInputProcessorProfileActivationSink, Profile)
        } else if id == value(&com::ITfActiveLanguageProfileNotifySink::IID) {
            subscribe!(ITfActiveLanguageProfileNotifySink, Language)
        } else {
            return None;
        };
        let n = self.next.get();
        if n >= 0x0fff_ffff {
            return Some(OOM);
        }
        self.next.set(n + 1);
        let cookie = 0xb000_0000 | n;
        self.sinks.borrow_mut().insert(cookie, Rc::new(observer));
        *out = cookie;
        Some(0)
    }
    pub fn unadvise(&self, cookie: u32) -> Option<i32> {
        if cookie >> 28 != 0xb {
            return None;
        }
        let removed = self.sinks.borrow_mut().remove(&cookie);
        Some(if removed.is_some() { 0 } else { NO_CONNECTION })
    }
    pub fn clear(&self) {
        self.sinks.take();
    }
    pub fn is_empty(&self) -> bool {
        self.sinks.borrow().is_empty()
    }
    fn each(&self, mut f: impl FnMut(&Observer)) {
        let targets = self.sinks.borrow().clone();
        for (cookie, sink) in targets {
            if self.sinks.borrow().contains_key(&cookie) {
                f(&sink);
            }
        }
    }
    pub unsafe fn focus(&self, doc: Obj, old: Obj, recycled: bool) {
        self.each(|sink| match sink {
            // Match the Windows host: pooled Sogou retains memory on each
            // additional proxy focus event. Native and thread focus stay live.
            Observer::Document(s) if !recycled => {
                w::ITfThreadMgrEventSink_OnSetFocus(s.as_raw(), doc, old);
            }
            Observer::Focus(s) if doc.is_null() && !old.is_null() => {
                w::ITfThreadFocusSink_OnKillThreadFocus(s.as_raw());
            }
            Observer::Focus(s) if !doc.is_null() && old.is_null() => {
                w::ITfThreadFocusSink_OnSetThreadFocus(s.as_raw());
            }
            _ => (),
        });
    }
    pub unsafe fn document(&self, doc: Obj, ctx: Obj, push: bool) {
        self.each(|sink| {
            if let Observer::Document(s) = sink {
                if push {
                    w::ITfThreadMgrEventSink_OnInitDocumentMgr(s.as_raw(), doc);
                } else {
                    w::ITfThreadMgrEventSink_OnPopContext(s.as_raw(), ctx);
                }
            }
        });
        self.each(|sink| {
            if let Observer::Document(s) = sink {
                if push {
                    w::ITfThreadMgrEventSink_OnPushContext(s.as_raw(), ctx);
                } else {
                    w::ITfThreadMgrEventSink_OnUninitDocumentMgr(s.as_raw(), doc);
                }
            }
        });
    }
    pub unsafe fn profile(&self, profile: &profile::Profile, active: bool) {
        let Ok(p) = mem::new(profile.record()) else {
            return;
        };
        self.each(|sink| match sink {
            Observer::Profile(s) => {
                w::ITfInputProcessorProfileActivationSink_OnActivated(
                    s.as_raw(),
                    1,
                    p.langid,
                    &p.clsid,
                    &p.catid,
                    &p.guidProfile,
                    Default::default(),
                    u32::from(active),
                );
            }
            Observer::Language(s) => {
                w::ITfActiveLanguageProfileNotifySink_OnActivated(
                    s.as_raw(),
                    &p.clsid,
                    &p.guidProfile,
                    i32::from(active),
                );
            }
            _ => (),
        });
    }
    pub unsafe fn end_edit(&self, context: Obj, cookie: u32, record: Obj) {
        self.each(|sink| {
            if let Observer::Edit(s) = sink {
                w::ITfTextEditSink_OnEndEdit(s.as_raw(), context, cookie, record);
            }
        });
    }
}

// An ITfSourceSingle registration is per (client, IID). Do not replace an
// unrelated provider when another service registers its own single sink.
#[derive(Default)]
pub(super) struct Singles(RefCell<BTreeMap<(u32, u128), Rc<com::IUnknown>>>);
impl Singles {
    pub fn clear(&self) {
        self.0.take();
    }
    pub unsafe fn provider(&self, id: *const GUID, out: Out) -> Option<i32> {
        if id.is_null() || out.is_null() {
            return Some(INVALID);
        }
        *out = Slot::default();
        let providers: Vec<_> = self
            .0
            .borrow()
            .iter()
            .filter(|((_, iid), _)| *iid == value(&com::ITfFunctionProvider::IID))
            .map(|(_, v)| v.clone())
            .collect();
        for provider in providers {
            let Ok(p) = provider.cast::<com::ITfFunctionProvider>() else {
                continue;
            };
            let Ok(mut ty) = mem::new(GUID::default()) else {
                return Some(OOM);
            };
            if w::ITfFunctionProvider_GetType(p.as_raw(), &mut *ty) == 0
                && value(&ty) == value(&*id)
            {
                *out = winelib::abi(p.into_raw());
                return Some(0);
            }
        }
        None
    }
}
impl com::ITfSourceSingle_Impl for Host {
    unsafe fn AdviseSingleSink(&self, tid: u32, id: *const GUID, target: Obj) -> i32 {
        if id.is_null() || target.is_null() {
            return INVALID;
        }
        let iid = value(&*id);
        let sink = match qi(target, iid).and_then(|raw| com::IUnknown::from_raw(raw)) {
            Ok(s) => s,
            Err(hr) => return hr,
        };
        let previous = self
            .singles
            .0
            .borrow_mut()
            .insert((tid, iid), Rc::new(sink));
        drop(previous);
        0
    }
    unsafe fn UnadviseSingleSink(&self, tid: u32, id: *const GUID) -> i32 {
        if id.is_null() {
            return INVALID;
        }
        let previous = self.singles.0.borrow_mut().remove(&(tid, value(&*id)));
        if previous.is_some() {
            0
        } else {
            NO_CONNECTION
        }
    }
}
