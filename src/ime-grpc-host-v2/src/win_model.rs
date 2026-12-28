//! Owned Windows input and snapshots. No RPC, COM or borrowed storage.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyEvent {
    pub keycode: u32,
    pub modifier: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidate {
    pub text: String,
    pub comment: String,
    pub quality: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Menu {
    pub candidates: Vec<Candidate>,
    pub page_size: i32,
    pub page_no: i32,
    pub is_last_page: bool,
    pub highlighted_candidate_index: i32,
    pub num_candidates: i32,
    pub select_keys: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Composition {
    pub length: i32,
    pub cursor_pos: i32,
    pub sel_start: i32,
    pub sel_end: i32,
    pub preedit: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Context {
    pub composition: Option<Composition>,
    pub menu: Option<Menu>,
    pub commit_text_preview: String,
}
