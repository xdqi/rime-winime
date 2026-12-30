// Delegate operations, not QueryInterface: returning Wine's original source or
// compartment manager would expose a second canonical IUnknown on our object.
use super::*;
pub(super) const SOURCE: u128 = 0x4ea48a35_60ae_446f_8fd6_e6a8d82459f7;
pub(super) const COMPARTMENTS: u128 = 0x7dcf57ac_18ad_438b_824d_979bffb74b7c;

const LAYOUT: u128 = 0x2af2d06a_dd5b_4927_a0b4_54f19c91fade;
const LAYOUT_COOKIE: u32 = 0x80000000;

// A document has one context and at most one local layout listener. Keep
// its subscription separate from Wine's cookies, even on a reentrant edit.
#[derive(Default)]
pub(super) struct Subscriptions {
    wine: RefCell<std::collections::BTreeSet<u32>>,
    local: bool,
    sink: Cell<Obj>,
}
impl Subscriptions {
    pub(super) fn context(local: bool) -> Self {
        Self {
            local,
            ..Self::default()
        }
    }
    pub(super) fn balanced(&self) -> bool {
        self.wine.borrow().is_empty() && self.sink.get().is_null()
    }
    pub(super) unsafe fn changed(&self, ctx: Obj, view: Obj) {
        let sink = self.sink.get();
        if sink.is_null() {
            return;
        }
        // OnLayoutChange can request another edit or drop the subscription.
        w::IUnknown_AddRef(sink);
        let _ = w::ITfTextLayoutSink_OnLayoutChange(sink, ctx, 1, view);
        w::IUnknown_Release(sink);
    }
    pub(super) unsafe fn advise(
        &self,
        iid: *const GUID,
        sink: Obj,
        cookie: *mut u32,
        forward: impl FnOnce() -> i32,
    ) -> i32 {
        if iid.is_null() || sink.is_null() || cookie.is_null() {
            return 0x80070057u32 as i32;
        }
        let layout = value(&*iid) == LAYOUT;
        if !layout || !self.local {
            let hr = forward();
            if hr == 0 {
                self.wine.borrow_mut().insert(*cookie);
            }
            return hr;
        }
        if !self.sink.get().is_null() {
            return 0x80040201u32 as i32;
        }
        let p = match qi(sink, LAYOUT) {
            Ok(p) => p,
            Err(hr) => return hr,
        };
        if !self.sink.get().is_null() {
            w::IUnknown_Release(p);
            return 0x80040201u32 as i32;
        }
        self.sink.set(p);
        *cookie = LAYOUT_COOKIE;
        0
    }
    pub(super) unsafe fn unadvise(&self, cookie: u32, forward: impl FnOnce() -> i32) -> i32 {
        if !self.local || cookie != LAYOUT_COOKIE {
            let hr = forward();
            if hr == 0 {
                self.wine.borrow_mut().remove(&cookie);
            }
            return hr;
        }
        if self.sink.get().is_null() {
            return 0x80040200u32 as i32;
        }
        discard(&self.sink);
        0
    }
}

pub(super) unsafe fn forward(inner: Obj, iid: u128, f: impl FnOnce(Obj) -> i32) -> i32 {
    if inner.is_null() {
        return 0x80040504u32 as i32;
    }
    let target = match qi(inner, iid) {
        Ok(p) => p,
        Err(hr) => return hr,
    };
    let hr = f(target);
    w::IUnknown_Release(target);
    hr
}

