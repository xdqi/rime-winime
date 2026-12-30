//! Plain text only. All offsets, lengths and run counts are UTF-16 units.
use super::*;
use w::{FORMATETC, POINT, RECT, TS_RUNINFO, TS_SELECTIONSTYLE, TS_SELECTION_ACP, TS_STATUS};

fn span(ed: &Editor, start: i32, end: i32) -> Option<Span> {
    (start >= 0 && start <= end && end as usize <= ed.text.borrow().len())
        .then_some((start as usize, end as usize))
}

fn fits(ed: &Editor, (a, b): Span, count: u32) -> bool {
    count as usize <= range::MAX_UNITS - (ed.text.borrow().len() - (b - a))
}

#[winelib::callback]
unsafe fn acp_status(this: Obj, out: *mut TS_STATUS) -> i32 {
    document!(this);
    if invalid(out) {
        return INVALID;
    }
    *out = TS_STATUS {
        dwDynamicFlags: 0,
        dwStaticFlags: 8,
    }; // TS_SS_NOHIDDENTEXT
    0
}

#[winelib::callback]
unsafe fn query_insert(
    this: Obj,
    start: i32,
    end: i32,
    count: u32,
    first: *mut i32,
    last: *mut i32,
) -> i32 {
    let ed = document!(this);
    if invalid(first) || invalid(last) {
        return INVALID;
    }
    let Some(range) = span(ed, start, end) else {
        return INVALID_POS;
    };
    if !fits(ed, range, count) {
        return INVALID;
    }
    // The adjusted replacement range is in pre-insertion coordinates. There
    // are no protected regions or embedded objects to skip in this document.
    *first = start;
    *last = end;
    0
}

#[winelib::callback]
unsafe fn acp_selection(
    this: Obj,
    index: u32,
    count: u32,
    out: *mut TS_SELECTION_ACP,
    fetched: *mut u32,
) -> i32 {
    let ed = document!(this, false);
    if invalid(fetched) {
        return INVALID;
    }
    *fetched = 0;
    if count == 0 || (index != 0 && index != u32::MAX) {
        return 1;
    }
    if invalid(out) {
        return INVALID;
    }
    let (a, b) = ed.selection.get();
    let style = ed.style.get();
    *out = TS_SELECTION_ACP {
        acpStart: a as i32,
        acpEnd: b as i32,
        style: TS_SELECTIONSTYLE {
            ase: style.ase,
            fInterimChar: style.fInterimChar,
        },
    };
    *fetched = 1;
    0
}

#[winelib::callback]
unsafe fn acp_set_selection(this: Obj, count: u32, input: *const TS_SELECTION_ACP) -> i32 {
    let ed = document!(this, true);
    if count != 1 || invalid(input) || !(0..=2).contains(&(*input).style.ase) {
        return INVALID;
    }
    let Some(range) = span(ed, (*input).acpStart, (*input).acpEnd) else {
        return INVALID_POS;
    };
    ed.selection.set(range);
    ed.style.set(w::TF_SELECTIONSTYLE {
        ase: (*input).style.ase,
        fInterimChar: (*input).style.fInterimChar,
    });
    ed.activity.changed();
    0
}

#[winelib::callback]
#[allow(clippy::too_many_arguments)]
unsafe fn acp_text(
    this: Obj,
    start: i32,
    end: i32,
    dest: *mut u16,
    cap: u32,
    copied: *mut u32,
    runs: *mut TS_RUNINFO,
    run_cap: u32,
    run_count: *mut u32,
    next: *mut i32,
) -> i32 {
    let ed = document!(this, false);
    if invalid(next)
        || !copied.is_aligned()
        || !run_count.is_aligned()
        || (cap != 0 && (invalid(dest) || copied.is_null()))
        || (run_cap != 0 && (invalid(runs) || run_count.is_null()))
    {
        return INVALID;
    }
    let end = if end == -1 {
        ed.text.borrow().len() as i32
    } else {
        end
    };
    let Some((a, b)) = span(ed, start, end) else {
        return INVALID_POS;
    };
    // A run-only request can describe the entire span in one plain run.
    let units = if cap == 0 && run_cap != 0 {
        b - a
    } else {
        (b - a).min(cap as usize)
    };
    if cap != 0 && units != 0 {
        #[cfg(winelib_target = "wow64")]
        if winelib::Ptr32::try_from_ptr(dest.wrapping_add(units - 1)).is_err() {
            return INVALID;
        }
        ptr::copy_nonoverlapping(ed.text.borrow()[a..b].as_ptr(), dest, units);
    }
    if !copied.is_null() {
        *copied = if cap == 0 { 0 } else { units as u32 };
    }
    let has_run = run_cap != 0 && units != 0;
    if has_run {
        *runs = TS_RUNINFO {
            uCount: units as u32,
            r#type: 0,
        }; // TS_RT_PLAIN
    }
    if !run_count.is_null() {
        *run_count = u32::from(has_run);
    }
    *next = (a + units) as i32;
    0
}

unsafe fn replace(
    ed: &Editor,
    range: Span,
    p: *const u16,
    count: u32,
    out: *mut TS_TEXTCHANGE,
) -> i32 {
    // Never let a counted ULONG wrap to the adapter's -1 sentinel.
    if invalid(out) || !fits(ed, range, count) {
        return INVALID;
    }
    let end = range.0 + count as usize;
    if count == 0 && range.0 == range.1 {
        ed.activity.changed();
    } else {
        let hr = ed.replace(range, p, count as i32);
        if hr != 0 {
            return hr;
        }
    }
    ed.caret(end);
    *out = merge(None, range, end);
    0
}

