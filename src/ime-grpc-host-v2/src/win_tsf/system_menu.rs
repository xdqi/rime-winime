//! Headless system language-bar menu. This item is normally supplied by the
//! desktop, not the TIP. Keep subscriptions alive until the TIP unadvises.
use std::cell::{Cell, RefCell};
use windows::core::{implement, IUnknown, Interface, Result, BSTR, GUID, PCWSTR};
use windows::Win32::Foundation::{BOOL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER};
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::HICON;

const SYSTEM_MENU: GUID = GUID::from_u128(0xed9d5450_ebe6_4255_8289_f8a31e687228);

pub(super) fn install(thread: &ITfThreadMgr) -> Result<()> {
    let items = thread.cast::<ITfLangBarItemMgr>()?;
    unsafe {
        if items.GetItem(&SYSTEM_MENU).is_err() {
            let menu: ITfLangBarItem = SystemMenu::default().into();
            items.AddItem(&menu)?;
        }
    }
    Ok(())
}

#[implement(ITfLangBarItem, ITfSource, ITfSystemLangBarItem)]
#[derive(Default)]
struct SystemMenu {
    sink: RefCell<Option<ITfSystemLangBarItemSink>>,
    tooltip: RefCell<BSTR>,
    hidden: Cell<bool>,
}

impl ITfLangBarItem_Impl for SystemMenu_Impl {
    fn GetInfo(&self, info: *mut TF_LANGBARITEMINFO) -> Result<()> {
        let info = unsafe { info.as_mut() }.ok_or(E_POINTER)?;
        *info = TF_LANGBARITEMINFO {
            guidItem: SYSTEM_MENU,
            dwStyle: TF_LBI_STYLE_BTN_MENU,
            ..Default::default()
        };
        Ok(())
    }
    fn GetStatus(&self) -> Result<u32> {
        Ok(if self.hidden.get() {
            TF_LBI_STATUS_HIDDEN
        } else {
            0
        })
    }
    fn Show(&self, show: BOOL) -> Result<()> {
        self.hidden.set(!show.as_bool());
        Ok(())
    }
    fn GetTooltipString(&self) -> Result<BSTR> {
        Ok(self.tooltip.borrow().clone())
    }
}

impl ITfSource_Impl for SystemMenu_Impl {
    fn AdviseSink(&self, iid: *const GUID, sink: Option<&IUnknown>) -> Result<u32> {
        if *unsafe { iid.as_ref() }.ok_or(E_POINTER)? != ITfSystemLangBarItemSink::IID {
            return Err(E_NOINTERFACE.into());
        }
        if self.sink.borrow().is_some() {
            return Err(E_INVALIDARG.into());
        }
        self.sink.replace(Some(sink.ok_or(E_POINTER)?.cast()?));
        Ok(1)
    }
    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        if cookie != 1 || self.sink.take().is_none() {
            return Err(E_INVALIDARG.into());
        }
        Ok(())
    }
}

impl ITfSystemLangBarItem_Impl for SystemMenu_Impl {
    fn SetIcon(&self, _: HICON) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetTooltipString(&self, text: &PCWSTR, len: u32) -> Result<()> {
        let value = if len == 0 {
            BSTR::new()
        } else {
            if text.is_null() {
                return Err(E_POINTER.into());
            }
            BSTR::from_wide(unsafe { std::slice::from_raw_parts(text.0, len as usize) })?
        };
        self.tooltip.replace(value);
        Ok(())
    }
}
