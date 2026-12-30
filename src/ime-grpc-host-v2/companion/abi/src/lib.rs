//! Private ABI shared by the Winelib caller and its matching Windows DLL.
//! All pointers are borrowed for one synchronous call. No allocation crosses it.
#![no_std]

// Bindgen also builds this crate on the build host. Restrict the PE target,
// not the machine reading the declaration text.
#[cfg(all(windows, not(any(target_arch = "x86", target_arch = "x86_64"))))]
compile_error!("companion v1 requires i686 or x86_64");

include!("contract.rs");

/// Bindgen needs the Windows declarations, not the build machine's ABI.
pub const ABI: &str = include_str!("contract.rs");

mod shared;
pub use shared::*;
