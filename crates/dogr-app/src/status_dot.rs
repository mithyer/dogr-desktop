//! The small round status dot of an agent or a pane, and the slow blink that marks work going on right now.
//!
//! Every status is a plain round dot in its colour, and a square one for a commander ([`DotShape`]); an idle agent's dot is a little dimmer ([`IDLE_OPACITY`]) so that it
//! recedes next to the ones that want attention. The dot of an agent that is working is the same solid circle, but it
//! blinks: its opacity swings between full and a quarter and back, as the dot of a working agent does in the iOS app
//! (`StatusDot` with `blinks`, `Blinking` in `app-ios/Herdogr/Sources/Theme.swift`: ease in and out over 0.8 s, back and
//! forth without a break). The colour still comes from the theme; this module only draws a shape and says how bright it is.
//!
//! The blink is drawn from the clock, not from an animation of GPUI: an animation asks for a new frame on every display
//! refresh and, with this app's single large view, that would redraw the whole window 60 times a second. Instead the
//! window's blink timer ([`BLINK_STEP`]) asks for a redraw a few times a second, and only while a working dot was drawn
//! in the last frame ([`take_blink_asked`]).
//!
//! A dot that becomes idle after having been anything else (working, waiting, finished) does not jump to the dim look: it
//! fades to it over [`IDLE_FADE`] ([`DotFades`], used through [`status_dot_fading`]). Every other change is instant. The
//! fade is drawn the same way as the blink: it asks for frames through [`take_blink_asked`] while it runs, and not after.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use dogr_hc::facts::AgentStatus;
use gpui_kit::*;

use crate::agent_dots::Level;

/// The side of a status dot in logical pixels.
pub const DOT_SIDE: f32 = 8.0;

/// The time of one swing, from full to dim (or back), as in the iOS app. A whole blink (full, dim, full) takes twice this.
pub const BLINK_HALF: Duration = Duration::from_millis(800);

/// How dim the dot gets at the bottom of a blink (the iOS app uses 0.25).
pub const BLINK_DIM: f32 = 0.25;

/// How often the window redraws while a working dot is on show. About 12 frames a second is smooth enough for a dot of
/// 8 px and costs a twelfth of what an animation frame loop would.
pub const BLINK_STEP: Duration = Duration::from_millis(80);

/// How strong the dot of an idle agent is drawn (40 %; it was 80 % for a few minutes on 2026-12-02, 60 % until 2026-12-07,
/// when the owner asked for a more transparent grey).
pub const IDLE_OPACITY: f32 = 0.4;

/// How long a dot takes to fade into the idle look when its agent stops being anything but idle (owner, 2026-12-03: 3 s;
/// every other change of a dot is instant).
pub const IDLE_FADE: Duration = Duration::from_secs(3);

/// How many dots [`DotFades`] remembers before it forgets the ones nobody has asked about for a while.
const MAX_REMEMBERED: usize = 1024;

/// How long a dot that nobody asks about stays remembered once [`MAX_REMEMBERED`] is passed.
const FORGET_AFTER: Duration = Duration::from_secs(600);

/// How far the corners of a commander's square dot are rounded, in logical pixels.
const SQUARE_CORNER: f32 = 2.0;

/// The shape of a status dot: it says whose status it is, and the colour and the look say which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DotShape {
    /// A circle: any agent.
    Round,
    /// A square with slightly rounded corners: the commander of a space (owner, 2026-12-26).
    Square,
}

impl DotShape {
    /// The shape of a pane's dot.
    ///
    /// # Parameters
    /// - `commander`: whether the pane is the commander of its space.
    // TEST:status_dot[a_commanders_dot_is_a_square_of_the_same_side]
    pub fn of(commander: bool) -> Self {
        if commander { Self::Square } else { Self::Round }
    }

    /// The radius of the dot's corners in logical pixels.
    // TEST:status_dot[a_commanders_dot_is_a_square_of_the_same_side]
    pub fn corner(self) -> f32 {
        match self {
            Self::Round => DOT_SIDE / 2.0,
            Self::Square => SQUARE_CORNER,
        }
    }
}

