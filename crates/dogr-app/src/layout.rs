//! The three columns of the main window (machines, spaces, terminal) and how they share the window's width.
//!
//! The two side columns start at their lower limit (machines 150 points, spaces 190: the iPad app's landscape
//! widths). The person drags the dividers to make them wider, up to the upper limit, and may fold them away: machines
//! first, then spaces (the one that leads to a terminal stays longest). A square button in a bottom
//! corner of a divider (drawn over the columns, it takes no width) folds a column, one in the corner of the next column
//! brings it back. The two side columns may take at most 60 % of the window together, so the terminal keeps the rest;
//! on a narrow window the columns shrink toward their lower limits and, when even those do not fit, machines is left
//! out first, then spaces. All the numbers are for an interface scale of 100 %; at another scale (the settings page)
//! every limit and the starting widths are multiplied by it, so a larger text does not squeeze its column. The one
//! exception is the lower limit of the machines column, which never goes below its 100 % value ([`MACHINES_RANGE`]):
//! the window buttons at its top are the system's and do not shrink with the text, so a smaller text would leave no
//! room for the app's name and the settings gear beside them. No GPUI here, so it is unit tested.
// TEST:layout::tests
use serde::{Deserialize, Serialize};

/// The limits of the machines column at a scale of 100 %, in logical pixels: the lower one is also its starting width.
pub const MACHINES_RANGE: (f32, f32) = (150.0, 300.0);
/// The limits of the spaces column at a scale of 100 %, in logical pixels: the lower one is also its starting width.
pub const SPACES_RANGE: (f32, f32) = (190.0, 420.0);
/// The most of the room the two side columns may take together.
pub const SIDE_LIMIT: f32 = 0.6;

/// Which side columns the person folded away. Spaces can only be folded after machines, so there are three states.
/// The state is kept in the settings file (`foldedColumns`: `"none"` is left out, `"machines"`, `"both"`), so the next
/// start opens the window as it was left.
// TEST:settings::tests[the_folded_columns_are_saved_and_a_file_without_them_has_none]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Folded {
    /// Nothing is folded.
    #[default]
    None,
    /// Machines is folded.
    Machines,
    /// Machines and spaces are both folded.
    Both,
}

impl Folded {
    /// Whether nothing is folded (the settings file leaves the key out then).
    pub fn is_none(&self) -> bool {
        *self == Folded::None
    }

    /// The state after the next column is folded (machines first, then spaces).
    ///
    /// # Returns
    /// The new state; folding when everything is folded changes nothing.
    pub fn fold(self) -> Folded {
        match self {
            Folded::None => Folded::Machines,
            Folded::Machines | Folded::Both => Folded::Both,
        }
    }

    /// The state after the last folded column is shown again (spaces first, then machines).
    ///
    /// # Returns
    /// The new state; showing when nothing is folded changes nothing.
    pub fn unfold(self) -> Folded {
        match self {
            Folded::Both => Folded::Machines,
            Folded::Machines | Folded::None => Folded::None,
        }
    }
}

/// The widths the person wants for the side columns (set by dragging a divider), and the interface scale they are
/// measured at: the limits above are for a scale of 1.0, and a larger interface text needs wider columns, so every
/// limit is multiplied by the scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wanted {
    /// The machines column's width.
    pub machines: f32,
    /// The spaces column's width.
    pub spaces: f32,
    /// The interface scale (1.0 is 100 %) the limits follow.
    pub scale: f32,
}

impl Default for Wanted {
    /// The starting widths: the lower limits, at the scale 1.0.
    fn default() -> Self {
        Wanted::at(1.0)
    }
}

impl Wanted {
    /// The starting widths at a scale: the lower limits of that scale.
    ///
    /// # Parameters
    /// - `scale`: the interface scale (1.0 is 100 %).
    // TEST:layout::tests[the_limits_follow_the_interface_scale]
    pub fn at(scale: f32) -> Wanted {
        let at_scale = Wanted {
            machines: 0.0,
            spaces: 0.0,
            scale,
        };
        Wanted {
            machines: at_scale.machines_range().0,
            spaces: at_scale.spaces_range().0,
            scale,
        }
    }

