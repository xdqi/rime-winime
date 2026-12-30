//! Live UI registry and independently retained snapshot enumerator.
use super::*;
use com::{IEnumTfUIElements, ITfUIElement, ITfUIElementSink, Implement};
const INVALID: i32 = 0x80070057u32 as i32;

#[derive(Default)]
pub(super) struct Ui {
    pub sink: RefCell<Option<Rc<ITfUIElementSink>>>,
    elements: RefCell<Vec<(u32, Rc<ITfUIElement>)>>,
    next_id: Cell<u32>,
    pub revision: Cell<u32>,
    pub activity: Rc<readiness::Activity>,
}
#[derive(Clone, Copy)]
pub(super) struct Watch(u32, u32);
impl Ui {
    pub fn watch(&self) -> Option<Watch> {
        let list = self.elements.borrow();
        let [(id, _)] = list.as_slice() else {
            return None;
        };
        Some(Watch(*id, self.next_id.get()))
    }
    pub fn ended(&self, watch: Watch) -> bool {
        self.is_empty() && self.next_id.get() == watch.1
    }
    pub fn live(&self, watch: Watch) -> bool {
        self.elements.borrow().iter().any(|(id, _)| *id == watch.0)
    }
    pub fn clear(&self) {
        self.sink.take();
        self.elements.take();
    }
    pub fn is_empty(&self) -> bool {
        self.elements.borrow().is_empty()
    }
    fn changed(&self) -> Option<Rc<ITfUIElementSink>> {
        self.activity.changed();
        self.revision.set(self.revision.get().wrapping_add(1));
        self.sink.borrow().clone()
    }
    fn ui_element_begin(&self, element: &ITfUIElement, show: &mut i32) -> com::Result<u32> {
        let mut target = mem::new(*show).map_err(|_| 0x8007000eu32 as i32)?;
        let retained = Rc::new(element.clone());
        let id = self.next_id.get().checked_add(1).ok_or(INVALID)?;
        self.next_id.set(id);
        self.elements.borrow_mut().push((id, retained));
        if let Some(sink) = self.changed() {
            // Publish before notifying: a sink may immediately query the manager.
            unsafe {
                w::ITfUIElementSink_BeginUIElement(sink.as_raw(), id, &mut *target);
            }
            *show = *target;
        } else {
            *show = 1;
        }
        Ok(id)
    }
    fn ui_element_update(&self, id: u32) {
        if let Some(sink) = self.changed() {
            let _ = unsafe { sink.UpdateUIElement(id) };
        }
    }
    fn ui_element_end(&self, id: u32) {
        let removed = {
            let mut elements = self.elements.borrow_mut();
            elements
                .iter()
                .position(|(cur, _)| *cur == id)
                .map(|index| elements.remove(index))
        };
        drop(removed);
        if let Some(sink) = self.changed() {
            let _ = unsafe { sink.EndUIElement(id) };
        }
    }
    fn ui_element_get(&self, id: u32) -> Option<ITfUIElement> {
        let element = self
            .elements
            .borrow()
            .iter()
            .find(|(cur, _)| *cur == id)
            .map(|(_, e)| e.clone())?;
        Some((*element).clone())
    }
    fn ui_element_snapshot(&self) -> Vec<Rc<ITfUIElement>> {
        self.elements
            .borrow()
            .iter()
            .map(|(_, e)| e.clone())
            .collect()
    }
}
impl com::ITfUIElementMgr_Impl for Host {
    fn BeginUIElement(&self, pelement: Option<&ITfUIElement>, show: &mut i32) -> com::Result<u32> {
        self.state
            .ui
            .ui_element_begin(pelement.ok_or(INVALID)?, show)
    }
    fn UpdateUIElement(&self, dwuielementid: u32) -> com::Result<()> {
        self.state.ui.ui_element_update(dwuielementid);
        Ok(())
    }
    fn EndUIElement(&self, dwuielementid: u32) -> com::Result<()> {
        self.state.ui.ui_element_end(dwuielementid);
        Ok(())
    }
    fn GetUIElement(&self, dwuielementid: u32) -> com::Result<ITfUIElement> {
        self.state.ui.ui_element_get(dwuielementid).ok_or(INVALID)
    }
    fn EnumUIElements(&self) -> com::Result<IEnumTfUIElements> {
        UiElementEnum::new(self.state.ui.ui_element_snapshot()).publish()
    }
}

#[winelib::implement(com::IEnumTfUIElements)]
struct UiElementEnum {
    elements: Vec<Rc<ITfUIElement>>,
    cursor: Cell<usize>,
}
impl UiElementEnum {
    fn new(elements: Vec<Rc<ITfUIElement>>) -> Self {
        Self {
            elements,
            cursor: Cell::new(0),
        }
    }
    fn publish(self) -> com::Result<IEnumTfUIElements> {
        unsafe { self.into_com()?.cast() }
    }
}
impl com::IEnumTfUIElements_Impl for UiElementEnum {
    fn Clone(&self) -> com::Result<IEnumTfUIElements> {
        Self {
            elements: self.elements.clone(),
            cursor: self.cursor.clone(),
        }
        .publish()
    }
    unsafe fn Next(&self, ulcount: u32, ppelement: Out, pcfetched: *mut u32) -> i32 {
        if ppelement.is_null() {
            return INVALID;
        }
        let start = self.cursor.get();
        let remaining = self.elements.len().saturating_sub(start);
        let fetched = remaining.min(ulcount as usize);
        self.cursor.set(start + fetched);
        // A PE32 output array is an array of slots, not of Rust owners.
        for i in 0..fetched {
            let item = (*self.elements[start + i]).clone();
            ppelement.add(i).write(winelib::abi(item.into_raw()));
        }
        for i in fetched..ulcount as usize {
            ppelement.add(i).write(Slot::default());
        }
        if !pcfetched.is_null() {
            *pcfetched = fetched as u32;
        }
        // Match the host: S_OK and a short count, including zero at EOF.
        0
    }
    fn Reset(&self) -> com::Result<()> {
        self.cursor.set(0);
        Ok(())
    }
    fn Skip(&self, ulcount: u32) -> com::Result<()> {
        self.cursor.set(
            self.cursor
                .get()
                .saturating_add(ulcount as usize)
                .min(self.elements.len()),
        );
        Ok(())
    }
}

pub(super) unsafe fn next(elements: &IEnumTfUIElements) -> com::Result<Option<ITfUIElement>> {
    let mut slot = mem::new(Slot::default()).map_err(|_| 0x8007000eu32 as i32)?;
    let mut fetched = mem::new(u32::MAX).map_err(|_| 0x8007000eu32 as i32)?;
    let hr = w::IEnumTfUIElements_Next(elements.as_raw(), 1, &mut *slot, &mut *fetched);
    if hr != 0 {
        return Err(hr);
    }
    match (*fetched, unpack(*slot)) {
        (0, p) if p.is_null() => Ok(None),
        (1, p) => ITfUIElement::from_raw(p).map(Some),
        _ => Err(INVALID),
    }
}