/// How a status dot is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DotLook {
    /// A solid dot at full strength (needs a person, finished, failed).
    Still,
    /// A solid dot that blinks (working right now).
    Blinking,
    /// A solid dot at [`IDLE_OPACITY`] (idle or silent).
    Dim,
}

impl DotLook {
    /// The look of a dot that stands for a level (the dots of a machine card and of a folded card).
    ///
    /// # Parameters
    /// - `level`: the level the dot counts.
    ///
    /// # Returns
    /// Working blinks, recent (idle or silent) is dim, the others stay solid.
    ///
    /// TEST:status_dot[a_dot_looks_by_its_level_and_status]
    pub fn of_level(level: Level) -> Self {
        match level {
            Level::Working => Self::Blinking,
            Level::Recent => Self::Dim,
            Level::Ready | Level::Needs => Self::Still,
        }
    }

    /// The look of the dot of one pane row.
    ///
    /// # Parameters
    /// - `status`: what the pane's program is doing.
    /// - `failed`: whether the pane's program failed; a failed one keeps its red solid whatever its status says.
    ///
    /// # Returns
    /// Working blinks, idle or unknown (the same colour as idle) is dim, the others stay solid.
    ///
    /// TEST:status_dot[a_dot_looks_by_its_level_and_status]
    pub fn of_status(status: AgentStatus, failed: bool) -> Self {
        if failed {
            return Self::Still;
        }
        match status {
            AgentStatus::Working => Self::Blinking,
            AgentStatus::Idle | AgentStatus::Unknown => Self::Dim,
            AgentStatus::Blocked | AgentStatus::Done => Self::Still,
        }
    }
}

/// Set by [`status_dot`] whenever it draws a working dot; read and cleared by [`take_blink_asked`].
static BLINK_ASKED: AtomicBool = AtomicBool::new(false);

/// The moment the blink clock started, so that every working dot blinks in step.
static BLINK_START: OnceLock<Instant> = OnceLock::new();

/// How bright a blinking dot is at a given time of the blink clock.
///
/// The curve is the iOS one: it starts at full strength, eases down to [`BLINK_DIM`] over [`BLINK_HALF`], eases back up
/// over the next [`BLINK_HALF`], and repeats. The ease is a smoothstep (slow at both ends), close to the system's
/// ease-in-out.
///
/// # Parameters
/// - `at`: the time since the blink clock started.
///
/// # Returns
/// The opacity to draw, between [`BLINK_DIM`] and 1.
///
/// TEST:status_dot[the_blink_swings_between_full_and_dim, the_blink_repeats_and_never_leaves_its_range]
pub fn blink_opacity(at: Duration) -> f32 {
    let half = BLINK_HALF.as_secs_f32();
    // Where we are in the whole blink, 0 to 2 halves; the second half runs backwards (auto reverse).
    let turn = (at.as_secs_f32() / half) % 2.0;
    let x = if turn <= 1.0 { turn } else { 2.0 - turn };
    let eased = x * x * (3.0 - 2.0 * x);
    1.0 - (1.0 - BLINK_DIM) * eased
}

/// Whether a working dot has been drawn since the last call, and forgets it.
///
/// The window's blink timer calls this every [`BLINK_STEP`]: only when it says yes is a redraw asked for, so a window
/// without a working agent stays idle.
///
/// # Returns
/// `true` when at least one working dot was drawn since the last call.
///
/// TEST:status_dot[a_drawn_working_dot_asks_for_the_next_frame_once]
pub fn take_blink_asked() -> bool {
    BLINK_ASKED.swap(false, Ordering::Relaxed)
}

