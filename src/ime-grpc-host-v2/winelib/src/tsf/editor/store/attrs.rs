//! Only expose the composing attribute. The scratch document does not carry
//! language, formatting, reading or text-owner metadata.
use super::*;
use w::TS_ATTRVAL;

const COMPOSING: u128 = 0xe12ac060_af15_11d2_afc5_00105a2799b5;
const BACKWARDS: u32 = 1;
const WANT_VALUE: u32 = 8;
const WANT_END: u32 = 16;

pub(in super::super) fn composing(ed: &Editor) -> Option<Span> {
    let active = ed.active.get();
    if !active.is_null() {
        return ed
            .live
            .borrow()
            .iter()
            .find(|face| face.address() == active)
            .map(|face| face.span.get());
    }
    ed.store.composition.borrow().as_ref()?.span.get()
}

unsafe fn requested(count: u32, filter: *const GUID) -> com::Result<bool> {
    if count == 0 {
        return Ok(true);
    }
    if invalid(filter) || count > 4096 {
        return Err(INVALID);
    }
    #[cfg(winelib_target = "wow64")]
    if ConstSlot::try_from_ptr(filter.wrapping_add(count as usize - 1)).is_err() {
        return Err(INVALID);
    }
    Ok((0..count as usize).any(|i| value(&*filter.add(i)) == COMPOSING))
}

unsafe fn request(
    ed: &Editor,
    pos: Option<i32>,
    transitions: bool,
    count: u32,
    filter: *const GUID,
    flags: u32,
) -> i32 {
    ed.store.attribute.set(None);
    if pos.is_some_and(|p| p < 0 || p as usize > ed.text.borrow().len()) {
        return INVALID_POS;
    }
    match requested(count, filter) {
        Ok(true) => (),
        Ok(false) => return 0,
        Err(hr) => return hr,
    }
    let mut present = ed.is_composing();
    if let Some(pos) = pos {
        let p = pos as usize;
        match composing(ed) {
            Some((a, b)) => {
                if transitions && (a == b || (p != a && p != b)) {
                    return 0;
                }
                present = if flags & WANT_END != 0 {
                    a < p && p <= b
                } else {
                    a <= p && p < b
                };
            }
            None if present || transitions => return 0,
            None => (),
        }
    }
    let mut attr = TS_ATTRVAL {
        idAttr: guid(COMPOSING),
        ..Default::default()
    };
    if flags & WANT_VALUE != 0 {
        attr.varValue.Anonymous.Anonymous.vt = 3; // VT_I4
        attr.varValue.Anonymous.Anonymous.Anonymous.lVal = i32::from(present);
    }
    ed.store.attribute.set(Some(attr));
    0
}

#[winelib::callback]
pub(super) unsafe fn supported(this: Obj, flags: u32, count: u32, filter: *const GUID) -> i32 {
    request(document!(this), None, false, count, filter, flags)
}

#[winelib::callback]
pub(super) unsafe fn at_position(
    this: Obj,
    pos: i32,
    count: u32,
    filter: *const GUID,
    flags: u32,
) -> i32 {
    request(
        document!(this, false),
        Some(pos),
        false,
        count,
        filter,
        flags,
    )
}

#[winelib::callback]
pub(super) unsafe fn transitioning(
    this: Obj,
    pos: i32,
    count: u32,
    filter: *const GUID,
    flags: u32,
) -> i32 {
    request(
        document!(this, false),
        Some(pos),
        true,
        count,
        filter,
        flags,
    )
}

#[winelib::callback]
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn find_next(
    this: Obj,
    start: i32,
    halt: i32,
    count: u32,
    filter: *const GUID,
    flags: u32,
    next: *mut i32,
    found: *mut i32,
    offset: *mut i32,
) -> i32 {
    let ed = document!(this, false);
    if invalid(next) || invalid(found) || !offset.is_aligned() {
        return INVALID;
    }
    let len = ed.text.borrow().len() as i32;
    let back = flags & BACKWARDS != 0;
    let halt = if halt == -1 { len } else { halt };
    if !(0..=len).contains(&start)
        || !(0..=len).contains(&halt)
        || (back && start < halt)
        || (!back && start > halt)
    {
        return INVALID_POS;
    }
    let wanted = match requested(count, filter) {
        Ok(wanted) => wanted,
        Err(hr) => return hr,
    };
    let hit = composing(ed)
        .filter(|(a, b)| wanted && a != b)
        .and_then(|(a, b)| {
            let edges = if back { [b, a] } else { [a, b] };
            edges.into_iter().map(|p| p as i32).find(|&p| {
                if back {
                    halt <= p && p < start
                } else {
                    start < p && p <= halt
                }
            })
        });
    *next = hit.unwrap_or(halt);
    *found = i32::from(hit.is_some());
    if !offset.is_null() {
        *offset = (*next - start).abs();
    }
    0
}

#[winelib::callback]
pub(super) unsafe fn retrieve(
    this: Obj,
    count: u32,
    out: *mut TS_ATTRVAL,
    fetched: *mut u32,
) -> i32 {
    let ed = document!(this);
    if invalid(fetched) || (count != 0 && invalid(out)) {
        return INVALID;
    }
    *fetched = 0;
    if count != 0 {
        if let Some(attr) = ed.store.attribute.take() {
            *out = attr;
            *fetched = 1;
        }
    }
    0
}
