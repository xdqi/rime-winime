//! The cdylib and the Rust test harness both export main. Test the exact
//! menu policy used by the probe without linking a Wine entry point.
#[path = "../src/menu.rs"]
mod menu;