    /// The same wishes after the interface scale changed: the widths grow or shrink with it, so a column keeps its
    /// share of the text it holds.
    ///
    /// # Parameters
    /// - `scale`: the new interface scale.
    ///
    /// # Returns
    /// The wishes measured at the new scale.
    // TEST:layout::tests[the_limits_follow_the_interface_scale]
    pub fn rescaled(self, scale: f32) -> Wanted {
        let factor = scale / self.scale;
        Wanted {
            machines: self.machines * factor,
            spaces: self.spaces * factor,
            scale,
        }
    }

    /// The limits of the machines column at this scale. The lower one stays at its 100 % value on a smaller scale (see
    /// the module description: the window buttons at its top do not shrink), the upper one follows the scale but never
    /// falls below the lower one.
    // TEST:layout::tests[a_smaller_scale_keeps_the_room_of_the_window_buttons]
    fn machines_range(&self) -> (f32, f32) {
        let lower = MACHINES_RANGE.0 * self.scale.max(1.0);
        (lower, (MACHINES_RANGE.1 * self.scale).max(lower))
    }

    /// The limits of the spaces column at this scale.
    fn spaces_range(&self) -> (f32, f32) {
        (SPACES_RANGE.0 * self.scale, SPACES_RANGE.1 * self.scale)
    }
}

/// Which divider the pointer carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Divider {
    /// The one between machines and spaces: it changes the machines column.
    Machines,
    /// The one between spaces and the terminal: it changes the spaces column.
    Spaces,
}

/// Which columns show and how wide they are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Columns {
    /// The machines column's width, or `None` when it is folded or the window is too narrow for it.
    pub machines: Option<f32>,
    /// The spaces column's width, or `None` when it is folded or the window is too narrow for it.
    pub spaces: Option<f32>,
    /// What is left for the terminal.
    pub terminal: f32,
}

/// The side of the square, in the bottom-left corner of the terminal column, in which the pointer makes the button that
/// brings a folded column back show. It is only a little larger than the button with its gap, so the button does not
/// appear whenever the pointer is somewhere over a terminal.
pub const CORNER_ZONE: f32 = 72.0;

/// A place of the window in which the pointer makes a fold or show button appear (the buttons sit in the bottom corners
/// of the columns and show only while the pointer is in the area they belong to).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// The machines column.
    Machines,
    /// The spaces column.
    Spaces,
    /// The bottom-left corner of the terminal column ([`CORNER_ZONE`] square).
    TerminalCorner,
}

/// Says which zone a point of the window belongs to.
///
/// # Parameters
/// - `columns`: which columns show and how wide, from [`columns`].
/// - `x`: the point's distance from the window's left edge, in logical pixels.
/// - `y`: the point's distance from the window's top edge.
/// - `height`: the window's height.
///
/// # Returns
/// The machines or spaces column when the point lies in it (wherever in its height), the corner of the terminal column
/// when the point is in that corner, otherwise `None` (also for a point outside the window).
// TEST:layout::tests[a_point_belongs_to_the_column_it_lies_in_and_the_terminal_only_in_its_corner]
pub fn zone_at(columns: &Columns, x: f32, y: f32, height: f32) -> Option<Zone> {
    if x < 0.0 || y < 0.0 || y > height {
        return None;
    }
    let first = columns.machines.unwrap_or(0.0);
    let second = first + columns.spaces.unwrap_or(0.0);
    if columns.machines.is_some() && x < first {
        Some(Zone::Machines)
    } else if columns.spaces.is_some() && x < second {
        Some(Zone::Spaces)
    } else if x < second + CORNER_ZONE && y >= height - CORNER_ZONE {
        Some(Zone::TerminalCorner)
    } else {
        None
    }
}

/// The column at the window's left edge: the first one that is drawn. On macOS the window buttons sit over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum First {
    /// The machines column is drawn.
    Machines,
    /// Machines is folded away (or has no room); spaces is drawn.
    Spaces,
    /// Only the terminal is drawn.
    Terminal,
}

impl Columns {
    /// The column at the window's left edge.
    // TEST:layout::tests[the_first_column_is_the_leftmost_one_that_is_drawn]
    pub fn first(&self) -> First {
        if self.machines.is_some() {
            First::Machines
        } else if self.spaces.is_some() {
            First::Spaces
        } else {
            First::Terminal
        }
    }
}

