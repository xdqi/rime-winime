//! Additional faces of the scratch editor. Like the base interfaces, these
//! live on the document STA and expose only target-width slots to the TIP.
use super::*;

mod enumeration;
mod property;
use enumeration::Snapshot;
pub(super) use property::Properties;

pub(super) const RANGE_ACP: u128 = 0x057a6296_029b_4154_b79a_0d461d4ea94c;
const COMPOSITION_VIEW: u128 = 0xd7540241_f9a1_4364_befc_dbcd2c4395b7;
const ENUM_VIEWS: u128 = 0x5efd22ba_7838_46cb_88e2_cadb14124f8f;
const ENUM_RANGES: u128 = 0xf99d3f40_8e32_11d2_bf46_00105a2799b5;
const PROPERTY: u128 = 0xe2449660_9542_11d2_bf46_00105a2799b5;
const READ_ONLY: u128 = 0x17d49a3d_f8b8_4b2f_b254_52319dd64c53;
const POINTER: i32 = 0x80004003u32 as i32;

// The independent selection anchor only exists for the native x64 Google TIP.
api::on_win64! {
    type SelectionHandle = std::sync::Weak<selection::Selection>;
}
api::on_win32! {
    type SelectionHandle = ();
}

pub(super) struct Tables {
    view: w::ITfCompositionView_Vtbl,
    views: w::IEnumITfCompositionView_Vtbl,
    ranges: w::IEnumTfRanges_Vtbl,
    property: w::ITfProperty_Vtbl,
    read_only: w::ITfReadOnlyProperty_Vtbl,
}

pub(super) fn tables() -> Tables {
    Tables {
        view: winelib::abi!(w::ITfCompositionView_Vtbl {
            base__: w::IUnknown_Vtbl {
                QueryInterface: view_query,
                AddRef: view_add,
                Release: view_release,
            },
            GetOwnerClsid: owner,
            GetRange: view_range,
        }),
        views: enumeration::views(),
        ranges: enumeration::ranges(),
        property: property::table(),
        read_only: property::read_only(),
    }
}

enum Payload {
    Plain,
    // Never constructed on Win32; the field type keeps the variant uninhabited
    // in practice and the matches below are compiled out.
    #[allow(dead_code)]
    Selection(SelectionHandle),
    Property(u128),
    Enum(Snapshot),
}

// The composition view is an interior interface pointer, not a second Object.
// It has no independent anchor, registry entry, reference count or IUnknown.
#[repr(C)]
pub(super) struct Data {
    view: ConstSlot<c_void>,
    payload: Payload,
}

impl Drop for Data {
    fn drop(&mut self) {
        api::on_win64! {
            if let Payload::Selection(link) = &self.payload {
                selection::disconnect(link);
            }
        }
    }
}

impl Data {
    api::on_win64! {
        pub(super) fn set_selection(&mut self, link: std::sync::Weak<selection::Selection>) {
            self.payload = Payload::Selection(link);
        }
    }

    pub(super) fn selection(&self) -> Option<Obj> {
        api::on_win64! {
            if let Payload::Selection(link) = &self.payload {
                return Some(link.as_ptr().cast_mut().cast());
            }
        }
        None
    }

    pub(super) fn new(doc: *const Editor, id: u128) -> Self {
        // Fixed faces are created inside Rc::new_cyclic, before `doc` is live.
        // Only StartComposition constructs a COMPOSITION, after initialization.
        let view = if id == COMPOSITION {
            let editor = unsafe { &*doc };
            winelib::abi(ptr::from_ref(&editor.tables.extra.view).cast::<c_void>())
        } else {
            ConstSlot::default()
        };
        Self {
            view,
            payload: Payload::Plain,
        }
    }
}

pub(super) fn dynamic(id: u128) -> bool {
    matches!(id, ENUM_VIEWS | ENUM_RANGES | PROPERTY | READ_ONLY)
}

// Called before the final removal from Editor::live. Releasing a snapshot can
// recursively release its last composition/range. The still-registered enum
// keeps the detached document alive throughout those releases.
pub(super) fn on_zero(o: &Object) {
    if let Payload::Enum(snapshot) = &o.extra.payload {
        snapshot.clear();
    }
}

// Only for a validated face of this editor, never a foreign COM pointer.
struct Held(Obj);
impl Held {
    unsafe fn borrow(this: Obj) -> Self {
        retain(this);
        Self(this)
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        unsafe { release(self.0) };
    }
}

unsafe fn give_view(root: &Object, out: Out) -> i32 {
    let address = root.address();
    retain(address);
    *out = winelib::abi(address.byte_add(std::mem::offset_of!(Object, extra)));
    0
}

// The caller already checked and cleared the output and handled the primary IID.
pub(super) unsafe fn query(root: &Object, iid: u128, out: Out) -> i32 {
    match (root.id, iid) {
        (RANGE, RANGE_ACP) | (PROPERTY, READ_ONLY) => give(root, out),
        (COMPOSITION, COMPOSITION_VIEW) => give_view(root, out),
        _ => NO_INTERFACE,
    }
}

