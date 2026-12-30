//! Snapshot enumerators share retained local objects, not a live document
//! cursor. A native view keeps its own identity across composition end.
use super::*;

#[derive(Clone)]
pub(super) struct Snapshot {
    items: RefCell<Option<Rc<Vec<Held>>>>,
    native: RefCell<Option<Rc<com::ITfCompositionView>>>,
    cursor: Cell<usize>,
}

impl Snapshot {
    fn new(items: Vec<Held>) -> Self {
        Self {
            items: RefCell::new(Some(Rc::new(items))),
            native: Default::default(),
            cursor: Cell::default(),
        }
    }

    pub(super) fn clear(&self) {
        drop(self.items.take());
        drop(self.native.take());
    }

    unsafe fn publish(self, ed: &Editor, id: u128, out: Out) -> i32 {
        let mut face = if id == ENUM_VIEWS {
            Object::new(ed, id, &ed.tables.extra.views)
        } else {
            Object::new(ed, id, &ed.tables.extra.ranges)
        };
        face.extra.payload = Payload::Enum(self);
        ed.publish(face, (0, 0), out)
    }

    pub(super) unsafe fn compositions(ed: &Editor, filter: Option<Span>, out: Out) -> i32 {
        if invalid(out) {
            return POINTER;
        }
        *out = Slot::default();
        let mut items = Vec::new();
        let active = ed.active.get();
        if !active.is_null() {
            let (a, b) = object(active).span.get();
            // Inclusive at the anchors: a caret at either edge still matches.
            if filter.is_none_or(|(start, end)| a <= end && b >= start) {
                if items.try_reserve(1).is_err() {
                    return OUT_OF_MEMORY;
                }
                items.push(Held::borrow(active));
            }
        }
        let snapshot = Self::new(items);
        if active.is_null()
            && filter.is_none_or(|(start, end)| {
                store::composing(ed).is_some_and(|(a, b)| a <= end && b >= start)
            })
        {
            snapshot.native.replace(ed.store.view());
        }
        snapshot.publish(ed, ENUM_VIEWS, out)
    }

    pub(super) unsafe fn ranges(ed: &Editor, spans: &[Span], out: Out) -> i32 {
        let mut items = Vec::new();
        if !spans.is_empty() {
            if items.try_reserve(spans.len()).is_err() {
                return OUT_OF_MEMORY;
            }
            let Ok(mut slot) = mem::new(Slot::default()) else {
                return OUT_OF_MEMORY;
            };
            for &span in spans {
                // Keep the same live UTF-16 anchors as an ordinary range. A
                // partial allocation failure unwinds the earlier references.
                let hr = ed.range(span, &mut *slot);
                if hr != 0 {
                    return hr;
                }
                items.push(Held(unpack(*slot)));
            }
        }
        Self::new(items).publish(ed, ENUM_RANGES, out)
    }

    // A supplied destination must have room for `count` target-width slots.
    unsafe fn advance(&self, count: u32, dest: Option<Out>) -> u32 {
        let native = self.native.borrow().clone();
        if let Some(view) = native {
            if count == 0 || self.cursor.replace(1) != 0 {
                return 0;
            }
            if let Some(out) = dest {
                *out = winelib::abi((*view).clone().into_raw());
            }
            return 1;
        }
        let items = self.items.borrow();
        let Some(items) = items.as_ref() else {
            return 0;
        };
        let start = self.cursor.get();
        let n = (count as usize).min(items.len() - start);
        if let Some(out) = dest {
            // Only local AddRefs here. No foreign callback under this borrow.
            for (i, item) in items[start..start + n].iter().enumerate() {
                let root = object(item.0);
                if root.id == COMPOSITION {
                    give_view(root, out.add(i));
                } else {
                    give(root, out.add(i));
                }
            }
        }
        self.cursor.set(start + n);
        n as u32
    }
}

#[winelib::callback]
unsafe fn copy(this: Obj, out: Out) -> i32 {
    let o = object(this);
    let Payload::Enum(snapshot) = &o.extra.payload else {
        return INVALID;
    };
    snapshot.clone().publish(editor(this), o.id, out)
}

#[winelib::callback]
unsafe fn next(this: Obj, count: u32, out: Out, fetched: *mut u32) -> i32 {
    if (fetched.is_null() && count != 1) || !fetched.is_aligned() {
        return POINTER;
    }
    if !fetched.is_null() {
        *fetched = 0;
    }
    if count != 0 {
        if invalid(out) {
            return POINTER;
        }
        *out = Slot::default();
    }
    let Payload::Enum(snapshot) = &object(this).extra.payload else {
        return INVALID;
    };
    let n = snapshot.advance(count, Some(out));
    if !fetched.is_null() {
        *fetched = n;
    }
    i32::from(n < count) // S_FALSE on a short read, including EOF.
}

#[winelib::callback]
unsafe fn reset(this: Obj) -> i32 {
    let Payload::Enum(snapshot) = &object(this).extra.payload else {
        return INVALID;
    };
    snapshot.cursor.set(0);
    0
}

#[winelib::callback]
unsafe fn skip(this: Obj, count: u32) -> i32 {
    let Payload::Enum(snapshot) = &object(this).extra.payload else {
        return INVALID;
    };
    i32::from(snapshot.advance(count, None) < count)
}

pub(super) fn views() -> w::IEnumITfCompositionView_Vtbl {
    winelib::abi!(w::IEnumITfCompositionView_Vtbl {
        base__: unknown(),
        Clone: copy,
        Next: next,
        Reset: reset,
        Skip: skip,
    })
}

pub(super) fn ranges() -> w::IEnumTfRanges_Vtbl {
    winelib::abi!(w::IEnumTfRanges_Vtbl {
        base__: unknown(),
        Clone: copy,
        Next: next,
        Reset: reset,
        Skip: skip,
    })
}