/// Decides the columns for a window width.
///
/// # Parameters
/// - `width`: the window's width in logical pixels.
/// - `wanted`: the widths the person dragged the side columns to.
/// - `folded`: which side columns the person folded away.
///
/// # Returns
/// The columns that show, with their widths: the wanted widths kept inside the limits, shrunk (spaces first) when the
/// window is too small for them, and left out (machines first) when even the lower limits do not fit.
/// TEST:layout::tests
pub fn columns(width: f32, wanted: Wanted, folded: Folded) -> Columns {
    let (mr, sr) = (wanted.machines_range(), wanted.spaces_range());
    let limit = width.max(0.0) * SIDE_LIMIT;
    let want_m = (folded == Folded::None).then(|| clamp_to(wanted.machines, mr));
    let want_s = (folded != Folded::Both).then(|| clamp_to(wanted.spaces, sr));
    let (machines, spaces) = match (want_m, want_s) {
        (Some(m), Some(s)) if m + s <= limit => (Some(m), Some(s)),
        (Some(m), Some(s)) if mr.0 + sr.0 <= limit => {
            // Too wide for the window but the lower limits fit: spaces gives up its extra first, then machines.
            let mut excess = m + s - limit;
            let give_s = excess.min(s - sr.0);
            excess -= give_s;
            let give_m = excess.min(m - mr.0);
            (Some(m - give_m), Some(s - give_s))
        }
        // Machines goes first: the list of spaces is what leads to a terminal.
        (Some(_), Some(s)) | (None, Some(s)) if sr.0 <= limit => (None, Some(s.min(limit))),
        _ => (None, None),
    };
    let side = machines.unwrap_or(0.0) + spaces.unwrap_or(0.0);
    Columns {
        machines,
        spaces,
        terminal: width - side,
    }
}

/// Where a column's width ends up after a divider is dragged.
///
/// # Parameters
/// - `width`: the window's width in logical pixels.
/// - `wanted`: the widths before the drag.
/// - `folded`: which side columns are folded.
/// - `divider`: the divider the pointer carries.
/// - `pointer_x`: the pointer's distance from the window's left edge.
///
/// # Returns
/// The new wanted widths: the carried column follows the pointer inside its limits and the room the terminal needs; the
/// other column keeps the width it is drawn at now. A divider that is not on screen changes nothing.
/// TEST:layout::tests
pub fn dragged(
    width: f32,
    wanted: Wanted,
    folded: Folded,
    divider: Divider,
    pointer_x: f32,
) -> Wanted {
    let now = columns(width, wanted, folded);
    let (mr, sr) = (wanted.machines_range(), wanted.spaces_range());
    let limit = width.max(0.0) * SIDE_LIMIT;
    let (m, s) = (now.machines, now.spaces);
    let shown = Wanted {
        machines: m.unwrap_or(wanted.machines),
        spaces: s.unwrap_or(wanted.spaces),
        scale: wanted.scale,
    };
    match divider {
        Divider::Machines => {
            let Some(s) = s.filter(|_| m.is_some()) else {
                return wanted;
            };
            let top = mr.1.min(limit - s);
            Wanted {
                machines: pointer_x.min(top).max(mr.0),
                spaces: s,
                scale: wanted.scale,
            }
        }
        Divider::Spaces => {
            if s.is_none() {
                return wanted;
            }
            let others = m.unwrap_or(0.0);
            let top = sr.1.min(limit - others);
            Wanted {
                machines: shown.machines,
                spaces: (pointer_x - others).min(top).max(sr.0),
                scale: wanted.scale,
            }
        }
    }
}

/// Keeps `value` inside `range`.
///
/// # Parameters
/// - `value`: the width.
/// - `range`: the lower and upper limit.
///
/// # Returns
/// The width inside the limits.
fn clamp_to(value: f32, range: (f32, f32)) -> f32 {
    value.min(range.1).max(range.0)
}

/// The text size of the two stacked count lines in the spaces header, in logical pixels at a scale of 100 %.
pub const COUNT_TEXT: f32 = 10.0;

