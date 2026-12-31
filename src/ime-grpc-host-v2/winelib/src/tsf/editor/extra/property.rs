//! Property runs belong to the scratch document, not a particular GetProperty
//! result. A read-only face cannot be queried back to a writable property.
use super::*;
use w::VARIANT;

const COMPOSING: u128 = 0xe12ac060_af15_11d2_afc5_00105a2799b5;
const READONLY: i32 = 0x80040209u32 as i32;

// Both the Automation copy and its eventual clear require target storage. In
// particular a Rust stack slot is not a valid PE32 VARIANT in mixed mode.
struct Direct(mem::Box<VARIANT>);
impl Drop for Direct {
    fn drop(&mut self) {
        unsafe { w::VariantClear(&mut *self.0) };
    }
}

enum Value {
    Direct(Direct),
    Stored(com::ITfPropertyStore),
}

struct Run {
    key: u128,
    span: Span,
    value: Rc<Value>,
}
impl Run {
    fn with_span(&self, span: Span) -> Self {
        Self {
            key: self.key,
            span,
            value: self.value.clone(),
        }
    }
}

#[derive(Default)]
pub(in super::super) struct Properties(RefCell<Vec<Run>>);

impl Properties {
    // Remove values immediately but let the caller postpone foreign Release
    // until text-store observers have received the matching change.
    pub(in super::super) fn retire(&self) -> impl Sized {
        self.0.take()
    }
    fn clear(&self) {
        // VariantClear and the final Release of a store can call back into us.
        drop(self.0.take());
    }

    pub(in super::super) fn adjust(&self, replaced: Span, end: usize) {
        let (start, old) = replaced;
        if start == old && start == end {
            return;
        }
        let mut runs = self.0.borrow_mut();
        let mut removed = Vec::new();
        if removed.try_reserve(runs.len()).is_err() {
            // Text has already changed. Never keep invalid ACPs on failure.
            drop(runs);
            self.clear();
            return;
        }
        runs.retain_mut(|run| {
            let (a, b) = run.span;
            // At a boundary only the run on the right inherits inserted text.
            // A replacement spanning multiple runs inherits the first one.
            if b <= start && a < start {
                return true;
            }
            let (mut left, right) = anchors::adjusted(run.span, replaced, end);
            if a > start && a < old {
                left = end;
            }
            if left == right && (a != b || (start <= a && a < old)) {
                removed.push(run.value.clone());
                return false;
            }
            run.span = (left, right);
            true
        });
        drop(runs);
        drop(removed);
    }

    fn write(&self, key: u128, span: Span, value: Option<Value>) -> i32 {
        let (a, b) = span;
        let mut runs = self.0.borrow_mut();
        let mut next = Vec::new();
        // At most two remaining fragments per old run, plus the new value.
        if next
            .try_reserve(runs.len().saturating_mul(2).saturating_add(1))
            .is_err()
        {
            return OUT_OF_MEMORY;
        }
        for run in runs.iter() {
            let (l, r) = run.span;
            let overlaps = if a == b {
                span == run.span
            } else if l == r {
                (a..b).contains(&l)
            } else {
                l < b && a < r
            };
            if key != run.key || !overlaps {
                next.push(run.with_span(run.span));
                continue;
            }
            if l < a {
                next.push(run.with_span((l, a)));
            }
            if r > b {
                next.push(run.with_span((b, r)));
            }
        }
        if let Some(value) = value {
            next.push(Run {
                key,
                span,
                value: Rc::new(value),
            });
        }
        // Commit before releasing displaced values. Reentrant writes must not
        // be lost, and Rc clones above must not call a foreign AddRef.
        let old = std::mem::replace(&mut *runs, next);
        drop(runs);
        drop(old);
        0
    }

    fn read(&self, key: u128, (a, b): Span) -> Option<Rc<Value>> {
        self.0
            .borrow()
            .iter()
            .rev()
            .find(|run| run.key == key && run.span.0 <= a && b <= run.span.1)
            .map(|run| run.value.clone())
    }
}