/// A status dot.
///
/// # Parameters
/// - `colour`: the dot's colour, a theme colour.
/// - `look`: how to draw it: a working dot blinks (see [`blink_opacity`]), an idle one is dimmed, any other stays solid.
/// - `shape`: round, or square for a commander.
///
/// # Returns
/// An element of [`DOT_SIDE`] by [`DOT_SIDE`] that does not shrink.
// TEST:status_dot[a_drawn_working_dot_asks_for_the_next_frame_once, a_dot_looks_by_its_level_and_status]
pub fn status_dot(colour: Hsla, look: DotLook, shape: DotShape) -> Div {
    let base = div()
        .size(px(DOT_SIDE))
        .flex_none()
        .rounded(px(shape.corner()));
    match look {
        DotLook::Blinking => {
            // Say that a frame later than this one is wanted, then take the brightness from the shared clock.
            BLINK_ASKED.store(true, Ordering::Relaxed);
            let at = BLINK_START.get_or_init(Instant::now).elapsed();
            base.bg(colour.opacity(blink_opacity(at)))
        }
        DotLook::Dim => base.bg(colour.opacity(IDLE_OPACITY)),
        DotLook::Still => base.bg(colour),
    }
}

/// What [`DotFades`] remembers about one dot between two frames.
struct Memory {
    /// Whether the last frame drew the dot dim (idle).
    dim: bool,
    /// What the last frame that was not dim showed (the colour with its opacity): the place a fade starts from.
    last: Hsla,
    /// The fade that is running: the colour it started from and the moment it started.
    fade: Option<(Hsla, Instant)>,
    /// The last frame that asked about this dot (so that the dots of panes that are gone can be forgotten).
    touched: Instant,
}

/// The memory that lets a dot fade into the idle look instead of jumping to it.
///
/// A dot is known by a key (the pane's address). The rule: when a dot that was drawn solid or blinking is drawn dim, it
/// starts a fade from what it showed last to the dim look; the fade takes [`IDLE_FADE`] and the colour and the opacity
/// change together in a straight line. A dot that was never asked about is drawn as it is (so a window that opens on
/// idle agents does not fade them in), and every change away from idle is instant and ends a fade that is running.
///
/// The struct is plain data with an explicit clock so that it can be tested without a window.
// TEST:status_dot[a_dot_fades_into_idle_over_three_seconds, other_changes_of_a_dot_are_instant, a_dot_seen_first_as_idle_does_not_fade, a_fade_starts_from_the_blink_the_dot_had, forgotten_dots_are_dropped]
#[derive(Default)]
pub struct DotFades {
    /// What each dot showed last, by key.
    seen: HashMap<String, Memory>,
}

impl DotFades {
    /// Works out how to draw a dot now and remembers it for the next frame.
    ///
    /// # Parameters
    /// - `key`: what the dot stands for (a pane's address); the same dot must always come with the same key.
    /// - `colour`: the dot's own colour for its status, a theme colour.
    /// - `look`: how the dot is meant to look now (solid, blinking, dim).
    /// - `now`: the time of this frame.
    /// - `blink_at`: the time on the shared blink clock (see [`blink_opacity`]).
    ///
    /// # Returns
    /// The colour to fill the dot with (opacity included), and whether the dot moves on its own (it blinks or it is
    /// fading), which means another frame is wanted soon.
    pub fn shown(
        &mut self,
        key: &str,
        colour: Hsla,
        look: DotLook,
        now: Instant,
        blink_at: Duration,
    ) -> (Hsla, bool) {
        // What the dot shows when nothing is fading.
        let target = match look {
            DotLook::Still => colour,
            DotLook::Blinking => colour.opacity(blink_opacity(blink_at)),
            DotLook::Dim => colour.opacity(IDLE_OPACITY),
        };
        let blinks = look == DotLook::Blinking;
        if self.seen.len() > MAX_REMEMBERED {
            self.seen
                .retain(|_, m| now.saturating_duration_since(m.touched) < FORGET_AFTER);
        }
        let Some(memory) = self.seen.get_mut(key) else {
            // First sight: draw it as it is, no fade.
            self.seen.insert(
                key.to_owned(),
                Memory {
                    dim: look == DotLook::Dim,
                    last: target,
                    fade: None,
                    touched: now,
                },
            );
            return (target, blinks);
        };
        memory.touched = now;
        if look != DotLook::Dim {
            // Anything but idle is instant, and it also cuts a fade that was running short.
            memory.dim = false;
            memory.fade = None;
            memory.last = target;
            return (target, blinks);
        }
        if !memory.dim {
            // The step that matters: from not idle to idle starts a fade from what was on show.
            memory.dim = true;
            memory.fade = Some((memory.last, now));
        }
        match memory.fade {
            Some((from, start)) => {
                let progress =
                    now.saturating_duration_since(start).as_secs_f32() / IDLE_FADE.as_secs_f32();
                if progress >= 1.0 {
                    memory.fade = None;
                    (target, false)
                } else {
                    (mix(from, target, progress), true)
                }
            }
            None => (target, false),
        }
    }
}

