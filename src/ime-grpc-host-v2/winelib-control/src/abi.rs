//! Use the projected records directly: no pointer casts between duplicate ABIs.
include!(concat!(env!("OUT_DIR"), "/companion.rs"));

#[path = "../../companion/abi/src/shared.rs"]
mod shared;
pub use shared::*;
