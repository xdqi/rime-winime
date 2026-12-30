//! An edit record may outlive its read cookie, never the other way around.
use super::*;
use com::Implement;

#[winelib::implement(com::ITfEditRecord)]
struct Record(bool);
impl com::ITfEditRecord_Impl for Record {
    unsafe fn GetSelectionStatus(&self, out: *mut i32) -> i32 {
        if invalid(out) {
            return INVALID;
        }
        *out = i32::from(self.0);
        0
    }
    unsafe fn GetTextAndPropertyUpdates(
        &self,
        _: u32,
        _: *mut ConstSlot<GUID>,
        _: u32,
        out: Out,
    ) -> i32 {
        if invalid(out) {
            return INVALID;
        }
        *out = Slot::default();
        NOT_IMPL
    }
}
impl events::Observers {
    pub(super) unsafe fn notify(&self, ed: &Editor, changed: bool) {
        if self.is_empty() || ed.lock.get().is_some() {
            return;
        }
        let Ok(record) = Record(changed).into_com() else {
            return;
        };
        ed.lock.set(Some(Grant {
            client: 0,
            write: false,
        }));
        self.end_edit(ed.faces.ctx.address(), COOKIE, record.as_raw());
        ed.lock.set(None);
    }
}
