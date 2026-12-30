// The two inputs point at caller-owned GUIDs; the result is a target-width interface slot.
pub type GetClass = unsafe extern "system" fn(*const u8, *const u8, *mut usize) -> i32;
pub mod exports {pub use super::GetClass as DllGetClassObject;}