/// A colour part of the way from one colour to another, in a straight line through red, green, blue and opacity.
///
/// Hue is not mixed (the shortest way round the colour wheel would pass through colours that belong to no status).
///
/// # Parameters
/// - `from`: the colour at `progress` 0.
/// - `to`: the colour at `progress` 1.
/// - `progress`: how far along, clamped to 0 to 1.
///
/// # Returns
/// The mixed colour.
fn mix(from: Hsla, to: Hsla, progress: f32) -> Hsla {
    let (a, b) = (Rgba::from(from), Rgba::from(to));
    let t = progress.clamp(0.0, 1.0);
    let step = |x: f32, y: f32| x + (y - x) * t;
    Hsla::from(Rgba {
        r: step(a.r, b.r),
        g: step(a.g, b.g),
        b: step(a.b, b.b),
        a: step(a.a, b.a),
    })
}

/// The idle look as a plain colour, for a dot that lies over other dots: what [`IDLE_OPACITY`] of the idle colour shows on
/// what is behind it. A dot with transparency would show the dot under it through the overlap (owner, 2026-12-07), a
/// plain light colour does not.
///
/// The theme's panel colours are see-through layers (a card's `raised` is a faint tint over the column's colour), so the
/// background is worked out by laying the surfaces one over the other.
///
/// # Parameters
/// - `colour`: the idle colour of the theme.
/// - `surfaces`: the colours of what the dots lie on, from the bottom one up (the column's colour, then the card's); the
///   bottom one counts as plain. Empty means the idle colour itself.
///
/// # Returns
/// An opaque colour between the background and the idle colour. A theme's idle colour may be see-through itself, and the
/// transparent look multiplies that with [`IDLE_OPACITY`], so the share of the idle colour is the product of the two.
// TEST:status_dot[a_stacked_idle_dot_has_no_transparency]
pub fn idle_on(colour: Hsla, surfaces: &[Hsla]) -> Hsla {
    let opaque = |c: Hsla| Hsla { a: 1.0, ..c };
    if surfaces.is_empty() {
        return opaque(colour);
    }
    mix(backdrop(surfaces), opaque(colour), colour.a * IDLE_OPACITY)
}

/// The plain colour that some layers make together: what the eye sees behind a dot.
///
/// # Parameters
/// - `surfaces`: the layers, bottom one first; the bottom one counts as plain.
///
/// # Returns
/// The plain colour; black when there is no layer.
// TEST:status_dot[a_stacked_idle_dot_has_no_transparency]
pub fn backdrop(surfaces: &[Hsla]) -> Hsla {
    let opaque = |c: Hsla| Hsla { a: 1.0, ..c };
    let Some((bottom, rest)) = surfaces.split_first() else {
        return Hsla::black();
    };
    rest.iter()
        .fold(opaque(*bottom), |below, above| over(*above, below))
}

/// One colour laid over another that is plain.
///
/// # Parameters
/// - `top`: the colour on top, with its own strength.
/// - `bottom`: the colour under it; its strength is taken as full.
///
/// # Returns
/// The plain colour the two make.
fn over(top: Hsla, bottom: Hsla) -> Hsla {
    let (t, b) = (Rgba::from(top), Rgba::from(bottom));
    let keep = 1.0 - t.a;
    Hsla::from(Rgba {
        r: t.r * t.a + b.r * keep,
        g: t.g * t.a + b.g * keep,
        b: t.b * t.a + b.b * keep,
        a: 1.0,
    })
}

/// The fades of the dots on screen. One for the whole process, like the blink clock, because the drawing code only has
/// shared access to the app.
static FADES: LazyLock<Mutex<DotFades>> = LazyLock::new(|| Mutex::new(DotFades::default()));