unsafe fn composition(view: Obj) -> Obj {
    view.byte_sub(std::mem::offset_of!(Object, extra))
}

#[api::callback]
unsafe fn view_query(this: Obj, iid: *const GUID, out: Out) -> i32 {
    if invalid(out) {
        return INVALID;
    }
    *out = Slot::default();
    if invalid(iid) || this.is_null() {
        return INVALID;
    }
    let root = object(composition(this));
    match value(&*iid) {
        UNKNOWN | COMPOSITION => give(root, out),
        COMPOSITION_VIEW => give_view(root, out),
        _ => NO_INTERFACE,
    }
}
#[api::callback]
unsafe fn view_add(this: Obj) -> u32 {
    retain(composition(this))
}
#[api::callback]
unsafe fn view_release(this: Obj) -> u32 {
    release(composition(this))
}
#[api::callback]
unsafe fn owner(this: Obj, out: *mut GUID) -> i32 {
    if invalid(out) {
        return POINTER;
    }
    *out = guid(editor(composition(this)).owner);
    0
}
#[api::callback]
unsafe fn view_range(this: Obj, out: Out) -> i32 {
    // A snapshot can outlive EndComposition. Never substitute the new active
    // composition, even if the original was the only item in the snapshot.
    let root = composition(this);
    editor(root).range(object(root).span.get(), out)
}

#[api::callback]
pub(super) unsafe fn enum_compositions(this: Obj, out: Out) -> i32 {
    Snapshot::compositions(editor(this), None, out)
}
#[api::callback]
pub(super) unsafe fn find_composition(this: Obj, ec: u32, range: Obj, out: Out) -> i32 {
    if invalid(out) {
        return POINTER;
    }
    *out = Slot::default();
    let ed = editor(this);
    check!(ed, ec, false);
    // A null range searches the whole document, including a zero-length edit.
    let filter = if range.is_null() {
        None
    } else if let Some(span) = ed.span(range) {
        Some(span)
    } else {
        return INVALID;
    };
    Snapshot::compositions(ed, filter, out)
}

#[api::callback]
pub(super) unsafe fn get_property(this: Obj, key: *const GUID, out: Out) -> i32 {
    property::new(editor(this), key, false, out)
}
#[api::callback]
pub(super) unsafe fn get_app_property(this: Obj, key: *const GUID, out: Out) -> i32 {
    property::new(editor(this), key, true, out)
}

#[api::callback]
unsafe fn get_extent(this: Obj, start: *mut i32, len: *mut i32) -> i32 {
    if invalid(start) || invalid(len) {
        return POINTER;
    }
    let (a, b) = object(this).span.get();
    *start = a as i32;
    *len = (b - a) as i32;
    0
}
#[api::callback]
unsafe fn set_extent(this: Obj, start: i32, len: i32) -> i32 {
    const INVALID_POS: i32 = 0x80040200u32 as i32;
    let Some(end) = start.checked_add(len) else {
        return INVALID_POS;
    };
    if start < 0 || len < 0 || end as usize > editor(this).text.borrow().len() {
        return INVALID_POS;
    }
    object(this).span.set((start as usize, end as usize));
    0
}

pub(super) fn range_table() -> w::ITfRangeACP_Vtbl {
    // The generator flattens inheritance. Reuse the already projected fields;
    // only the two additional callbacks need target ABI conversion here.
    let base = range::table();
    w::ITfRangeACP_Vtbl {
        base__: base.base__,
        GetText: base.GetText,
        SetText: base.SetText,
        GetFormattedText: base.GetFormattedText,
        GetEmbedded: base.GetEmbedded,
        InsertEmbedded: base.InsertEmbedded,
        ShiftStart: base.ShiftStart,
        ShiftEnd: base.ShiftEnd,
        ShiftStartToRange: base.ShiftStartToRange,
        ShiftEndToRange: base.ShiftEndToRange,
        ShiftStartRegion: base.ShiftStartRegion,
        ShiftEndRegion: base.ShiftEndRegion,
        IsEmpty: base.IsEmpty,
        Collapse: base.Collapse,
        IsEqualStart: base.IsEqualStart,
        IsEqualEnd: base.IsEqualEnd,
        CompareStart: base.CompareStart,
        CompareEnd: base.CompareEnd,
        AdjustForInsert: base.AdjustForInsert,
        GetGravity: base.GetGravity,
        SetGravity: base.SetGravity,
        Clone: base.Clone,
        GetContext: base.GetContext,
        GetExtent: w::ITfRangeACP_Vtbl::__winelib_abi_GetExtent(get_extent),
        SetExtent: w::ITfRangeACP_Vtbl::__winelib_abi_SetExtent(set_extent),
    }
}