/// Whether the two count lines of the spaces header ("Spaces 3" over "Panes 7") fit next to the header's controls;
/// when they do not, the header says them in letters ("S3\u{b7}P7") instead, as the phone's header does.
///
/// The width of a line is an estimate (a Latin character is about 0.55 of the text size, a Cyrillic one 0.6, a wide
/// one such as a Chinese character a whole size): there is no measuring before the line is drawn, and a wrong guess
/// only costs a cut word, which the hover hint shows in full.
///
/// # Parameters
/// - `column`: the spaces column's width, in logical pixels.
/// - `scale`: the interface scale (1.0 = 100 %).
/// - `switches`: how many small switches the header holds (two or three), besides the plus.
/// - `lines`: the two lines of text.
///
/// # Returns
/// `true` when the lines are estimated to fit.
// TEST:layout::tests[the_count_lines_give_way_to_letters_when_the_header_is_packed]
pub fn counts_fit(column: f32, scale: f32, switches: usize, lines: [&str; 2]) -> bool {
    // Padding of the bar (2 x 12), the gaps between its parts, the switches (20 each) and the plus (22 + its gap).
    let taken = (24.0 + 16.0 + switches as f32 * 20.0 + 26.0) * scale;
    let em = |c: char| match c {
        c if c.is_ascii() => 0.55,
        // From the CJK blocks upwards the characters are as wide as they are tall.
        c if c >= '\u{2e80}' => 1.0,
        _ => 0.6,
    };
    let widest = lines
        .iter()
        .map(|l| l.chars().map(em).sum::<f32>())
        .fold(0.0, f32::max);
    widest * COUNT_TEXT * scale <= column - taken
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Wanted {
        Wanted::default()
    }

    /// Whether two widths are the same up to the rounding of a share of the window.
    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn a_point_belongs_to_the_column_it_lies_in_and_the_terminal_only_in_its_corner() {
        let all = columns(1400.0, start(), Folded::None);
        let (m, s) = (all.machines.unwrap(), all.spaces.unwrap());
        let height = 800.0;
        // A side column is hit anywhere in its height.
        assert_eq!(zone_at(&all, 10.0, 5.0, height), Some(Zone::Machines));
        assert_eq!(zone_at(&all, m - 1.0, 400.0, height), Some(Zone::Machines));
        assert_eq!(zone_at(&all, m + 1.0, 400.0, height), Some(Zone::Spaces));
        assert_eq!(
            zone_at(&all, m + s - 1.0, 790.0, height),
            Some(Zone::Spaces)
        );
        // The terminal column answers only in its bottom-left corner.
        assert_eq!(zone_at(&all, m + s + 1.0, 400.0, height), None);
        assert_eq!(
            zone_at(&all, m + s + 10.0, height - 10.0, height),
            Some(Zone::TerminalCorner)
        );
        assert_eq!(
            zone_at(&all, m + s + CORNER_ZONE + 1.0, height - 10.0, height),
            None
        );
        // Outside the window nothing answers.
        assert_eq!(zone_at(&all, -1.0, 10.0, height), None);
        assert_eq!(zone_at(&all, 10.0, height + 1.0, height), None);
        // A folded column is not there to hit: the next one starts at the window's edge.
        let folded = columns(1400.0, start(), Folded::Machines);
        assert_eq!(zone_at(&folded, 5.0, 400.0, height), Some(Zone::Spaces));
        let both = columns(1400.0, start(), Folded::Both);
        assert_eq!(zone_at(&both, 5.0, 400.0, height), None);
        assert_eq!(
            zone_at(&both, 5.0, height - 5.0, height),
            Some(Zone::TerminalCorner)
        );
    }

    #[test]
    fn the_first_column_is_the_leftmost_one_that_is_drawn() {
        let wide = columns(1400.0, start(), Folded::None);
        assert_eq!(wide.first(), First::Machines);
        assert_eq!(
            columns(1400.0, start(), Folded::Machines).first(),
            First::Spaces
        );
        assert_eq!(
            columns(1400.0, start(), Folded::Both).first(),
            First::Terminal
        );
        // A window too narrow for any side column leaves the terminal alone.
        assert_eq!(
            columns(300.0, start(), Folded::None).first(),
            First::Terminal
        );
    }

    #[test]
    fn the_side_columns_start_at_their_lower_limits() {
        let c = columns(1536.0, start(), Folded::None);
        assert_eq!((c.machines, c.spaces), (Some(150.0), Some(190.0)));
        assert_eq!(c.terminal, 1196.0);
    }

    #[test]
    fn wanted_widths_stay_inside_their_limits() {
        let wide = Wanted {
            machines: 900.0,
            spaces: 900.0,
            scale: 1.0,
        };
        let c = columns(2400.0, wide, Folded::None);
        assert_eq!((c.machines, c.spaces), (Some(300.0), Some(420.0)));
        let thin = Wanted {
            machines: 10.0,
            spaces: 10.0,
            scale: 1.0,
        };
        let c = columns(2400.0, thin, Folded::None);
        assert_eq!((c.machines, c.spaces), (Some(150.0), Some(190.0)));
    }

    #[test]
    fn a_small_window_takes_the_extra_from_spaces_first() {
        // 60 % of 800 is 480: 300 + 420 does not fit, spaces gives up 240 down to its lower limit of 190.
        let wide = Wanted {
            machines: 300.0,
            spaces: 420.0,
            scale: 1.0,
        };
        let c = columns(800.0, wide, Folded::None);
        assert!(
            near(c.machines.unwrap(), 290.0) && near(c.spaces.unwrap(), 190.0),
            "{c:?}"
        );
        // 60 % of 700 is 420: both lower limits (340) fit, spaces gives up to 190 then machines 70 less.
        let c = columns(700.0, wide, Folded::None);
        assert!(
            near(c.machines.unwrap(), 230.0) && near(c.spaces.unwrap(), 190.0),
            "{c:?}"
        );
    }

    #[test]
    fn machines_goes_first_then_spaces() {
        // 150 + 190 is more than 60 % of 500, but 190 alone fits.
        let c = columns(500.0, start(), Folded::None);
        assert_eq!((c.machines, c.spaces), (None, Some(190.0)));
        assert_eq!(c.terminal, 310.0);
        // 190 is more than 60 % of 300.
        let c = columns(300.0, start(), Folded::None);
        assert_eq!((c.machines, c.spaces), (None, None));
        assert_eq!(c.terminal, 300.0);
    }

    #[test]
    fn a_fold_frees_the_room() {
        let c = columns(1000.0, start(), Folded::Machines);
        assert_eq!((c.machines, c.spaces), (None, Some(190.0)));
        assert_eq!(c.terminal, 1000.0 - 190.0);
        let c = columns(1000.0, start(), Folded::Both);
        assert_eq!((c.machines, c.spaces), (None, None));
        assert_eq!(c.terminal, 1000.0);
    }

    #[test]
    fn folding_goes_machines_then_spaces_and_showing_goes_back() {
        assert_eq!(Folded::None.fold(), Folded::Machines);
        assert_eq!(Folded::Machines.fold(), Folded::Both);
        assert_eq!(Folded::Both.fold(), Folded::Both);
        assert_eq!(Folded::Both.unfold(), Folded::Machines);
        assert_eq!(Folded::Machines.unfold(), Folded::None);
        assert_eq!(Folded::None.unfold(), Folded::None);
    }

    #[test]
    fn a_divider_follows_the_pointer_inside_the_limits() {
        // The machines divider is at the right edge of machines: the pointer's x is the new width.
        let w = dragged(1536.0, start(), Folded::None, Divider::Machines, 240.0);
        assert_eq!((w.machines, w.spaces), (240.0, 190.0));
        let w = dragged(1536.0, start(), Folded::None, Divider::Machines, 20.0);
        assert_eq!(w.machines, 150.0);
        let w = dragged(1536.0, start(), Folded::None, Divider::Machines, 900.0);
        assert_eq!(w.machines, 300.0);
        // The spaces divider is machines + spaces from the left edge.
        let w = dragged(
            1536.0,
            start(),
            Folded::None,
            Divider::Spaces,
            150.0 + 260.0,
        );
        assert_eq!((w.machines, w.spaces), (150.0, 260.0));
        let w = dragged(1536.0, start(), Folded::None, Divider::Spaces, 1400.0);
        assert_eq!(w.spaces, 420.0);
    }

    #[test]
    fn a_divider_never_leaves_less_than_forty_percent_to_the_terminal() {
        // 60 % of 800 is 480: machines 300 leaves 180 for spaces, below its lower limit, so spaces keeps 190.
        let w = dragged(800.0, start(), Folded::None, Divider::Machines, 500.0);
        assert!(near(w.machines, 290.0) && near(w.spaces, 190.0), "{w:?}");
        let w = dragged(800.0, start(), Folded::None, Divider::Spaces, 700.0);
        assert!(near(w.machines, 150.0) && near(w.spaces, 330.0), "{w:?}");
    }

    #[test]
    fn the_spaces_divider_is_at_the_edge_when_machines_is_folded() {
        // No machines: the divider is at the spaces column's own width.
        let w = dragged(1536.0, start(), Folded::Machines, Divider::Spaces, 300.0);
        assert_eq!(w.spaces, 300.0);
        // A divider that is not drawn changes nothing.
        let before = start();
        assert_eq!(
            dragged(1536.0, before, Folded::Machines, Divider::Machines, 400.0),
            before
        );
        assert_eq!(
            dragged(1536.0, before, Folded::Both, Divider::Spaces, 400.0),
            before
        );
    }

    #[test]
    fn a_smaller_scale_keeps_the_room_of_the_window_buttons() {
        // At 80 % machines still starts at 150 (the window buttons do not shrink), spaces follows the scale.
        let small = Wanted::at(0.8);
        let c = columns(2400.0, small, Folded::None);
        assert!(
            near(c.machines.unwrap(), 150.0) && near(c.spaces.unwrap(), 152.0),
            "{c:?}"
        );
        // A divider cannot take machines below 150 at 80 %, and its upper limit still follows the scale.
        let w = dragged(2400.0, small, Folded::None, Divider::Machines, 20.0);
        assert!(near(w.machines, 150.0), "{w:?}");
        let w = dragged(2400.0, small, Folded::None, Divider::Machines, 1500.0);
        assert!(near(w.machines, 240.0), "{w:?}");
    }

    #[test]
    fn the_limits_follow_the_interface_scale() {
        // At 140 % the columns start at 1.4 times their lower limits and may grow to 1.4 times their upper limits.
        let big = Wanted::at(1.4);
        let c = columns(2400.0, big, Folded::None);
        assert!(
            near(c.machines.unwrap(), 210.0) && near(c.spaces.unwrap(), 266.0),
            "{c:?}"
        );
        let wide = Wanted {
            machines: 900.0,
            spaces: 900.0,
            scale: 1.4,
        };
        let c = columns(3000.0, wide, Folded::None);
        assert!(
            near(c.machines.unwrap(), 420.0) && near(c.spaces.unwrap(), 588.0),
            "{c:?}"
        );
        // A divider cannot go below the scaled lower limit.
        let w = dragged(2400.0, big, Folded::None, Divider::Machines, 20.0);
        assert!(near(w.machines, 210.0), "{w:?}");
        // A change of scale carries the widths along: a column twice as wide at 100 % is twice as wide at 140 %.
        let kept = Wanted {
            machines: 200.0,
            spaces: 300.0,
            scale: 1.0,
        }
        .rescaled(1.4);
        assert!(
            near(kept.machines, 280.0) && near(kept.spaces, 420.0) && kept.scale == 1.4,
            "{kept:?}"
        );
        // The window that is too narrow for the scaled limits leaves machines out sooner: 210 + 266 > 60 % of 700.
        let c = columns(700.0, big, Folded::None);
        assert_eq!((c.machines, c.spaces), (None, Some(266.0)));
    }

    #[test]
    fn the_widths_always_add_up() {
        let wide = Wanted {
            machines: 300.0,
            spaces: 420.0,
            scale: 1.0,
        };
        for folded in [Folded::None, Folded::Machines, Folded::Both] {
            for width in (200..2400).step_by(37) {
                let w = width as f32;
                let c = columns(w, wide, folded);
                let sum = c.machines.unwrap_or(0.0) + c.spaces.unwrap_or(0.0) + c.terminal;
                assert!((sum - w).abs() < 0.01, "{w} {folded:?}: {c:?}");
                // The terminal keeps at least 40 % of the width.
                assert!(c.terminal >= w * 0.4 - 0.01, "{w} {folded:?}: {c:?}");
            }
        }
    }

    #[test]
    fn the_count_lines_give_way_to_letters_when_the_header_is_packed() {
        // English words fit the spaces column at its lower limit with three switches; the long Russian one does not.
        assert!(counts_fit(190.0, 1.0, 3, ["Spaces 12", "Panes 35"]));
        assert!(!counts_fit(190.0, 1.0, 3, ["Пространства 12", "Панели 35"]));
        // A wider column holds the long words.
        assert!(counts_fit(300.0, 1.0, 3, ["Пространства 12", "Панели 35"]));
        // Chinese characters are wide: the same count of characters takes more room.
        assert!(counts_fit(190.0, 1.0, 3, ["12 个空间", "35 个窗格"]));
        assert!(!counts_fit(170.0, 1.0, 3, ["12 个空间", "35 个窗格"]));
        // A larger text needs its room scaled with it: the column grows with the scale as well, so the answer holds.
        assert!(counts_fit(190.0 * 1.4, 1.4, 3, ["Spaces 12", "Panes 35"]));
        // The urgency order has one switch less, which leaves more room.
        assert!(counts_fit(190.0, 1.0, 2, ["Spaces 123", "Panes 4567"]));
    }
}
