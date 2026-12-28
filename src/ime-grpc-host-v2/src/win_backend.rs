//! Blocking operations for a Windows owner thread, never for the RPC reactor.
//! The interface deliberately does not require `Send` or `Sync`.

use crate::win_model::{Context, KeyEvent};
use crate::win_tsf::TsfRimeAdapter;
use futures_executor::block_on;

pub trait WindowsBackend {
    fn open(&mut self) -> Option<usize>;
    fn close(&mut self, id: usize);
    fn key(&mut self, id: usize, key: &KeyEvent) -> bool;
    /// Only consult this after the backend accepts an event.
    fn wants_key_up(&self, _key: &KeyEvent) -> bool {
        false
    }
    fn context(&mut self, id: usize) -> Context;
    fn take_commit(&mut self, id: usize) -> Option<String>;
    fn select(&mut self, id: usize, index: usize) -> bool;
}

// Wait on the existing STA handoff, not on a second session registry or a
// Tokio runtime. The executable awaits those same futures directly instead.
impl WindowsBackend for TsfRimeAdapter {
    fn open(&mut self) -> Option<usize> {
        block_on(self.open_async())
    }

    fn close(&mut self, id: usize) {
        block_on(self.close_async(id));
    }

    fn key(&mut self, id: usize, key: &KeyEvent) -> bool {
        block_on(self.key_async(id, key))
    }

    fn wants_key_up(&self, key: &KeyEvent) -> bool {
        // TestKeyUp can end a repeat even when it returns false and the
        // composition is already empty. Do not opt shortcuts or releases in.
        key.keycode == xkeysym::key::BackSpace && key.modifier == 0
    }

    fn context(&mut self, id: usize) -> Context {
        block_on(self.context_async(id))
    }

    fn take_commit(&mut self, id: usize) -> Option<String> {
        block_on(self.take_commit_async(id))
    }

    fn select(&mut self, id: usize, index: usize) -> bool {
        block_on(self.select_async(id, index))
    }
}