#[winelib::callback]
unsafe fn acp_set_text(
    this: Obj,
    flags: u32,
    start: i32,
    end: i32,
    p: *const u16,
    count: u32,
    out: *mut TS_TEXTCHANGE,
) -> i32 {
    let ed = document!(this, true);
    if flags & !1 != 0 {
        // TS_ST_CORRECTION
        return INVALID;
    }
    let Some(range) = span(ed, start, end) else {
        return INVALID_POS;
    };
    replace(ed, range, p, count, out)
}

#[winelib::callback]
unsafe fn acp_insert(
    this: Obj,
    flags: u32,
    p: *const u16,
    count: u32,
    first: *mut i32,
    last: *mut i32,
    out: *mut TS_TEXTCHANGE,
) -> i32 {
    const NOQUERY: u32 = 1;
    const QUERYONLY: u32 = 2;
    let query = flags == QUERYONLY;
    let ed = document!(this, !query);
    if flags > QUERYONLY || (flags != NOQUERY && (invalid(first) || invalid(last))) {
        return INVALID;
    }
    let range = ed.selection.get();
    if query {
        if !fits(ed, range, count) || !out.is_aligned() {
            return INVALID;
        }
        if !out.is_null() {
            *out = merge(None, range, range.0 + count as usize);
        }
    } else {
        let hr = replace(ed, range, p, count, out);
        if hr != 0 {
            return hr;
        }
    }
    if flags != NOQUERY {
        *first = range.0 as i32;
        *last = (range.0 + count as usize) as i32;
    }
    0
}

#[winelib::callback]
unsafe fn acp_end(this: Obj, out: *mut i32) -> i32 {
    let ed = document!(this, false);
    if invalid(out) {
        return INVALID;
    }
    *out = ed.text.borrow().len() as i32;
    0
}

#[winelib::callback]
unsafe fn query_embedded(this: Obj, _: *const GUID, _: *const FORMATETC, out: *mut i32) -> i32 {
    document!(this);
    if invalid(out) {
        return INVALID;
    }
    *out = 0;
    0
}

stubs! {
    no_formatted(i32, i32, Out);
    no_embedded(i32, *const GUID, *const GUID, Out);
    no_set_embedded(u32, i32, i32, Obj, *mut TS_TEXTCHANGE);
    no_insert_embedded(u32, Obj, *mut i32, *mut i32, *mut TS_TEXTCHANGE);
}

#[winelib::callback]
unsafe fn acp_view(this: Obj, out: *mut u32) -> i32 {
    document!(this);
    if invalid(out) {
        return INVALID;
    }
    *out = VIEW_COOKIE;
    0
}

#[winelib::callback]
unsafe fn acp_point(this: Obj, view: u32, pt: *const POINT, _: u32, out: *mut i32) -> i32 {
    document!(this, false);
    if view != VIEW_COOKIE || invalid(pt) || invalid(out) {
        return INVALID;
    }
    0x80040206u32 as i32 // TS_E_NOLAYOUT: no rendered glyphs to hit-test.
}

#[winelib::callback]
unsafe fn acp_ext(this: Obj, view: u32, a: i32, b: i32, rect: *mut RECT, clipped: *mut i32) -> i32 {
    let ed = document!(this, false);
    if view != VIEW_COOKIE || invalid(rect) || invalid(clipped) {
        return INVALID;
    }
    if span(ed, a, b).is_none() {
        return INVALID_POS;
    }
    // TSF specifies an empty rectangle for text that is not visible.
    *rect = RECT::default();
    *clipped = 0;
    0
}

#[winelib::callback]
unsafe fn acp_screen(this: Obj, view: u32, rect: *mut RECT) -> i32 {
    document!(this);
    if view != VIEW_COOKIE || invalid(rect) {
        return INVALID;
    }
    *rect = RECT::default();
    0
}

#[winelib::callback]
unsafe fn acp_window(this: Obj, view: u32, out: *mut StoredWindow) -> i32 {
    let ed = document!(this);
    if view != VIEW_COOKIE || invalid(out) {
        return INVALID;
    }
    *out = winelib::abi(ed.hwnd.get());
    0
}

pub(super) fn table() -> w::ITextStoreACP_Vtbl {
    winelib::abi!(w::ITextStoreACP_Vtbl {
        base__: unknown(),
        AdviseSink: grants::advise,
        UnadviseSink: grants::unadvise,
        RequestLock: grants::request_lock,
        GetStatus: acp_status,
        QueryInsert: query_insert,
        GetSelection: acp_selection,
        SetSelection: acp_set_selection,
        GetText: acp_text,
        SetText: acp_set_text,
        GetFormattedText: no_formatted,
        GetEmbedded: no_embedded,
        QueryInsertEmbedded: query_embedded,
        InsertEmbedded: no_set_embedded,
        InsertTextAtSelection: acp_insert,
        InsertEmbeddedAtSelection: no_insert_embedded,
        RequestSupportedAttrs: attrs::supported,
        RequestAttrsAtPosition: attrs::at_position,
        RequestAttrsTransitioningAtPosition: attrs::transitioning,
        FindNextAttrTransition: attrs::find_next,
        RetrieveRequestedAttrs: attrs::retrieve,
        GetEndACP: acp_end,
        GetActiveView: acp_view,
        GetACPFromPoint: acp_point,
        GetTextExt: acp_ext,
        GetScreenExt: acp_screen,
        GetWnd: acp_window,
    })
}
