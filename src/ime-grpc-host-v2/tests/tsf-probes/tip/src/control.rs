//! SDK calls on independent Rust objects, never used for TIP candidates.
use super::*;
use com::{ITfUIElement, ITfUIElementMgr, Implement, BSTR};

#[winelib::implement(com::ITfUIElement)]
struct Element(Cell<u32>);
impl com::ITfUIElement_Impl for Element {
    fn GetDescription(&self) -> com::Result<BSTR> {
        // This control runs entirely inside the calling Wine STA.
        unsafe {
            match self.0.get() {
                0 => BSTR::from_wide(&[0x4f60, 0, 0x597d]),
                1 => BSTR::from_wide(&[]),
                2 => Ok(BSTR::from_raw(ptr::null_mut())),
                _ => Err(NOT_IMPL),
            }
        }
    }
    unused! { GetGUID(*mut GUID); Show(i32); IsShown(*mut i32); }
}

#[winelib::implement(com::ITfUIElementMgr)]
struct Manager {
    root: com::ComObject<Element>,
    held: RefCell<Option<ITfUIElement>>,
}
impl com::ITfUIElementMgr_Impl for Manager {
    fn BeginUIElement(&self, element: Option<&ITfUIElement>, show: &mut i32) -> com::Result<u32> {
        assert_eq!(*show, -1);
        *show = 0;
        let element = element.ok_or(1)?; // S_FALSE must not publish the change.
        assert_eq!(self.root.reference_count(), 2);
        self.held.replace(Some(element.clone()));
        Ok(17)
    }
    fn UpdateUIElement(&self, _: u32) -> com::Result<()> {
        Err(NOT_IMPL)
    }
    fn EndUIElement(&self, id: u32) -> com::Result<()> {
        if id != 17 {
            return Err(0);
        }
        self.held.take();
        Ok(())
    }
    fn GetUIElement(&self, id: u32) -> com::Result<ITfUIElement> {
        if id != 17 {
            return Err(NOT_IMPL);
        }
        // Only the local, non-reentrant AddRef runs under this borrow.
        self.held.borrow().clone().ok_or(NOT_IMPL)
    }
    fn EnumUIElements(&self) -> com::Result<com::IEnumTfUIElements> {
        Err(NOT_IMPL)
    }
}

pub(super) unsafe fn check() {
    let host = Manager {
        root: Element(Cell::new(0)).into_com().unwrap(),
        held: RefCell::default(),
    }
    .into_com()
    .unwrap();
    let manager = host.cast::<ITfUIElementMgr>().unwrap();
    let element = host.root.cast::<ITfUIElement>().unwrap();
    let mut show = -1;
    assert_eq!(manager.BeginUIElement(None, &mut show), Err(1));
    assert_eq!(show, -1);
    let mut raw_show = mem::new(show).unwrap();
    let alias = ptr::from_mut(&mut *raw_show);
    assert_eq!(
        w::ITfUIElementMgr_BeginUIElement(manager.as_raw(), ptr::null_mut(), alias, alias.cast()),
        0x80070057u32 as i32
    );
    assert_eq!(*raw_show, -1);
    let mut id = mem::new(u32::MAX).unwrap();
    assert_eq!(
        w::ITfUIElementMgr_BeginUIElement(
            manager.as_raw(),
            ptr::null_mut(),
            &mut *raw_show,
            &mut *id
        ),
        1
    );
    assert_eq!((*raw_show, *id), (-1, 0));
    assert_eq!(manager.BeginUIElement(Some(&element), &mut show), Ok(17));
    assert_eq!((show, host.root.reference_count()), (0, 3));
    drop(element);
    let returned = manager.GetUIElement(17).unwrap();
    assert_eq!(returned.as_raw(), host.root.as_raw());
    assert_eq!(host.root.reference_count(), 3);
    assert_eq!(manager.EndUIElement(0), Err(0x8000ffffu32 as i32));
    manager.EndUIElement(17).unwrap();
    assert_eq!(host.root.reference_count(), 2);
    assert_eq!(manager.GetUIElement(17).err(), Some(NOT_IMPL));
    let mut out = mem::new(winelib::abi::<Slot, _>(manager.as_raw())).unwrap();
    assert_eq!(
        w::ITfUIElementMgr_GetUIElement(manager.as_raw(), 0, &mut *out),
        NOT_IMPL
    );
    assert!(unpack(*out).is_null());
    assert_eq!(
        w::ITfUIElementMgr_GetUIElement(manager.as_raw(), 0, ptr::null_mut()),
        0x80004003u32 as i32
    );
    let label = returned.GetDescription().unwrap();
    assert_eq!(label.as_wide(), &[0x4f60, 0, 0x597d]);
    for mode in [1, 2] {
        host.root.0.set(mode);
        assert!(returned.GetDescription().unwrap().is_empty());
    }
    host.root.0.set(3);
    assert_eq!(returned.GetDescription().err(), Some(NOT_IMPL));
    drop(returned);
    assert_eq!(host.root.reference_count(), 1);
    assert_eq!(label.len(), 3);
    drop(label);
    eprintln!("TIP typed refs=balanced inout=ok failure=preserved BSTR=embedded+empty+null");
}

