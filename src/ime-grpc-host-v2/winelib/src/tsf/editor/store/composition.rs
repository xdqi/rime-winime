//! Native composition ownership is independent of adapter-created objects.
use super::*;

pub(super) struct Active {
    identity: com::IUnknown,
    pub(super) view: Rc<com::ITfCompositionView>,
    pub(super) span: Cell<Option<Span>>,
}

unsafe fn extent(ed: &Editor, view: Obj, new_range: Obj) -> com::Result<Option<Span>> {
    // A composition need not expose ACP positions. Keep its lifetime even
    // when no extent is available; never substitute the current selection.
    let range = if new_range.is_null() {
        com::ITfRange::from_raw(output(|out| w::ITfCompositionView_GetRange(view, out))?)?
    } else {
        com::ITfRange::from_borrowed(new_range)?
    };
    let acp = match range.cast::<com::ITfRangeACP>() {
        Ok(acp) => acp,
        Err(NO_INTERFACE) => return Ok(None),
        Err(hr) => return Err(hr),
    };
    let mut start = mem::new(-1i32).map_err(|_| OUT_OF_MEMORY)?;
    let mut count = mem::new(-1i32).map_err(|_| OUT_OF_MEMORY)?;
    ok(w::ITfRangeACP_GetExtent(
        acp.as_raw(),
        &mut *start,
        &mut *count,
    ))?;
    let end = start.checked_add(*count).ok_or(INVALID_POS)?;
    if *start < 0 || *count < 0 || end as usize > ed.text.borrow().len() {
        return Err(INVALID_POS);
    }
    Ok(Some((*start as usize, end as usize)))
}

#[winelib::callback]
unsafe fn owner_start(this: Obj, view: Obj, accepted: *mut i32) -> i32 {
    let ed = document!(this);
    if invalid(accepted) || view.is_null() {
        return INVALID;
    }
    *accepted = 0;
    if ed.is_composing() {
        return 0;
    }
    let identity = match qi(view, UNKNOWN).and_then(|p| com::IUnknown::from_raw(p)) {
        Ok(id) => id,
        Err(hr) => return hr,
    };
    let owner = match com::ITfCompositionView::from_borrowed(view) {
        Ok(v) => Rc::new(v),
        Err(hr) => return hr,
    };
    let span = match extent(ed, view, ptr::null_mut()) {
        Ok(span) => span,
        Err(NOT_IMPL | NO_INTERFACE) => None,
        Err(hr) => return hr,
    };
    if ed.store.closed.get() {
        return DISCONNECTED;
    }
    if !ed.is_composing() {
        ed.store.composition.replace(Some(Rc::new(Active {
            identity,
            view: owner,
            span: Cell::new(span),
        })));
        ed.activity.changed();
        *accepted = 1;
    }
    0
}

unsafe fn active(ed: &Editor, view: Obj) -> com::Result<Rc<Active>> {
    if view.is_null() {
        return Err(INVALID);
    }
    let id = com::IUnknown::from_raw(qi(view, UNKNOWN)?)?;
    let current = ed.store.composition.borrow().clone().ok_or(DISCONNECTED)?;
    if current.identity.as_raw() != id.as_raw() {
        return Err(INVALID);
    }
    Ok(current)
}

fn current(ed: &Editor, active: &Rc<Active>) -> bool {
    ed.store
        .composition
        .borrow()
        .as_ref()
        .is_some_and(|item| Rc::ptr_eq(active, item))
}

#[winelib::callback]
unsafe fn owner_update(this: Obj, view: Obj, new_range: Obj) -> i32 {
    let ed = document!(this);
    let active = match active(ed, view) {
        Ok(active) => active,
        Err(hr) => return hr,
    };
    let span = match extent(ed, view, new_range) {
        Ok(span) => span,
        Err(NOT_IMPL | NO_INTERFACE) => None,
        Err(hr) => return hr,
    };
    // GetRange, QI, GetExtent and Release can all reenter OnEndComposition.
    if !current(ed, &active) {
        return DISCONNECTED;
    }
    active.span.set(span);
    ed.activity.changed();
    0
}

#[winelib::callback]
unsafe fn owner_end(this: Obj, view: Obj) -> i32 {
    let ed = document!(this);
    let active = match active(ed, view) {
        Ok(active) => active,
        Err(hr) => return hr,
    };
    if !current(ed, &active) {
        return DISCONNECTED;
    }
    ed.store.composition.take();
    ed.activity.ended();
    0
}

pub(super) fn table() -> w::ITfContextOwnerCompositionSink_Vtbl {
    winelib::abi!(w::ITfContextOwnerCompositionSink_Vtbl {
        base__: unknown(),
        OnStartComposition: owner_start,
        OnUpdateComposition: owner_update,
        OnEndComposition: owner_end,
    })
}
