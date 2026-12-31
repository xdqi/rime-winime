//! Synchronous document, context, composition and headless view callbacks.
use super::*;
use w::{POINT, RECT, TF_SELECTION, TS_STATUS};

#[winelib::callback]
pub(super) unsafe fn top(this: Obj, out: Out) -> i32 {
    give(&editor(this).faces.ctx, out)
}
#[winelib::callback]
unsafe fn doc(this: Obj, out: Out) -> i32 {
    give(&editor(this).faces.doc, out)
}
#[winelib::callback]
unsafe fn view(this: Obj, out: Out) -> i32 {
    give(&editor(this).faces.view, out)
}
#[winelib::callback]
unsafe fn status(_: Obj, out: *mut TS_STATUS) -> i32 {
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
unsafe fn edit(this: Obj, client: u32, session: Obj, mode: u32, result: *mut i32) -> i32 {
    store::request_edit(this, client, session, mode, result)
}

#[winelib::callback]
unsafe fn in_write(this: Obj, client: u32, out: *mut i32) -> i32 {
    if invalid(out) {
        return INVALID;
    }
    *out = i32::from(
        editor(this)
            .lock
            .get()
            .is_some_and(|g| g.client == client && g.write),
    );
    0
}

#[winelib::callback]
unsafe fn select(
    this: Obj,
    ec: u32,
    index: u32,
    count: u32,
    out: *mut TF_SELECTION,
    n: *mut u32,
) -> i32 {
    if invalid(n) {
        return INVALID;
    }
    *n = 0;
    let ed = editor(this);
    check!(ed, ec, false);
    if count == 0 || (index != 0 && index != u32::MAX) {
        return 1;
    }
    if invalid(out) {
        return INVALID;
    }
    *out = TF_SELECTION {
        range: Slot::default(),
        style: ed.style.get(),
    };
    let slot = ptr::addr_of_mut!((*out).range);
    #[cfg(winelib_target = "x86_64")]
    if ed.owner == GOOGLE_JA && ed.native_edits {
        let hr = selection::Selection::publish(ed, slot);
        *n = u32::from(hr == 0);
        return hr;
    }
    let hr = ed.range(ed.selection.get(), slot);
    if hr == 0 {
        *n = 1;
    }
    hr
}

#[winelib::callback]
unsafe fn set_select(this: Obj, ec: u32, n: u32, sel: *const TF_SELECTION) -> i32 {
    let ed = editor(this);
    check!(ed, ec, true);
    if n != 1 || invalid(sel) {
        return INVALID;
    }
    let Some(span) = ed.span(unpack((*sel).range)) else {
        return INVALID;
    };
    ed.selection.set(span);
    ed.activity.changed();
    ed.style.set((*sel).style);
    0
}

#[winelib::callback]
unsafe fn get_start(this: Obj, ec: u32, out: Out) -> i32 {
    let ed = editor(this);
    check!(ed, ec, false);
    ed.range((0, 0), out)
}
#[winelib::callback]
unsafe fn get_end(this: Obj, ec: u32, out: Out) -> i32 {
    let ed = editor(this);
    check!(ed, ec, false);
    let end = ed.text.borrow().len();
    ed.range((end, end), out)
}

#[winelib::callback]
unsafe fn insert(this: Obj, ec: u32, mode: u32, text: *const u16, len: i32, out: Out) -> i32 {
    const NOQUERY: u32 = 1;
    const QUERYONLY: u32 = 2;
    let ed = editor(this);
    let query = mode & QUERYONLY != 0;
    let no_range = mode & NOQUERY != 0;
    check!(ed, ec, !query);
    let selection = ed.selection.get();
    if query {
        return if no_range {
            INVALID
        } else {
            ed.range(selection, out)
        };
    }
    // Allocate before editing: a failed output allocation must not leave text
    // that could be delivered despite a failed InsertTextAtSelection.
    if !no_range {
        let hr = ed.range(selection, out);
        if hr != 0 {
            return hr;
        }
    }
    let hr = ed.replace(selection, text, len);
    if hr != 0 && !no_range {
        release(unpack(*out));
        *out = Slot::default();
    }
    hr
}

#[winelib::callback]
unsafe fn start(this: Obj, ec: u32, range: Obj, sink: Obj, out: Out) -> i32 {
    if invalid(out) {
        return INVALID;
    }
    *out = Slot::default();
    let ed = editor(this);
    check!(ed, ec, true);
    if ed.is_composing() {
        return 0x80040508u32 as i32; // TF_E_COMPOSITION_REJECTED
    }
    let owner = if sink.is_null() {
        None
    } else {
        match com::ITfCompositionSink::from_borrowed(sink) {
            Ok(s) => Some(s),
            Err(hr) => return hr,
        }
    };
    if ed.is_composing() {
        return 0x80040508u32 as i32;
    }
    let Some(span) = ed.span(range) else {
        return INVALID;
    };
    let hr = ed.publish(
        Object::new(ed, COMPOSITION, &ed.tables.composition),
        span,
        out,
    );
    if hr == 0 {
        ed.sink.set(owner);
    }
    hr
}

#[winelib::callback]
unsafe fn comp_range(this: Obj, out: Out) -> i32 {
    let ed = editor(this);
    if ed.active.get() != this {
        return DISCONNECTED;
    }
    ed.range(object(this).span.get(), out)
}
#[winelib::callback]
unsafe fn comp_start(this: Obj, ec: u32, other: Obj) -> i32 {
    range::shift_to(this, ec, other, 0, false)
}
#[winelib::callback]
unsafe fn comp_end(this: Obj, ec: u32, other: Obj) -> i32 {
    range::shift_to(this, ec, other, 1, true)
}
#[winelib::callback]
unsafe fn finish(this: Obj, ec: u32) -> i32 {
    let ed = editor(this);
    check!(ed, ec, true);
    if ed.active.get() != this {
        return DISCONNECTED;
    }
    ed.end_active();
    0
}

#[winelib::callback]
unsafe fn ext(this: Obj, ec: u32, range: Obj, rect: *mut RECT, clipped: *mut i32) -> i32 {
    let ed = editor(this);
    check!(ed, ec, false);
    if invalid(rect) || invalid(clipped) || ed.span(range).is_none() {
        return INVALID;
    }
    *rect = RECT {
        left: 0,
        top: 0,
        right: 1,
        bottom: 20,
    };
    *clipped = 0;
    0
}
#[winelib::callback]
unsafe fn screen(_: Obj, rect: *mut RECT) -> i32 {
    if invalid(rect) {
        return INVALID;
    }
    *rect = RECT {
        left: 0,
        top: 0,
        right: 800,
        bottom: 600,
    };
    0
}

#[winelib::callback]
unsafe fn get_wnd(this: Obj, out: *mut StoredWindow) -> i32 {
    if invalid(out) {
        return INVALID;
    }
    let hwnd = editor(this).hwnd.get();
    *out = winelib::abi(hwnd);
    if hwnd.is_null() {
        NOT_IMPL
    } else {
        0
    }
}

stubs! {
    no_doc_create_context(u32, u32, Obj, Out, *mut u32);
    no_doc_push(Obj);
    no_doc_pop(u32);
    no_doc_enum_contexts(Out);
    no_ctx_enum_views(Out);
    no_ctx_track_properties(*mut ConstSlot<GUID>, u32, *mut ConstSlot<GUID>, u32, Out);
    no_ctx_enum_properties(Out);
    no_ctx_create_range_backup(u32, Obj, Out);
    no_compose_take_ownership(u32, Obj, Obj, Out);
    no_insert_embedded(u32, u32, Obj, Out);
    no_view_get_range_from_point(u32, *const POINT, u32, Out);
}

pub(super) fn tables() -> Tables {
    Tables {
        doc: winelib::abi!(w::ITfDocumentMgr_Vtbl {
            base__: unknown(),
            CreateContext: no_doc_create_context,
            Push: no_doc_push,
            Pop: no_doc_pop,
            GetTop: top,
            GetBase: top,
            EnumContexts: no_doc_enum_contexts,
        }),
        ctx: winelib::abi!(w::ITfContext_Vtbl {
            base__: unknown(),
            RequestEditSession: edit,
            InWriteSession: in_write,
            GetSelection: select,
            SetSelection: set_select,
            GetStart: get_start,
            GetEnd: get_end,
            GetActiveView: view,
            EnumViews: no_ctx_enum_views,
            GetStatus: status,
            GetProperty: extra::get_property,
            GetAppProperty: extra::get_app_property,
            TrackProperties: no_ctx_track_properties,
            EnumProperties: no_ctx_enum_properties,
            GetDocumentMgr: doc,
            CreateRangeBackup: no_ctx_create_range_backup,
        }),
        compose: winelib::abi!(w::ITfContextComposition_Vtbl {
            base__: unknown(),
            StartComposition: start,
            EnumCompositions: extra::enum_compositions,
            FindComposition: extra::find_composition,
            TakeOwnership: no_compose_take_ownership,
        }),
        insert: winelib::abi!(w::ITfInsertAtSelection_Vtbl {
            base__: unknown(),
            InsertTextAtSelection: insert,
            InsertEmbeddedAtSelection: no_insert_embedded,
        }),
        composition: winelib::abi!(w::ITfComposition_Vtbl {
            base__: unknown(),
            GetRange: comp_range,
            ShiftStart: comp_start,
            ShiftEnd: comp_end,
            EndComposition: finish,
        }),
        view: winelib::abi!(w::ITfContextView_Vtbl {
            base__: unknown(),
            GetRangeFromPoint: no_view_get_range_from_point,
            GetTextExt: ext,
            GetScreenExt: screen,
            GetWnd: get_wnd,
        }),
        range: extra::range_table(),
        extra: extra::tables(),
    }
}
