//! What the find page of the search panel says about a terminal's search.
//!
//! The search itself runs in the terminal view (`dogr_term::view::TerminalView::find_set` and the others, on
//! libghostty's search); the find page shows one short line about it: nothing typed yet, still counting, no match,
//! which match of how many. This module holds that decision as plain data with no window, so the words can be tested.
use dogr_term::vt::SearchProgress;

/// The line the find page shows at the right of its text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindLabel {
    /// Nothing is typed, so there is nothing to say.
    Empty,
    /// The search has not finished; the number is how many matches are known so far (0 = none yet).
    Searching(usize),
    /// The search finished and found nothing.
    NoMatch,
    /// The search finished and one match is selected: its place (counted from 1, newest first) and the total.
    Of(usize, usize),
    /// The search finished, there are matches and none is selected yet: the total.
    Matches(usize),
}

/// The line for the state of a search.
///
/// # Parameters
/// - `typed`: whether the text field holds anything.
/// - `progress`: how far the view's search is.
///
/// # Returns
/// The line to show.
// TEST:find::tests[the_label_follows_the_search]
pub fn label(typed: bool, progress: SearchProgress) -> FindLabel {
    if !typed {
        FindLabel::Empty
    } else if !progress.complete {
        FindLabel::Searching(progress.total)
    } else if progress.total == 0 {
        FindLabel::NoMatch
    } else if let Some(index) = progress.selected {
        FindLabel::Of(index + 1, progress.total)
    } else {
        FindLabel::Matches(progress.total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A search state for a test.
    fn progress(total: usize, selected: Option<usize>, complete: bool) -> SearchProgress {
        SearchProgress {
            total,
            selected,
            complete,
        }
    }

    /// Each state of a search has its own line, and nothing typed says nothing whatever the view reports.
    #[test]
    fn the_label_follows_the_search() {
        assert_eq!(label(false, progress(4, Some(1), true)), FindLabel::Empty);
        assert_eq!(
            label(true, progress(0, None, false)),
            FindLabel::Searching(0)
        );
        assert_eq!(
            label(true, progress(7, None, false)),
            FindLabel::Searching(7)
        );
        assert_eq!(label(true, progress(0, None, true)), FindLabel::NoMatch);
        assert_eq!(label(true, progress(5, Some(0), true)), FindLabel::Of(1, 5));
        assert_eq!(label(true, progress(5, Some(4), true)), FindLabel::Of(5, 5));
        assert_eq!(label(true, progress(3, None, true)), FindLabel::Matches(3));
    }
}