/// Gives the shared fade memory the state of one dot now (see [`DotFades::shown`]).
fn remember(key: &str, colour: Hsla, look: DotLook) -> (Hsla, bool) {
    let at = BLINK_START.get_or_init(Instant::now).elapsed();
    FADES
        .lock()
        // A panic while drawing must not make every later dot panic too.
        .unwrap_or_else(PoisonError::into_inner)
        .shown(key, colour, look, Instant::now(), at)
}

/// Tells the fade memory what a pane's dot stands for now, without drawing it.
///
/// Call it at every frame for every agent pane. The dot of a pane whose row is not on the screen (a folded card, the cards
/// of another machine) must be known too: a fade starts from what the memory holds, and without this a blue dot clicked on a
/// folded card would open on a row that fades from the yellow it was last drawn with.
///
/// # Parameters
/// - `key`: what the dot stands for, as for [`status_dot_fading`].
/// - `colour`: the dot's own colour for its status, a theme colour.
/// - `look`: how the dot is meant to look now.
// TEST:status_dot[a_dot_noted_while_not_drawn_fades_from_the_noted_colour]
pub fn note_status_dot(key: &str, colour: Hsla, look: DotLook) {
    remember(key, colour, look);
}

/// A status dot of a pane that fades into the idle look instead of jumping to it (see [`DotFades`]).
///
/// # Parameters
/// - `key`: the pane's address (the same dot, drawn in a card and in the urgency list, fades in step).
/// - `colour`: the dot's colour for its status, a theme colour.
/// - `look`: how to draw it: solid, blinking or dim.
/// - `shape`: round, or square for a commander.
///
/// # Returns
/// An element of [`DOT_SIDE`] by [`DOT_SIDE`] that does not shrink. While the dot blinks or fades it asks for the next frame
/// ([`take_blink_asked`]).
// TEST:status_dot[a_dot_fades_into_idle_over_three_seconds]
pub fn status_dot_fading(key: &str, colour: Hsla, look: DotLook, shape: DotShape) -> Div {
    let (shown, moving) = remember(key, colour, look);
    if moving {
        BLINK_ASKED.store(true, Ordering::Relaxed);
    }
    div()
        .size(px(DOT_SIDE))
        .flex_none()
        .rounded(px(shape.corner()))
        .bg(shown)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use dogr_hc::facts::AgentStatus;
    use gpui_kit::{Hsla, Rgba, hsla};

    use super::{
        BLINK_DIM, BLINK_HALF, DOT_SIDE, DotFades, DotLook, DotShape, FORGET_AFTER, IDLE_FADE,
        IDLE_OPACITY, MAX_REMEMBERED, blink_opacity, idle_on, note_status_dot, remember,
        status_dot, take_blink_asked,
    };

    /// The bug of 2026-12-24: the row of a pane on a folded card is not drawn while the card shows the blue dot, so the
    /// memory must get the blue from `note_status_dot`, or the row opened by a click fades from the old yellow.
    #[test]
    fn a_dot_noted_while_not_drawn_fades_from_the_noted_colour() {
        let (yellow, blue, grey) = (
            hsla(0.12, 0.7, 0.4, 1.0),
            hsla(0.57, 0.7, 0.5, 1.0),
            hsla(0.3, 0.1, 0.6, 1.0),
        );
        // A key of its own: the memory is shared by every test of this process.
        let key = "test:noted-while-not-drawn";
        // Drawn while working, then only noted as finished (the card is folded), then drawn as seen.
        remember(key, yellow, DotLook::Blinking);
        note_status_dot(key, blue, DotLook::Still);
        let (first, moving) = remember(key, grey, DotLook::Dim);
        assert!(moving);
        let apart = |a: Hsla, b: Hsla| {
            let (a, b) = (Rgba::from(a), Rgba::from(b));
            (a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs()
        };
        assert!(apart(first, blue) < apart(first, yellow));
    }
    use crate::agent_dots::Level;

    /// Opacity of a colour the way the screen gets it.
    fn alpha(colour: Hsla) -> f32 {
        Rgba::from(colour).a
    }

    /// Whether two colours are the same to the eye (the colour conversion is not exact).
    fn same(a: Hsla, b: Hsla) -> bool {
        let (a, b) = (Rgba::from(a), Rgba::from(b));
        (a.r - b.r).abs() < 2e-3
            && (a.g - b.g).abs() < 2e-3
            && (a.b - b.b).abs() < 2e-3
            && (a.a - b.a).abs() < 2e-3
    }

    #[test]
    fn a_stacked_idle_dot_has_no_transparency() {
        // Black on white at the idle strength is the grey that the transparent dot would show there, but opaque.
        let black = hsla(0.0, 0.0, 0.0, 1.0);
        let white = hsla(0.0, 0.0, 1.0, 1.0);
        let got = idle_on(black, &[white]);
        assert!((alpha(got) - 1.0).abs() < 1e-6);
        assert!((Rgba::from(got).r - (1.0 - IDLE_OPACITY)).abs() < 2e-3);
        // An idle colour that is itself see-through counts with its own strength, and over a see-through surface the
        // result is still a plain colour: half black at the idle strength over white is 1 - 0.5 * 0.4.
        let faint = hsla(0.0, 0.0, 0.0, 0.5);
        assert!((alpha(idle_on(faint, &[faint])) - 1.0).abs() < 1e-6);
        let got = idle_on(faint, &[white]);
        assert!((Rgba::from(got).r - (1.0 - 0.5 * IDLE_OPACITY)).abs() < 2e-3);
        // The same colour on its own surface stays as it is.
        assert!(same(idle_on(white, &[white]), white));
        // Surfaces are laid one over the other: a half black card on white is grey 0.5, and white at the idle strength on
        // it gives 0.5 + 0.5 * 0.4.
        let card = hsla(0.0, 0.0, 0.0, 0.5);
        let got = idle_on(white, &[white, card]);
        assert!((Rgba::from(got).r - (0.5 + 0.5 * IDLE_OPACITY)).abs() < 2e-3);
        // No surface at all: the idle colour as it is, but plain.
        assert!(same(idle_on(black, &[]), black));
        // The background alone is the layers laid over each other.
        assert!((Rgba::from(super::backdrop(&[white, card])).r - 0.5).abs() < 2e-3);
        assert!(same(super::backdrop(&[]), black));
    }

    #[test]
    fn a_dot_fades_into_idle_over_three_seconds() {
        let mut fades = DotFades::default();
        let t0 = Instant::now();
        let green = hsla(0.33, 0.8, 0.5, 1.0);
        let grey = hsla(0.0, 0.0, 0.5, 1.0);
        let clock = Duration::ZERO;
        // Solid first (a finished turn nobody has seen), steady: nothing moves.
        let (c, moving) = fades.shown("t1", green, DotLook::Still, t0, clock);
        assert!(same(c, green) && !moving);
        // The moment it turns idle it still looks the same as before, and then it moves.
        let (c, moving) = fades.shown("t1", grey, DotLook::Dim, t0, clock);
        assert!(same(c, green) && moving);
        // Halfway: halfway between the two colours and between the two opacities.
        let (c, moving) = fades.shown("t1", grey, DotLook::Dim, t0 + IDLE_FADE / 2, clock);
        let (g, i) = (Rgba::from(green), Rgba::from(grey));
        let shown = Rgba::from(c);
        assert!((shown.r - (g.r + i.r) / 2.0).abs() < 2e-3);
        assert!((shown.g - (g.g + i.g) / 2.0).abs() < 2e-3);
        assert!((alpha(c) - (1.0 + IDLE_OPACITY) / 2.0).abs() < 2e-3);
        assert!(moving);
        // After three seconds it is the plain idle look and the frames stop.
        let (c, moving) = fades.shown("t1", grey, DotLook::Dim, t0 + IDLE_FADE, clock);
        assert!(same(c, grey.opacity(IDLE_OPACITY)) && !moving);
        let (c, moving) = fades.shown("t1", grey, DotLook::Dim, t0 + IDLE_FADE * 5, clock);
        assert!(same(c, grey.opacity(IDLE_OPACITY)) && !moving);
    }

    #[test]
    fn other_changes_of_a_dot_are_instant() {
        let mut fades = DotFades::default();
        let t0 = Instant::now();
        let (green, grey, red) = (
            hsla(0.33, 0.8, 0.5, 1.0),
            hsla(0.0, 0.0, 0.5, 1.0),
            hsla(0.0, 0.8, 0.5, 1.0),
        );
        let clock = Duration::ZERO;
        // Idle to solid is instant.
        fades.shown("t1", grey, DotLook::Dim, t0, clock);
        let (c, moving) = fades.shown(
            "t1",
            red,
            DotLook::Still,
            t0 + Duration::from_secs(1),
            clock,
        );
        assert!(same(c, red) && !moving);
        // Solid to solid is instant.
        let (c, moving) = fades.shown(
            "t1",
            green,
            DotLook::Still,
            t0 + Duration::from_secs(2),
            clock,
        );
        assert!(same(c, green) && !moving);
        // A fade that is running is cut short by the next status, with no fade back.
        fades.shown("t1", grey, DotLook::Dim, t0 + Duration::from_secs(3), clock);
        let (c, moving) = fades.shown("t1", grey, DotLook::Dim, t0 + Duration::from_secs(4), clock);
        assert!(moving && alpha(c) > IDLE_OPACITY);
        let (c, moving) = fades.shown(
            "t1",
            red,
            DotLook::Still,
            t0 + Duration::from_secs(5),
            clock,
        );
        assert!(same(c, red) && !moving);
        // And a new idle after that is a new fade, from red.
        let (c, moving) = fades.shown("t1", grey, DotLook::Dim, t0 + Duration::from_secs(6), clock);
        assert!(same(c, red) && moving);
        // Idle to idle (the fade done) stays put.
        let (c, moving) = fades.shown(
            "t1",
            grey,
            DotLook::Dim,
            t0 + Duration::from_secs(20),
            clock,
        );
        assert!(same(c, grey.opacity(IDLE_OPACITY)) && !moving);
    }

    #[test]
    fn a_dot_seen_first_as_idle_does_not_fade() {
        let mut fades = DotFades::default();
        let grey = hsla(0.0, 0.0, 0.5, 1.0);
        // A window that opens on an idle agent shows it dim at once; each dot has its own memory.
        let (c, moving) = fades.shown("t1", grey, DotLook::Dim, Instant::now(), Duration::ZERO);
        assert!(same(c, grey.opacity(IDLE_OPACITY)) && !moving);
        let green = hsla(0.33, 0.8, 0.5, 1.0);
        fades.shown("t2", green, DotLook::Still, Instant::now(), Duration::ZERO);
        let (c, moving) = fades.shown("t1", grey, DotLook::Dim, Instant::now(), Duration::ZERO);
        assert!(same(c, grey.opacity(IDLE_OPACITY)) && !moving);
    }

    #[test]
    fn a_fade_starts_from_the_blink_the_dot_had() {
        let mut fades = DotFades::default();
        let t0 = Instant::now();
        let green = hsla(0.33, 0.8, 0.5, 1.0);
        // The blink is at its dimmest after one half; the dot goes idle right then.
        let (c, moving) = fades.shown("t1", green, DotLook::Blinking, t0, BLINK_HALF);
        assert!(moving && (alpha(c) - BLINK_DIM).abs() < 2e-3);
        let (c, _) = fades.shown(
            "t1",
            green,
            DotLook::Dim,
            t0 + Duration::from_millis(10),
            BLINK_HALF,
        );
        // No jump up to full strength: the fade begins where the blink was.
        assert!((alpha(c) - BLINK_DIM).abs() < 2e-3, "{}", alpha(c));
    }

    #[test]
    fn forgotten_dots_are_dropped() {
        let mut fades = DotFades::default();
        let t0 = Instant::now();
        let grey = hsla(0.0, 0.0, 0.5, 1.0);
        for n in 0..=MAX_REMEMBERED {
            fades.shown(&format!("old{n}"), grey, DotLook::Dim, t0, Duration::ZERO);
        }
        assert_eq!(fades.seen.len(), MAX_REMEMBERED + 1);
        // Much later one more dot comes: the old ones nobody asked about are gone, the new one stays.
        fades.shown(
            "new",
            grey,
            DotLook::Dim,
            t0 + FORGET_AFTER * 2,
            Duration::ZERO,
        );
        assert_eq!(fades.seen.len(), 1);
    }

    #[test]
    fn the_blink_swings_between_full_and_dim() {
        // Full at the start, dim after one half, full again after two, as the iOS blink does.
        assert!((blink_opacity(Duration::ZERO) - 1.0).abs() < 1e-4);
        assert!((blink_opacity(BLINK_HALF) - BLINK_DIM).abs() < 1e-4);
        assert!((blink_opacity(BLINK_HALF * 2) - 1.0).abs() < 1e-4);
        // Halfway down it is halfway between the two (the ease is symmetric).
        let middle = blink_opacity(BLINK_HALF / 2);
        assert!((middle - (1.0 + BLINK_DIM) / 2.0).abs() < 1e-4, "{middle}");
        // The way back mirrors the way down.
        let down = blink_opacity(BLINK_HALF / 4);
        let up = blink_opacity(BLINK_HALF * 2 - BLINK_HALF / 4);
        assert!((down - up).abs() < 1e-4);
    }

    #[test]
    fn the_blink_repeats_and_never_leaves_its_range() {
        for ms in (0..10_000).step_by(37) {
            let o = blink_opacity(Duration::from_millis(ms));
            assert!((BLINK_DIM - 1e-4..=1.0 + 1e-4).contains(&o), "{ms} ms: {o}");
        }
        let a = blink_opacity(Duration::from_millis(300));
        let b = blink_opacity(Duration::from_millis(300) + BLINK_HALF * 2);
        assert!((a - b).abs() < 1e-4);
    }

    #[test]
    fn a_commanders_dot_is_a_square_of_the_same_side() {
        assert_eq!(DotShape::of(false), DotShape::Round);
        assert_eq!(DotShape::of(true), DotShape::Square);
        // Half of the side makes a circle; anything clearly under it keeps the four sides.
        assert_eq!(DotShape::Round.corner(), DOT_SIDE / 2.0);
        let square = DotShape::Square.corner();
        assert!(square > 0.0 && square <= DOT_SIDE / 4.0);
    }

    #[test]
    fn a_drawn_working_dot_asks_for_the_next_frame_once() {
        use gpui_kit::*;
        // The flag is process-wide and other tests may draw dots too, so start from a known state.
        take_blink_asked();
        let colour = hsla(0.3, 0.8, 0.5, 1.0);
        // A still dot asks for nothing.
        let _ = status_dot(colour, DotLook::Still, DotShape::Round);
        let _ = status_dot(colour, DotLook::Dim, DotShape::Round);
        assert!(!take_blink_asked());
        // A working one asks, and asking is forgotten once it has been read.
        let _ = status_dot(colour, DotLook::Blinking, DotShape::Square);
        assert!(take_blink_asked());
        assert!(!take_blink_asked());
    }

    #[test]
    fn a_dot_looks_by_its_level_and_status() {
        // Only working blinks and only idle is dim, by level and by status alike.
        assert_eq!(DotLook::of_level(Level::Working), DotLook::Blinking);
        assert_eq!(DotLook::of_level(Level::Recent), DotLook::Dim);
        assert_eq!(DotLook::of_level(Level::Ready), DotLook::Still);
        assert_eq!(DotLook::of_level(Level::Needs), DotLook::Still);
        assert_eq!(
            DotLook::of_status(AgentStatus::Working, false),
            DotLook::Blinking
        );
        assert_eq!(DotLook::of_status(AgentStatus::Idle, false), DotLook::Dim);
        assert_eq!(
            DotLook::of_status(AgentStatus::Unknown, false),
            DotLook::Dim
        );
        assert_eq!(
            DotLook::of_status(AgentStatus::Blocked, false),
            DotLook::Still
        );
        assert_eq!(DotLook::of_status(AgentStatus::Done, false), DotLook::Still);
        // A failed pane keeps its solid red whatever its status says.
        assert_eq!(
            DotLook::of_status(AgentStatus::Working, true),
            DotLook::Still
        );
        assert_eq!(DotLook::of_status(AgentStatus::Idle, true), DotLook::Still);
    }
}