impl com::ITfSource_Impl for Host {
    unsafe fn AdviseSink(&self, iid: *const GUID, sink: Obj, cookie: *mut u32) -> i32 {
        if iid.is_null() || sink.is_null() || cookie.is_null() {
            return 0x80070057u32 as i32;
        }
        if value(&*iid) == value(&com::ITfUIElementSink::IID) {
            *cookie = 0;
            let registered =
                com::IUnknown::from_borrowed(sink).and_then(|p| p.cast::<com::ITfUIElementSink>());
            match registered {
                Ok(sink) => {
                    self.state.ui.sink.replace(Some(Rc::new(sink)));
                    *cookie = ui_less::UI_COOKIE;
                    return 0;
                }
                Err(hr) => return hr,
            }
        }
        if let Some(hr) = self.state.observers.advise(false, iid, sink, cookie) {
            return hr;
        }
        self.subscriptions.advise(iid, sink, cookie, || {
            forward(self.state.inner_tm.as_raw(), SOURCE, |p| {
                w::ITfSource_AdviseSink(p, iid, sink, cookie)
            })
        })
    }
    unsafe fn UnadviseSink(&self, cookie: u32) -> i32 {
        if cookie == ui_less::UI_COOKIE {
            self.state.ui.sink.take();
            return 0;
        }
        if let Some(hr) = self.state.observers.unadvise(cookie) {
            return hr;
        }
        self.subscriptions.unadvise(cookie, || {
            forward(self.state.inner_tm.as_raw(), SOURCE, |p| {
                w::ITfSource_UnadviseSink(p, cookie)
            })
        })
    }
}
impl com::ITfCompartmentMgr_Impl for Host {
    unsafe fn GetCompartment(&self, id: *const GUID, out: Out) -> i32 {
        forward(self.state.inner_tm.as_raw(), COMPARTMENTS, |p| {
            w::ITfCompartmentMgr_GetCompartment(p, id, out)
        })
    }
    unsafe fn ClearCompartment(&self, client: u32, id: *const GUID) -> i32 {
        forward(self.state.inner_tm.as_raw(), COMPARTMENTS, |p| {
            w::ITfCompartmentMgr_ClearCompartment(p, client, id)
        })
    }
    unsafe fn EnumCompartments(&self, out: Out) -> i32 {
        forward(self.state.inner_tm.as_raw(), COMPARTMENTS, |p| {
            w::ITfCompartmentMgr_EnumCompartments(p, out)
        })
    }
}

pub(super) struct Delegates {
    pub source: mem::Box<w::ITfSource_Vtbl>,
    pub compartments: mem::Box<w::ITfCompartmentMgr_Vtbl>,
}
macro_rules! delegates {
    ($name:ident, $base:ident, $inner:ident,$owner:ident) => {
        mod $name {
            use super::*;
            #[winelib::callback]
            unsafe fn advise(this: Obj, iid: *const GUID, sink: Obj, cookie: *mut u32) -> i32 {
                // Sogou 16.11 retains one selection range per synthetic
                // OnEndEdit. Preserve its native ITfSource subscription, as
                // the Windows adapter does, rather than synthesizing a second
                // edit stream. Layout events still belong to this editor.
                if $owner(this).owner != SOGOU {
                    if let Some(hr) = $owner(this).edit_observers.advise(true, iid, sink, cookie) {
                        return hr;
                    }
                }
                $owner(this).subscriptions.advise(iid, sink, cookie, || {
                    delegate::forward($inner(this), SOURCE, |p| {
                        w::ITfSource_AdviseSink(p, iid, sink, cookie)
                    })
                })
            }
            #[winelib::callback]
            unsafe fn unadvise(this: Obj, cookie: u32) -> i32 {
                if let Some(hr) = $owner(this).edit_observers.unadvise(cookie) {
                    return hr;
                }
                $owner(this).subscriptions.unadvise(cookie, || {
                    delegate::forward($inner(this), SOURCE, |p| {
                        w::ITfSource_UnadviseSink(p, cookie)
                    })
                })
            }
            #[winelib::callback]
            unsafe fn get(this: Obj, id: *const GUID, out: Out) -> i32 {
                delegate::forward($inner(this), COMPARTMENTS, |p| {
                    w::ITfCompartmentMgr_GetCompartment(p, id, out)
                })
            }
            #[winelib::callback]
            unsafe fn clear(this: Obj, client: u32, id: *const GUID) -> i32 {
                delegate::forward($inner(this), COMPARTMENTS, |p| {
                    w::ITfCompartmentMgr_ClearCompartment(p, client, id)
                })
            }
            #[winelib::callback]
            unsafe fn enumerate(this: Obj, out: Out) -> i32 {
                delegate::forward($inner(this), COMPARTMENTS, |p| {
                    w::ITfCompartmentMgr_EnumCompartments(p, out)
                })
            }
            pub(super) fn tables() -> Delegates {
                Delegates {
                    source: mem::new(winelib::abi!(w::ITfSource_Vtbl {
                        base__: $base(),
                        AdviseSink: advise,
                        UnadviseSink: unadvise
                    }))
                    .unwrap(),
                    compartments: mem::new(winelib::abi!(w::ITfCompartmentMgr_Vtbl {
                        base__: $base(),
                        GetCompartment: get,
                        ClearCompartment: clear,
                        EnumCompartments: enumerate
                    }))
                    .unwrap(),
                }
            }
        }
    };
}
pub(super) use delegates;
