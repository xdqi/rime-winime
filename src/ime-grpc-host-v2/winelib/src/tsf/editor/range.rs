//! UTF-16 edits and independent anchors for all live ranges on the document.
use super::*;
use w::TF_HALTCOND;

// Bound both counted edits and the -1 (NUL-terminated) form. A scratch
// document must also fit signed ACP deltas and UTF-8 snapshot offsets.
pub(super) const MAX_UNITS: usize = 1 << 20;

unsafe fn length(p: *const u16, n: i32) -> Option<usize> {
    if n == 0 {
        return Some(0);
    }
    if invalid(p) || !(-1..=MAX_UNITS as i32).contains(&n) {
        return None;
    }
    if n >= 0 {
        return Some(n as usize);
    }
    // The caller guarantees a readable terminated string, not MAX_UNITS units.
    for i in 0..=MAX_UNITS {
        if with_units(p.wrapping_add(i), 1, |s| s.first() == Some(&0))? {
            return Some(i);
        }
    }
    None
}

use super::anchors::{adjusted, selection_after};

impl Editor {
    pub(super) unsafe fn replace(&self, span: Span, p: *const u16, n: i32) -> i32 {
        let Some(len) = length(p, n) else {
            return INVALID;
        };
        let (a, b) = span;
        let mut text = self.text.borrow_mut();
        if a > b || b > text.len() || text.len() - (b - a) > MAX_UNITS - len {
            return INVALID;
        }
        if text.try_reserve(len.saturating_sub(b - a)).is_err() {
            return OUT_OF_MEMORY;
        }
        if len == 0 {
            text.drain(a..b);
        } else if with_units(p, len as u32, |units| {
            text.splice(a..b, units.iter().copied());
        })
        .is_none()
        {
            return INVALID;
        }
        drop(text);
        self.activity.wrote();
        let end = a + len;
        // This includes the range being written, which becomes (a, end).
        for face in self.live.borrow().iter() {
            face.span.set(adjusted(face.span.get(), span, end));
        }
        let selection = selection_after(self.selection.get(), span, end);
        if selection == (end, end) {
            self.caret(end);
        } else {
            self.selection.set(selection);
        }
        self.layout_dirty.set(true);
        self.store.replaced(span, end);
        self.properties.adjust(span, end);
        0
    }
}

#[winelib::callback]
unsafe fn copy_range(this: Obj, out: Out) -> i32 {
    editor(this).range(object(this).span.get(), out)
}

#[winelib::callback]
unsafe fn get_text(
    this: Obj,
    ec: u32,
    flags: u32,
    dest: *mut u16,
    max: u32,
    copied: *mut u32,
) -> i32 {
    const MOVESTART: u32 = 1;
    const IGNOREEND: u32 = 2;
    if invalid(copied) || (max != 0 && invalid(dest)) {
        return INVALID;
    }
    *copied = 0;
    let ed = editor(this);
    check!(ed, ec, false);
    let o = object(this);
    let (a, b) = o.span.get();
    let text = ed.text.borrow();
    let end = if flags & IGNOREEND != 0 {
        text.len()
    } else {
        b
    };
    let Some(units) = text.get(a..end) else {
        return INVALID;
    };
    let n = units.len().min(max as usize);
    if n != 0 {
        ptr::copy_nonoverlapping(units.as_ptr(), dest, n);
        *copied = n as u32;
    }
    if flags & MOVESTART != 0 {
        o.span.set((a + n, b.max(a + n)));
    }
    0
}
#[winelib::callback]
unsafe fn set_text(this: Obj, ec: u32, _: u32, p: *const u16, n: i32) -> i32 {
    let ed = editor(this);
    check!(ed, ec, true);
    ed.replace(object(this).span.get(), p, n)
}

fn anchor((a, b): Span, which: i32) -> Option<usize> {
    match which {
        0 => Some(a),
        1 => Some(b),
        _ => None,
    }
}
#[winelib::callback]
unsafe fn collapse(this: Obj, ec: u32, which: i32) -> i32 {
    let ed = editor(this);
    check!(ed, ec, false);
    let o = object(this);
    let Some(p) = anchor(o.span.get(), which) else {
        return INVALID;
    };
    o.span.set((p, p));
    0
}
#[winelib::callback]
unsafe fn empty(this: Obj, ec: u32, out: *mut i32) -> i32 {
    let ed = editor(this);
    check!(ed, ec, false);
    if invalid(out) {
        return INVALID;
    }
    let (a, b) = object(this).span.get();
    *out = i32::from(a == b);
    0
}

