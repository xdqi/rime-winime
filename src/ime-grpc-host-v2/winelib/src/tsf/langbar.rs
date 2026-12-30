//! STA-local language bar for a host without a desktop bar.
use super::*;
use com::ITfLangBarItem;
use w::TF_LANGBARITEMINFO;

mod enumeration;
mod forward;
#[cfg(winelib_target = "x86_64")]
pub(super) mod system_menu;

const INVALID: i32 = 0x80070057u32 as i32;
const NO_INTERFACE: i32 = 0x80004002u32 as i32;
const S_FALSE: i32 = 1;

struct Registration {
    item: ITfLangBarItem,
    guid: Option<u128>,
}

impl Registration {
    unsafe fn new(raw: Obj) -> com::Result<Self> {
        let mut info = mem::new(TF_LANGBARITEMINFO::default()).map_err(|_| OOM)?;
        let item = ITfLangBarItem::from_borrowed(raw)?;
        // An item without metadata is still enumerable and removable by pointer.
        let hr = w::ITfLangBarItem_GetInfo(item.as_raw(), &mut *info);
        let guid = (hr >= 0).then(|| value(&info.guidItem));
        Ok(Self { item, guid })
    }

    fn copy_slot(&self) -> Slot {
        winelib::abi(self.item.clone().into_raw())
    }
}

#[derive(Default)]
pub(super) struct LangBar {
    items: RefCell<Vec<Rc<Registration>>>,
    pending: RefCell<std::collections::HashSet<Obj>>,
}

impl LangBar {
    pub(super) fn clear(&self) {
        self.pending.borrow_mut().clear();
        self.items.take();
    }

    unsafe fn add(&self, raw: Obj) -> com::Result<()> {
        if raw.is_null() || self.items.borrow().iter().any(|r| r.item.as_raw() == raw) {
            return Ok(());
        }
        // AddRef and GetInfo can reenter. Do not expose a partial registration,
        // recurse on a duplicate, or undo a nested RemoveItem on return.
        if !self.pending.borrow_mut().insert(raw) {
            return Ok(());
        }
        let registration = Registration::new(raw);
        let publish = self.pending.borrow_mut().remove(&raw);
        let registration = registration?;
        if publish {
            self.items.borrow_mut().push(Rc::new(registration));
        }
        Ok(())
    }

    fn remove(&self, raw: Obj) {
        self.pending.borrow_mut().remove(&raw);
        let removed = {
            let mut items = self.items.borrow_mut();
            items
                .iter()
                .position(|r| r.item.as_raw() == raw)
                .map(|i| items.remove(i))
        };
        // Release may call back into the manager as well.
        drop(removed);
    }
}

impl com::ITfLangBarItemMgr_Impl for Host {
    unsafe fn EnumItems(&self, out: Out) -> i32 {
        let items = self.state.langbar.items.borrow().clone();
        enumeration::Items::new(items).publish(out)
    }

    unsafe fn GetItem(&self, id: *const GUID, out: Out) -> i32 {
        if out.is_null() {
            return INVALID;
        }
        out.write(Slot::default());
        let Some(id) = id.as_ref().map(value) else {
            return NO_INTERFACE;
        };
        let entry = self
            .state
            .langbar
            .items
            .borrow()
            .iter()
            .find(|r| r.guid == Some(id))
            .cloned();
        let Some(entry) = entry else {
            return NO_INTERFACE;
        };
        out.write(entry.copy_slot());
        0
    }

    unsafe fn AddItem(&self, item: Obj) -> i32 {
        self.state.langbar.add(item).err().unwrap_or(0)
    }

    unsafe fn RemoveItem(&self, item: Obj) -> i32 {
        self.state.langbar.remove(item);
        0
    }

    unsafe fn GetItemNum(&self, count: *mut u32) -> i32 {
        if count.is_null() {
            return INVALID;
        }
        count.write(self.state.langbar.items.borrow().len() as u32);
        0
    }

    unsafe fn GetItems(
        &self,
        count: u32,
        out: Out,
        info: *mut TF_LANGBARITEMINFO,
        status: *mut u32,
        fetched: *mut u32,
    ) -> i32 {
        if out.is_null() || info.is_null() || status.is_null() {
            return INVALID;
        }
        let items: Vec<_> = self
            .state
            .langbar
            .items
            .borrow()
            .iter()
            .take(count as usize)
            .cloned()
            .collect();
        // The caller's arrays are already guest-addressable, including on WoW64.
        info.write_bytes(0, count as usize);
        status.write_bytes(0, count as usize);
        for (i, entry) in items.iter().enumerate() {
            let item = entry.item.as_raw();
            w::ITfLangBarItem_GetInfo(item, info.add(i));
            if w::ITfLangBarItem_GetStatus(item, status.add(i)) < 0 {
                status.add(i).write(0);
            }
        }
        enumeration::write_items(&items, count, out, fetched)
    }

    unsafe fn GetItemsStatus(&self, count: u32, _: *const GUID, status: *mut u32) -> i32 {
        if status.is_null() {
            return INVALID;
        }
        // Match the local Windows host: only GetItems asks each item for live status.
        status.write_bytes(0, count as usize);
        0
    }

    unsafe fn GetItemFloatingRect(&self, _: u32, _: *const GUID, rect: *mut w::RECT) -> i32 {
        if rect.is_null() {
            return INVALID;
        }
        rect.write(w::RECT::default());
        0
    }

    // The headless fallback issues compatibility cookies but has no bar events.
    unsafe fn AdviseItemSink(&self, _: Obj, cookie: *mut u32, _: *const GUID) -> i32 {
        if cookie.is_null() {
            return INVALID;
        }
        cookie.write(1);
        0
    }

    unsafe fn UnadviseItemSink(&self, _: u32) -> i32 {
        0
    }

    unsafe fn AdviseItemsSink(&self, count: u32, _: Out, _: *const GUID, cookies: *mut u32) -> i32 {
        if cookies.is_null() {
            return INVALID;
        }
        for i in 0..count {
            cookies.add(i as usize).write(i + 1);
        }
        0
    }

    unsafe fn UnadviseItemsSink(&self, _: u32, _: *mut u32) -> i32 {
        0
    }
}
