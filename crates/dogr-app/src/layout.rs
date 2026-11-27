//! The three columns of the main window (machines, spaces, terminal) and how they share the window's width.
//!
//! The shares and limits are the iPad app's landscape layout (`herdogr-app.md`): machines 16 % of the width but 150-220
//! points, spaces 22 % but 190-300 points, the terminal gets the rest. On a narrow window the two side columns may take
//! at most 60 % together; when they would take more, machines goes first, then spaces. No GPUI here, so it is unit tested.

/// The share of the window's width the machines column asks for.
pub const MACHINES_SHARE: f32 = 0.16;
/// The limits of the machines column, in logical pixels.
pub const MACHINES_RANGE: (f32, f32) = (150.0, 220.0);
/// The share of the window's width the spaces column asks for.
pub const SPACES_SHARE: f32 = 0.22;
/// The limits of the spaces column, in logical pixels.
pub const SPACES_RANGE: (f32, f32) = (190.0, 300.0);
/// The most of the window's width the two side columns may take together.
pub const SIDE_LIMIT: f32 = 0.6;

/// Which columns show and how wide the side columns start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Columns {
    /// The machines column's width, or `None` when the window is too narrow for it.
    pub machines: Option<f32>,
    /// The spaces column's width, or `None` when the window is too narrow for it.
    pub spaces: Option<f32>,
    /// What is left for the terminal.
    pub terminal: f32,
}

/// Decides the columns for a window width.
///
/// # Parameters
/// - `width`: the window's width in logical pixels.
///
/// # Returns
/// The columns that show, with their starting widths (the user may drag the dividers afterwards).
/// TEST:layout::tests
pub fn columns(width: f32) -> Columns {
    let machines = (width * MACHINES_SHARE).clamp(MACHINES_RANGE.0, MACHINES_RANGE.1);
    let spaces = (width * SPACES_SHARE).clamp(SPACES_RANGE.0, SPACES_RANGE.1);
    let limit = width * SIDE_LIMIT;
    // Machines goes first, then spaces: the list of spaces is what leads to a terminal.
    let (machines, spaces) = if machines + spaces <= limit {
        (Some(machines), Some(spaces))
    } else if spaces <= limit {
        (None, Some(spaces))
    } else {
        (None, None)
    };
    let side = machines.unwrap_or(0.0) + spaces.unwrap_or(0.0);
    Columns {
        machines,
        spaces,
        terminal: width - side,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_window_caps_both_side_columns() {
        let c = columns(1536.0);
        assert_eq!((c.machines, c.spaces), (Some(220.0), Some(300.0)));
        assert_eq!(c.terminal, 1016.0);
    }

    #[test]
    fn a_middle_window_uses_the_shares() {
        // 16 % of 1000 is 160 and 22 % is 220: both inside their limits, and 380 is under 60 % of 1000.
        let c = columns(1000.0);
        assert_eq!((c.machines, c.spaces), (Some(160.0), Some(220.0)));
        assert_eq!(c.terminal, 620.0);
    }

    #[test]
    fn a_small_window_raises_to_the_lower_limits() {
        let c = columns(700.0);
        assert_eq!((c.machines, c.spaces), (Some(150.0), Some(190.0)));
    }

    #[test]
    fn machines_goes_first_then_spaces() {
        // 150 + 190 is more than 60 % of 500, but 190 alone fits.
        let c = columns(500.0);
        assert_eq!((c.machines, c.spaces), (None, Some(190.0)));
        assert_eq!(c.terminal, 310.0);
        // 190 is more than 60 % of 300.
        let c = columns(300.0);
        assert_eq!((c.machines, c.spaces), (None, None));
        assert_eq!(c.terminal, 300.0);
    }

    #[test]
    fn the_three_widths_always_add_up() {
        for width in (200..2400).step_by(37) {
            let w = width as f32;
            let c = columns(w);
            let sum = c.machines.unwrap_or(0.0) + c.spaces.unwrap_or(0.0) + c.terminal;
            assert!((sum - w).abs() < 0.01, "{w}: {c:?}");
        }
    }
}
