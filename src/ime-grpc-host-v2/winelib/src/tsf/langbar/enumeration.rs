use super::*;
use com::{IEnumTfLangBarItems, Implement};

// Both callers pass a snapshot limited to the requested count. One COM
// reference is transferred per item, in PE32 slots rather than host pointers.
pub(super) unsafe fn write_items(
    items: &[Rc<Registration>],
    count: u32,
    out: Out,
    fetched: *mut u32,
) -> i32 {
    for (i, entry) in items.iter().enumerate() {
        out.add(i).write(entry.copy_slot());
    }
    for i in items.len()..count as usize {
        out.add(i).write(Slot::default());
    }
    if !fetched.is_null() {
        fetched.write(items.len() as u32);
    }
    if items.len() == count as usize {
        0
    } else {
        S_FALSE
    }
}

#[winelib::implement(com::IEnumTfLangBarItems)]
#[derive(Clone)]
pub(super) struct Items {
    snapshot: Rc<[Rc<Registration>]>,
    cursor: Cell<usize>,
}

impl Items {
    pub(super) fn new(items: Vec<Rc<Registration>>) -> Self {
        Self {
            snapshot: items.into(),
            cursor: Cell::new(0),
        }
    }

    pub(super) unsafe fn publish(self, out: Out) -> i32 {
        if out.is_null() {
            return INVALID;
        }
        out.write(Slot::default());
        match self
            .into_com()
            .and_then(|obj| obj.cast::<IEnumTfLangBarItems>())
        {
            Ok(enumerator) => {
                out.write(winelib::abi(enumerator.into_raw()));
                0
            }
            Err(hr) => hr,
        }
    }

    fn advance(&self, count: u32) -> &[Rc<Registration>] {
        let start = self.cursor.get();
        let end = start
            .saturating_add(count as usize)
            .min(self.snapshot.len());
        // Commit the cursor before an outgoing AddRef can reenter Next or Reset.
        self.cursor.set(end);
        &self.snapshot[start..end]
    }
}

impl com::IEnumTfLangBarItems_Impl for Items {
    unsafe fn Clone(&self, out: Out) -> i32 {
        self.clone().publish(out)
    }

    unsafe fn Next(&self, count: u32, out: Out, fetched: *mut u32) -> i32 {
        if out.is_null() {
            return INVALID;
        }
        write_items(self.advance(count), count, out, fetched)
    }

    unsafe fn Reset(&self) -> i32 {
        self.cursor.set(0);
        0
    }

    unsafe fn Skip(&self, count: u32) -> i32 {
        self.advance(count);
        // The Windows host reports S_FALSE even when Skip lands exactly at EOF.
        if self.cursor.get() == self.snapshot.len() {
            S_FALSE
        } else {
            0
        }
    }
}