pub(super) unsafe fn new(ed: &Editor, key: *const GUID, app: bool, out: Out) -> i32 {
    if invalid(out) {
        return POINTER;
    }
    *out = Slot::default();
    if invalid(key) {
        return INVALID;
    }
    let mut face = if app {
        Object::new(ed, READ_ONLY, &ed.tables.extra.read_only)
    } else {
        Object::new(ed, PROPERTY, &ed.tables.extra.property)
    };
    face.extra.payload = Payload::Property(value(&*key));
    ed.publish(face, (0, 0), out)
}

#[winelib::callback]
unsafe fn get_type(this: Obj, out: *mut GUID) -> i32 {
    if invalid(out) {
        return POINTER;
    }
    let Payload::Property(key) = object(this).extra.payload else {
        return INVALID;
    };
    *out = guid(key);
    0
}

use store::composing;

#[winelib::callback]
unsafe fn get_value(this: Obj, ec: u32, range: Obj, out: *mut VARIANT) -> i32 {
    if invalid(out) {
        return POINTER;
    }
    *out = VARIANT::default(); // VT_EMPTY when the range has no single value.
    let ed = editor(this);
    check!(ed, ec, false);
    let Payload::Property(key) = object(this).extra.payload else {
        return INVALID;
    };
    let Some(span) = ed.span(range) else {
        return INVALID;
    };
    if key == COMPOSING {
        let active = composing(ed).is_some_and(|(a, b)| a <= span.0 && span.1 <= b);
        (*out).Anonymous.Anonymous.vt = 3; // VT_I4
        (*out).Anonymous.Anonymous.Anonymous.lVal = i32::from(active);
        return 0;
    }
    // GetData and VariantCopy may reenter Clear or release the caller's last
    // reference. Pin both the face and the value without borrowing the map.
    let _pin = Held::borrow(this);
    let current = ed.properties.read(key, span);
    match current.as_deref() {
        Some(Value::Direct(v)) => w::VariantCopy(out, &*v.0),
        Some(Value::Stored(store)) => w::ITfPropertyStore_GetData(store.as_raw(), out),
        None => 0,
    }
}

