//! UTF-16 anchors for ranges and the independent document selection.
pub(super) type Span = (usize, usize);

// Start sticks to the left and end to the right of an insertion. In particular
// collapsing the TIP's cloned caret must not collapse the composition itself.
pub(super) fn adjusted((a, b): Span, (start, old): Span, new: usize) -> Span {
    let a = if a <= start {
        a
    } else if a < old {
        start
    } else {
        new + (a - old)
    };
    let b = if b < start {
        b
    } else if b <= old {
        new
    } else {
        new + (b - old)
    };
    (a, b)
}

pub(super) fn selection_after(selection: Span, replaced: Span, end: usize) -> Span {
    let (a, b) = selection;
    if selection == replaced || (a == b && (replaced.0..=replaced.1).contains(&a)) {
        (end, end)
    } else {
        adjusted(selection, replaced, end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_does_not_steal_an_independent_caret() {
        assert_eq!(selection_after((4, 4), (0, 1), 2), (5, 5));
        assert_eq!(selection_after((0, 0), (2, 4), 2), (0, 0));
        assert_eq!(selection_after((3, 4), (0, 1), 0), (2, 3));
    }
    #[test]
    fn selected_text_collapses_but_the_range_tracks_insertions() {
        assert_eq!(selection_after((0, 3), (0, 3), 2), (2, 2));
        assert_eq!(selection_after((2, 2), (2, 2), 4), (4, 4));
        assert_eq!(adjusted((2, 2), (2, 2), 4), (2, 4));
    }
}
