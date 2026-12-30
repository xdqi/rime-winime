//! In UI-less mode the application supplies the desktop's system menu item.
use super::*;
use com::Implement;

const SYSTEM_MENU: u128 = 0xed9d5450_ebe6_4255_8289_f8a31e687228;
const TF_LBI_STYLE_BTN_MENU: u32 = 0x20000;
const POINTER: i32 = 0x80004003u32 as i32;

pub(in crate::tsf) unsafe fn install(bar: &LangBar) -> com::Result<()> {
    let item = MenuItem::default().into_com()?;
    bar.add(item.cast::<ITfLangBarItem>()?.as_raw())
}

#[cfg(tsf_controls)]
pub(in crate::tsf) unsafe fn check(host: &com::ComObject<Host>) -> com::Result<()> {
    install(&host.state.langbar)?;
    let manager = host.cast::<com::ITfLangBarItemMgr>()?;
    let id = guid(SYSTEM_MENU);
    let item = ITfLangBarItem::from_raw(output(|out| {
        w::ITfLangBarItemMgr_GetItem(manager.as_raw(), &id, out)
    })?)?;
    let system = item.cast::<com::ITfSystemLangBarItem>()?;
    let source = system.cast::<com::ITfSource>()?;
    assert_eq!(
        source.cast::<com::IUnknown>()?.as_raw(),
        item.cast::<com::IUnknown>()?.as_raw()
    );
    let mut text = [0x3042u16, 0, 0x3044];
    ok(w::ITfSystemLangBarItem_SetTooltipString(
        system.as_raw(),
        text.as_mut_ptr(),
        3,
    ))?;
    let tooltip = com::BSTR::from_raw(output(|out| {
        w::ITfLangBarItem_GetTooltipString(item.as_raw(), out)
    })?);
    assert_eq!(tooltip.as_wide(), text);
    ok(w::ITfLangBarItem_Show(item.as_raw(), 0))?;
    let mut status = 0;
    ok(w::ITfLangBarItem_GetStatus(item.as_raw(), &mut status))?;
    assert_eq!(status, 1);
    ok(w::ITfLangBarItemMgr_RemoveItem(
        manager.as_raw(),
        item.as_raw(),
    ))
}

#[winelib::implement(com::ITfLangBarItem, com::ITfSource, com::ITfSystemLangBarItem)]
#[derive(Default)]
struct MenuItem {
    hidden: Cell<bool>,
    tooltip: RefCell<Vec<u16>>,
    sink: RefCell<Option<com::ITfSystemLangBarItemSink>>,
}
impl com::ITfLangBarItem_Impl for MenuItem {
    unsafe fn GetInfo(&self, out: *mut TF_LANGBARITEMINFO) -> i32 {
        let Some(out) = out.as_mut() else {
            return POINTER;
        };
        *out = TF_LANGBARITEMINFO {
            guidItem: guid(SYSTEM_MENU),
            dwStyle: TF_LBI_STYLE_BTN_MENU,
            ..Default::default()
        };
        0
    }
    unsafe fn GetStatus(&self, out: *mut u32) -> i32 {
        let Some(out) = out.as_mut() else {
            return POINTER;
        };
        *out = u32::from(self.hidden.get()); // TF_LBI_STATUS_HIDDEN
        0
    }
    unsafe fn Show(&self, show: i32) -> i32 {
        self.hidden.set(show == 0);
        0
    }
    unsafe fn GetTooltipString(&self, out: Out) -> i32 {
        let Some(out) = out.as_mut() else {
            return POINTER;
        };
        *out = ptr::null_mut();
        let text = self.tooltip.borrow().clone();
        match com::BSTR::from_wide(&text) {
            Ok(s) => {
                *out = s.into_raw();
                0
            }
            Err(hr) => hr,
        }
    }
}
impl com::ITfSystemLangBarItem_Impl for MenuItem {
    unused! { SetIcon(w::HICON); }
    unsafe fn SetTooltipString(&self, text: *mut u16, len: u32) -> i32 {
        if len == 0 {
            self.tooltip.borrow_mut().clear();
            return 0;
        }
        let Some(text) = with_units(text, len, |s| s.to_vec()) else {
            return POINTER;
        };
        self.tooltip.replace(text);
        0
    }
}
impl com::ITfSource_Impl for MenuItem {
    unsafe fn AdviseSink(&self, iid: *const GUID, sink: Obj, out: *mut u32) -> i32 {
        if iid.is_null() || sink.is_null() || out.is_null() {
            return POINTER;
        }
        *out = 0;
        if value(&*iid) != value(&com::ITfSystemLangBarItemSink::IID) {
            return NO_INTERFACE;
        }
        let sink = match com::IUnknown::from_borrowed(sink)
            .and_then(|s| s.cast::<com::ITfSystemLangBarItemSink>())
        {
            Ok(s) => s,
            Err(hr) => return hr,
        };
        // Check after QI, which may reenter AdviseSink.
        if self.sink.borrow().is_some() {
            return INVALID;
        }
        self.sink.replace(Some(sink));
        *out = 1;
        0
    }
    unsafe fn UnadviseSink(&self, cookie: u32) -> i32 {
        if cookie != 1 || self.sink.take().is_none() {
            return INVALID;
        }
        0
    }
}