unsafe fn change(
    this: Obj,
    ec: u32,
    range: Obj,
    incoming: impl FnOnce() -> com::Result<Option<Value>>,
) -> i32 {
    let ed = editor(this);
    check!(ed, ec, true);
    let Payload::Property(key) = object(this).extra.payload else {
        return INVALID;
    };
    if key == COMPOSING || object(this).id == READ_ONLY {
        return READONLY;
    }
    if ed.span(range).is_none() {
        return INVALID;
    }
    let _pin = Held::borrow(this);
    // A selection may expose a different COM identity from its anchor.
    // Pin the validated public range, not a cast of the caller's address.
    let _anchor = match com::ITfRange::from_borrowed(range) {
        Ok(range) => range,
        Err(hr) => return hr,
    };
    let value = match incoming() {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    // The store's AddRef or a VARIANT's interface AddRef may have edited the
    // document. Use the resulting live span, not a stale pre-callback extent.
    if ed.native.get().is_null() {
        return DISCONNECTED;
    }
    let Some(span) = ed.span(range) else {
        return DISCONNECTED;
    };
    ed.properties.write(key, span, value)
}

#[winelib::callback]
unsafe fn set_value(this: Obj, ec: u32, range: Obj, v: *const VARIANT) -> i32 {
    change(this, ec, range, || {
        if invalid(v) {
            return Err(POINTER);
        }
        // VariantCopy would retain the caller's storage for VT_BYREF.
        if (*v).Anonymous.Anonymous.vt & 0x4000 != 0 {
            return Err(INVALID);
        }
        let mut copy = mem::new(VARIANT::default()).map_err(|_| OUT_OF_MEMORY)?;
        ok(w::VariantCopy(&mut *copy, v))?;
        Ok(Some(Value::Direct(Direct(copy))))
    })
}
#[winelib::callback]
unsafe fn set_store(this: Obj, ec: u32, range: Obj, store: Obj) -> i32 {
    change(this, ec, range, || {
        if store.is_null() {
            return Err(INVALID);
        }
        let owned = com::ITfPropertyStore::from_borrowed(store)?;
        Ok(Some(Value::Stored(owned)))
    })
}
#[winelib::callback]
unsafe fn clear(this: Obj, ec: u32, range: Obj) -> i32 {
    change(this, ec, range, || Ok(None))
}

unsafe fn spans(ed: &Editor, key: u128) -> com::Result<Vec<Span>> {
    let mut spans = Vec::new();
    if key == COMPOSING {
        if let Some(span) = composing(ed) {
            spans.try_reserve(1).map_err(|_| OUT_OF_MEMORY)?;
            spans.push(span);
        }
    } else {
        let runs = ed.properties.0.borrow();
        spans.try_reserve(runs.len()).map_err(|_| OUT_OF_MEMORY)?;
        spans.extend(runs.iter().filter(|r| r.key == key).map(|r| r.span));
        spans.sort_unstable();
    }
    Ok(spans)
}

#[winelib::callback]
unsafe fn enum_ranges(this: Obj, ec: u32, out: Out, target: Obj) -> i32 {
    if invalid(out) {
        return POINTER;
    }
    *out = Slot::default();
    let ed = editor(this);
    check!(ed, ec, false);
    let Payload::Property(key) = object(this).extra.payload else {
        return INVALID;
    };
    let mut ranges = match spans(ed, key) {
        Ok(spans) => spans,
        Err(hr) => return hr,
    };
    if !target.is_null() {
        let Some((start, end)) = ed.span(target) else {
            return INVALID;
        };
        ranges.retain_mut(|span| {
            let (l, r) = *span;
            *span = (l.max(start), r.min(end));
            span.0 < span.1 || (span.0 == span.1 && (l == r || start == end))
        });
    }
    Snapshot::ranges(ed, &ranges, out)
}

#[winelib::callback]
unsafe fn find_range(this: Obj, ec: u32, range: Obj, out: Out, anchor: i32) -> i32 {
    if invalid(out) {
        return POINTER;
    }
    *out = Slot::default();
    let ed = editor(this);
    check!(ed, ec, false);
    let Payload::Property(key) = object(this).extra.payload else {
        return INVALID;
    };
    let Some((start, end)) = ed.span(range) else {
        return INVALID;
    };
    let pos = match anchor {
        0 => start,
        1 => end,
        _ => return INVALID,
    };
    let ranges = match spans(ed, key) {
        Ok(spans) => spans,
        Err(hr) => return hr,
    };
    for (l, r) in ranges {
        if (l == r && l == pos)
            || (anchor == 0 && l <= pos && pos < r)
            || (anchor == 1 && l < pos && pos <= r)
        {
            return ed.range((l, r), out);
        }
    }
    1 // S_FALSE
}

pub(super) fn read_only() -> w::ITfReadOnlyProperty_Vtbl {
    winelib::abi!(w::ITfReadOnlyProperty_Vtbl {
        base__: unknown(),
        GetType: get_type,
        EnumRanges: enum_ranges,
        GetValue: get_value,
        GetContext: context::top,
    })
}

pub(super) fn table() -> w::ITfProperty_Vtbl {
    winelib::abi!(w::ITfProperty_Vtbl {
        base__: unknown(),
        GetType: get_type,
        EnumRanges: enum_ranges,
        GetValue: get_value,
        GetContext: context::top,
        FindRange: find_range,
        SetValueStore: set_store,
        SetValue: set_value,
        Clear: clear,
    })
}