// Exercise the port's actual manager before registering a TIP, on a distinct
// instance so neither the test elements nor their IDs enter the service run.
pub(super) unsafe fn registry(tm: &com::ITfThreadMgrEx) {
    let destroyed = Rc::new(Cell::new(false));
    let mut builder = com::Builder::new(Host {
        state: TsfHostState::new(tm.clone()).unwrap(),
        subscriptions: delegate::Subscriptions::default(),
        provider: Cell::default(),
        destroyed: destroyed.clone(),
    })
    .unwrap();
    builder.add::<ITfUIElementMgr>().unwrap();
    let host = builder.build().unwrap();
    let manager = host.cast::<ITfUIElementMgr>().unwrap();
    let a = Element(Cell::new(0)).into_com().unwrap();
    let b = Element(Cell::new(0)).into_com().unwrap();
    let mut show = 0;
    for (id, root) in [(1, &a), (2, &b)] {
        let el = root.cast().unwrap();
        assert_eq!(manager.BeginUIElement(Some(&el), &mut show), Ok(id));
        assert_eq!(show, 1);
        assert_eq!(manager.GetUIElement(id).unwrap().as_raw(), root.as_raw());
    }
    let items = manager.EnumUIElements().unwrap();
    assert_eq!(ui::next(&items).unwrap().unwrap().as_raw(), a.as_raw());
    let copy = items.Clone().unwrap();
    manager.EndUIElement(1).unwrap();
    manager.EndUIElement(2).unwrap();
    assert!(ui::next(&manager.EnumUIElements().unwrap())
        .unwrap()
        .is_none());
    assert!(manager.GetUIElement(1).is_err());
    items.Reset().unwrap();
    assert_eq!(ui::next(&copy).unwrap().unwrap().as_raw(), b.as_raw());
    assert!(ui::next(&copy).unwrap().is_none());
    let mut slots = mem::vec![winelib::abi::<Slot,_>(host.as_raw()); 3].unwrap();
    let mut n = mem::new(u32::MAX).unwrap();
    assert_eq!(
        w::IEnumTfUIElements_Next(items.as_raw(), 3, slots.as_mut_ptr(), &mut *n),
        0
    );
    assert_eq!(*n, 2);
    for (slot, root) in slots[..2].iter().zip([&a, &b]) {
        let el = ITfUIElement::from_raw(unpack(*slot)).unwrap();
        assert_eq!(el.as_raw(), root.as_raw());
    }
    assert!(unpack(slots[2]).is_null());
    items.Reset().unwrap();
    items.Skip(1).unwrap();
    assert_eq!(ui::next(&items).unwrap().unwrap().as_raw(), b.as_raw());
    drop((items, copy, manager, host));
    assert!(destroyed.get());
    assert_eq!((a.reference_count(), b.reference_count()), (1, 1));
    eprintln!("PORT registry ids=1,2 snapshot=retained clone=independent short=2/3 refs=balanced");
}
