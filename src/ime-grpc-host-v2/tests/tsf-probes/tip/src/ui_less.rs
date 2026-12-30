//! Port of the host UI-less activation guard and sink (709ed4a).
use super::*;
use com::{ITfSource, ITfThreadMgrEx, ITfUIElementSink, Implement};
use thread_mgr_wrap::UI_ONLY;
pub(super) const UI_COOKIE: u32 = 0x534f_4751;

// A strict observer for the single-composition fixture, not the registry.
#[derive(Default)]
pub(super) struct Trace {
    live: Cell<Option<u32>>,
    ended: Cell<Option<u32>>,
    updates: Cell<u32>,
    pub teardown: Cell<bool>,
    unmatched: Cell<bool>,
}
impl Trace {
    pub fn complete(&self) -> bool {
        self.ended.get().is_some()
            && self.live.get().is_none()
            && self.updates.get() > 0
            && !self.unmatched.get()
    }
}
#[winelib::implement(com::ITfUIElementSink)]
struct UiSink(Rc<Trace>);
impl com::ITfUIElementSink_Impl for UiSink {
    unsafe fn BeginUIElement(&self, id: u32, show: *mut i32) -> i32 {
        let Some(show) = show.as_mut() else {
            return 0x80004003u32 as i32;
        };
        *show = 0;
        assert!(self.0.live.replace(Some(id)).is_none() && self.0.ended.get().is_none());
        eprintln!("UI begin show={show}");
        0
    }
    fn UpdateUIElement(&self, id: u32) -> com::Result<()> {
        if self.0.live.get() == Some(id) {
            self.0.updates.set(self.0.updates.get() + 1);
        } else {
            self.0.unmatched.set(true);
            eprintln!("UI unmatched update id={id}");
        }
        Ok(())
    }
    fn EndUIElement(&self, id: u32) -> com::Result<()> {
        if self.0.live.get() == Some(id) {
            self.0.live.set(None);
            self.0.ended.set(Some(id));
            eprintln!("UI end updates={}", self.0.updates.get());
        } else if self.0.teardown.get() && self.0.ended.get() == Some(id) {
            eprintln!("UI repeated end at teardown id={id}");
        } else {
            self.0.unmatched.set(true);
            eprintln!("UI unmatched end id={id}");
        }
        Ok(())
    }
}

pub(super) struct Activation {
    pub manager: ITfThreadMgrEx,
    pub trace: Rc<Trace>,
    registration: Option<(ITfSource, u32)>,
}
impl Activation {
    pub unsafe fn start(manager: ITfThreadMgrEx, with_sink: bool) -> com::Result<(Self, u32)> {
        let mut client_id = mem::new(0u32).unwrap();
        // Keep the previous control's ActivateEx flags even without a UI face.
        let hr = w::ITfThreadMgrEx_ActivateEx(manager.as_raw(), &mut *client_id, UI_ONLY);
        if hr != 0 {
            return Err(hr);
        }
        let mut activation = Self {
            manager,
            registration: None,
            trace: Rc::default(),
        };
        let flags = activation.manager.GetActiveFlags()?;
        assert_eq!(flags, 0x80000004);
        if with_sink {
            let source = activation.manager.cast::<ITfSource>()?;
            let sink = UiSink(activation.trace.clone()).into_com()?;
            let iid = mem::new(ITfUIElementSink::IID).unwrap();
            let mut cookie = mem::new(0u32).unwrap();
            let hr = w::ITfSource_AdviseSink(source.as_raw(), &*iid, sink.as_raw(), &mut *cookie);
            if hr != 0 {
                return Err(hr);
            }
            assert_eq!(*cookie, UI_COOKIE);
            activation.registration = Some((source, *cookie));
        }
        eprintln!("PORT activation flags={flags:#x} ui_sink={with_sink}");
        Ok((activation, *client_id))
    }
}
impl Drop for Activation {
    fn drop(&mut self) {
        unsafe {
            if let Some((source, cookie)) = self.registration.take() {
                assert_eq!(w::ITfSource_UnadviseSink(source.as_raw(), cookie), 0);
            }
            self.manager.Deactivate().unwrap();
        }
        eprintln!("PORT activation closed");
    }
}
