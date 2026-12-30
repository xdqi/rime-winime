//! Unmodified Menu, Candidate and page policy extracted from the Windows
//! host's win_model.rs and win_tsf/tsf_candidates.rs at 709ed4a (LICENSE-host).
use xkeysym::key;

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

// Do not remove arbitrary whitespace. Some TIPs append one ASCII layout
// space to every display label, including symbols and abbreviated labels.
pub(super) fn remove_display_padding(labels: &mut [Candidate]) {
    if labels.iter().all(|c| {
        c.text
            .strip_suffix(' ')
            .is_some_and(|t| !t.is_empty() && !t.ends_with(' '))
    }) {
        for c in labels {
            c.text.pop();
        }
    }
}

// A one-page table can just be a viewport (Sogou). Only use a complete,
// strictly increasing multi-page table as proof of page boundaries.
pub(super) fn page_bounds(starts: &[u32], current: u32, count: u32) -> Option<(u32, u32)> {
    if starts.len() <= 1 {
        return Some((0, count));
    }
    if starts[0] != 0 || *starts.last()? >= count || !starts.windows(2).all(|p| p[0] < p[1]) {
        return None;
    }
    let current = current as usize;
    let start = *starts.get(current)?;
    Some((start, starts.get(current + 1).copied().unwrap_or(count)))
}

/// Sogou publishes only the visible page and always reports GetCurrentPage=0.
/// Count observed changes once on key down, never on releases or context reads.
#[derive(Default)]
pub(super) struct PageState {
    number: i32,
    last: Option<i32>,
    capacity: i32,
}

impl PageState {
    pub fn observe(&mut self, code: u32, before: &Menu, after: &Menu) {
        let step = match code {
            key::Next | key::equal | key::Right | key::Down => 1,
            key::Prior | key::minus | key::Left | key::Up => -1,
            _ => return,
        };
        self.capacity = self.capacity.max(before.page_size).max(after.page_size);
        if before.page_no != 0 || after.page_no != 0 {
            self.number = after.page_no;
            self.last = after.is_last_page.then_some(after.page_no);
        } else if before.candidates != after.candidates {
            self.number = self.number.saturating_add(step).max(0);
            if step > 0 && after.num_candidates < self.capacity {
                self.last = Some(self.number);
            } else if self.last.is_some_and(|n| self.number > n) {
                self.last = None;
            }
        } else if matches!(code, key::Next | key::equal) {
            self.last = Some(self.number);
        }
    }

    pub fn apply(&self, menu: &mut Menu) {
        menu.page_size = menu.page_size.max(self.capacity);
        if menu.page_no == 0 {
            menu.page_no = self.number;
            menu.is_last_page |= self.last == Some(self.number);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(labels: &[&str]) -> Menu {
        let size = labels.len() as i32;
        Menu {
            page_size: size,
            num_candidates: size,
            candidates: labels
                .iter()
                .map(|s| Candidate {
                    text: (*s).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn full_list_offsets_are_not_local_selection_indices() {
        assert_eq!(page_bounds(&[0, 5, 10], 1, 13), Some((5, 10)));
        assert_eq!(page_bounds(&[0, 5, 10], 2, 13), Some((10, 13)));
        assert_eq!(page_bounds(&[0, 5, 10], 3, 13), None);
        assert_eq!(page_bounds(&[0, 4, 4], 1, 5), None);
        assert_eq!(page_bounds(&[0, 9], 0, 5), None);
        assert_eq!(page_bounds(&[0], 0, 5), Some((0, 5)));
    }

    #[test]
    fn only_uniform_single_display_padding_is_removed() {
        let mut page = menu(&["你 ", "👋 ", "a b "]);
        remove_display_padding(&mut page.candidates);
        assert_eq!(page, menu(&["你", "👋", "a b"]));
        for labels in [[" ", "ab "], ["ab ", "c"], ["a  ", "b "]] {
            let mut page = menu(&labels);
            remove_display_padding(&mut page.candidates);
            assert_eq!(page, menu(&labels));
        }
    }

    #[test]
    fn page_observation_distinguishes_arrow_from_failed_forward_navigation() {
        let mut pages = PageState::default();
        let first = menu(&["a", "b"]);
        let second = menu(&["c", "d"]);
        pages.observe(key::Right, &first, &first);
        let mut result = first.clone();
        pages.apply(&mut result);
        assert_eq!(result, first);
        pages.observe(key::equal, &first, &second);
        pages.observe(key::Next, &second, &second);
        let mut result = second.clone();
        pages.apply(&mut result);
        pages.apply(&mut result);
        assert_eq!(result.page_no, 1);
        assert!(result.is_last_page);
        pages.observe(key::minus, &second, &first);
        let mut result = first.clone();
        pages.apply(&mut result);
        assert_eq!(result, first);
        pages.observe(key::Next, &first, &second);
        let mut last = menu(&["e"]);
        pages.observe(key::Next, &second, &last);
        pages.apply(&mut last);
        assert_eq!(
            (last.page_no, last.page_size, last.num_candidates),
            (2, 2, 1)
        );
        assert!(last.is_last_page);
    }
}