unsafe fn compare(
    this: Obj,
    ec: u32,
    other: Obj,
    which: i32,
    out: *mut i32,
    end: bool,
    equal: bool,
) -> i32 {
    let ed = editor(this);
    check!(ed, ec, false);
    if invalid(out) {
        return INVALID;
    }
    let Some(pos) = ed.span(other).and_then(|s| anchor(s, which)) else {
        return INVALID;
    };
    let (a, b) = object(this).span.get();
    let here = if end { b } else { a };
    *out = if equal {
        i32::from(here == pos)
    } else {
        here.cmp(&pos) as i32
    };
    0
}
#[winelib::callback]
unsafe fn compare_start(this: Obj, ec: u32, other: Obj, which: i32, out: *mut i32) -> i32 {
    compare(this, ec, other, which, out, false, false)
}
#[winelib::callback]
unsafe fn compare_end(this: Obj, ec: u32, other: Obj, which: i32, out: *mut i32) -> i32 {
    compare(this, ec, other, which, out, true, false)
}
#[winelib::callback]
unsafe fn equal_start(this: Obj, ec: u32, other: Obj, which: i32, out: *mut i32) -> i32 {
    compare(this, ec, other, which, out, false, true)
}
#[winelib::callback]
unsafe fn equal_end(this: Obj, ec: u32, other: Obj, which: i32, out: *mut i32) -> i32 {
    compare(this, ec, other, which, out, true, true)
}

pub(super) unsafe fn shift_to(this: Obj, ec: u32, other: Obj, which: i32, end: bool) -> i32 {
    let ed = editor(this);
    let o = object(this);
    let composition = o.id == COMPOSITION;
    check!(ed, ec, composition);
    if composition && ed.active.get() != this {
        return DISCONNECTED;
    }
    let Some(pos) = ed.span(other).and_then(|s| anchor(s, which)) else {
        return INVALID;
    };
    let (a, b) = o.span.get();
    o.span.set(if end {
        (a.min(pos), pos)
    } else {
        (pos, b.max(pos))
    });
    0
}
#[winelib::callback]
unsafe fn shift_start_to(this: Obj, ec: u32, other: Obj, which: i32) -> i32 {
    shift_to(this, ec, other, which, false)
}
#[winelib::callback]
unsafe fn shift_end_to(this: Obj, ec: u32, other: Obj, which: i32) -> i32 {
    shift_to(this, ec, other, which, true)
}

#[winelib::callback]
unsafe fn shift_start(
    this: Obj,
    ec: u32,
    by: i32,
    moved: *mut i32,
    halt: *const TF_HALTCOND,
) -> i32 {
    let ed = editor(this);
    check!(ed, ec, false);
    if !halt.is_null() {
        return NOT_IMPL;
    }
    if invalid(moved) {
        return INVALID;
    }
    let o = object(this);
    let (a, b) = o.span.get();
    let new = a.saturating_add_signed(by as isize).min(b);
    *moved = new as i32 - a as i32;
    o.span.set((new, b));
    0
}
#[winelib::callback]
unsafe fn shift_end(this: Obj, ec: u32, by: i32, moved: *mut i32, halt: *const TF_HALTCOND) -> i32 {
    let ed = editor(this);
    check!(ed, ec, false);
    if !halt.is_null() {
        return NOT_IMPL;
    }
    if invalid(moved) {
        return INVALID;
    }
    let o = object(this);
    let (a, b) = o.span.get();
    let new = b
        .saturating_add_signed(by as isize)
        .min(ed.text.borrow().len())
        .max(a);
    *moved = new as i32 - b as i32;
    o.span.set((a, new));
    0
}

stubs! {
    no_range_get_formatted_text(u32, Out);
    no_range_get_embedded(u32, *const GUID, *const GUID, Out);
    no_range_insert_embedded(u32, u32, Obj);
    no_range_shift_start_region(u32, i32, *mut i32);
    no_range_shift_end_region(u32, i32, *mut i32);
    no_range_adjust_for_insert(u32, u32, *mut i32);
    no_range_get_gravity(*mut i32, *mut i32);
    no_range_set_gravity(u32, i32, i32);
}

pub(super) fn table() -> w::ITfRange_Vtbl {
    winelib::abi!(w::ITfRange_Vtbl {
        base__: unknown(),
        GetText: get_text,
        SetText: set_text,
        GetFormattedText: no_range_get_formatted_text,
        GetEmbedded: no_range_get_embedded,
        InsertEmbedded: no_range_insert_embedded,
        ShiftStart: shift_start,
        ShiftEnd: shift_end,
        ShiftStartToRange: shift_start_to,
        ShiftEndToRange: shift_end_to,
        ShiftStartRegion: no_range_shift_start_region,
        ShiftEndRegion: no_range_shift_end_region,
        IsEmpty: empty,
        Collapse: collapse,
        IsEqualStart: equal_start,
        IsEqualEnd: equal_end,
        CompareStart: compare_start,
        CompareEnd: compare_end,
        AdjustForInsert: no_range_adjust_for_insert,
        GetGravity: no_range_get_gravity,
        SetGravity: no_range_set_gravity,
        Clone: copy_range,
        GetContext: context::top,
    })
}
