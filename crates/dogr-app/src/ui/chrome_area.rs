//! The window's own top edge on macOS: no system title bar, the columns go to the very top, and the window buttons (the
//! "traffic lights") sit on top of the first column that is drawn, as in herdr-app.
//!
//! - The system title bar is transparent (`main.rs`: `appears_transparent`, the buttons at [`LIGHTS_AT`]) and the app
//!   drags the window itself: a press on an empty part of the top edge that moves a few pixels starts the move, a
//!   double click zooms the window (what the system's own title bar does).
//! - The first column that is drawn (machines, else spaces, else the terminal; [`layout::First`]) carries the window
//!   buttons. The machines and spaces columns put a strip of [`STRIP_HEIGHT`] above their header (the window buttons,
//!   the app's picture and its name, and the settings gear at the right end of that title row); the header below stays
//!   where it was, so a spaces column that becomes the first one (the machines column is folded away) moves down under
//!   the buttons and carries the gear with it. The terminal column, which has no title of its own, leaves room for the
//!   buttons at the left of its bar and puts the gear at the right end of the bar, beside the split buttons, so the
//!   settings are always one click away. Other systems have no strip: the gear stays in the machines header there.
//! - Every other column's header is at the very top.
//! - Windows puts native caption hit targets at the right end of the quick-terminal row. Linux keeps its title bar.
//!
//! The empty parts of a header (the gap between its title and its buttons) are what drags the window; the buttons and
//! the texts keep their clicks.

use super::*;
use crate::icons::APP_PATH;
use crate::layout::First;
use crate::settings::{WindowSize, window_size_changed};

/// Height of the strip above the first column's header, in logical pixels: the height of the system's own title bar,
/// so the header under it stays where it was.
pub(super) const STRIP_HEIGHT: f32 = 28.0;

/// Where the window buttons are put, in logical pixels from the window's top left corner (the same place herdr-app
/// uses, which centres them in the strip).
const LIGHTS_AT: (f32, f32) = (12.0, 7.0);

/// The room the three window buttons take from the left edge, in logical pixels (measured: they end at about 72).
const LIGHTS_WIDTH: f32 = 72.0;

/// The gap kept between the window buttons and the app's picture, in logical pixels.
const LIGHTS_GAP: f32 = 4.0;

/// Side of the settings gear in the strip, in logical pixels at a scale of 100 %. A little smaller than the other
/// header buttons: the narrowest machines column (150) has to hold the window buttons, the picture, the name and the
/// gear in one row.
const GEAR_SIDE: f32 = 20.0;

/// Side of the app's picture in the strip, in logical pixels at a scale of 100 %.
const BRAND_SIDE: f32 = 14.0;

/// How far a press on the top edge must move before the window follows it, in logical pixels.
const DRAG_START: f32 = 4.0;

/// The app's name, a proper noun that is the same in every language.
const NAME: &str = "Dogr";

/// Whether the window buttons are on our own top edge (macOS with the system title bar made see-through).
pub(super) const OWN_EDGE: bool = cfg!(target_os = "macos");

/// Whether native Windows caption buttons belong in the terminal toolbar instead of a separate title bar.
const WINDOWS_CAPTION: bool = cfg!(target_os = "windows");

/// How long the window's size must stay unchanged before it is written to the settings file: a drag of the window's
/// edge makes a new size every frame, and only where it stops is worth keeping.
const SIZE_SAVE_AFTER: std::time::Duration = std::time::Duration::from_millis(600);

/// The options of the app's window.
///
/// On macOS the system title bar is see-through and the window buttons are put over the first column (see the module
/// description); the app drags the window itself. Windows also hides the stock bar but uses native hit testing.
///
/// # Parameters
/// - `size`: the size the window had when it was last resized (`Settings::window_size`), or `None` for the default size.
///   The window opens centred on the main screen with that size, made no larger than the screen's usable area.
/// - `cx`: the application, to find the main screen.
pub fn window_options(size: Option<WindowSize>, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: size.map(|s| {
            WindowBounds::Windowed(Bounds::centered(
                None,
                gpui_kit::size(px(s.width), px(s.height)),
                cx,
            ))
        }),
        titlebar: Some(TitlebarOptions {
            title: Some(NAME.into()),
            appears_transparent: OWN_EDGE || WINDOWS_CAPTION,
            traffic_light_position: OWN_EDGE.then(|| point(px(LIGHTS_AT.0), px(LIGHTS_AT.1))),
        }),
        app_owns_titlebar_drag: OWN_EDGE,
        ..Default::default()
    }
}

/// Whether a press that has moved from `from` to `to` has moved far enough to start dragging the window.
///
/// # Parameters
/// - `from`: where the press was.
/// - `to`: where the pointer is now.
// TEST:chrome_area::tests[a_press_moves_the_window_only_after_a_few_pixels]
pub(super) fn moved_far(from: Point<Pixels>, to: Point<Pixels>) -> bool {
    let d = to - from;
    f32::from(d.x).abs() > DRAG_START || f32::from(d.y).abs() > DRAG_START
}

impl DogrApp {
    /// Marks the unused part of the terminal toolbar as a native Windows caption, or retains the macOS drag handler.
    ///
    /// - `el`: the empty area after the quick commands.
    /// - `cx`: the view context for manual macOS dragging.
    ///
    /// Returns the same area with its platform-specific drag behavior.
    pub(super) fn terminal_caption_drag(&self, el: Div, cx: &mut Context<Self>) -> Div {
        if WINDOWS_CAPTION {
            el.window_control_area(WindowControlArea::Drag)
        } else {
            self.drag_handle(el, cx)
        }
    }

    /// Draws the native Windows caption hit targets in the terminal toolbar.
    ///
    /// - `window`: supplies fullscreen and maximized state.
    /// - `cx`: supplies localized hover hints.
    ///
    /// Returns no controls outside Windows or in fullscreen.
    pub(super) fn terminal_caption_buttons(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !WINDOWS_CAPTION || window.is_fullscreen() {
            return None;
        }
        let (max_icon, max_tip) = if window.is_maximized() {
            (IconName::Copy, "desktop.window.restore")
        } else {
            (IconName::Square, "desktop.window.maximize")
        };
        let p = &self.palette;
        let controls = [
            (
                "window-min",
                IconName::Minus,
                "desktop.window.minimize",
                WindowControlArea::Min,
                p.hover,
            ),
            (
                "window-max",
                max_icon,
                max_tip,
                WindowControlArea::Max,
                p.hover,
            ),
            (
                "window-close",
                IconName::Close,
                "common.close",
                WindowControlArea::Close,
                p.blocked,
            ),
        ];
        // Do not add click handlers: GPUI hands these areas to Windows for snap, restore and normal close handling.
        Some(h_flex().h_full().flex_none().children(controls.map(
            |(id, icon, tip, area, hover)| {
                div()
                    .id(id)
                    .w(self.ui(40.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.foreground)
                    .hover(|s| s.bg(hover))
                    .window_control_area(area)
                    .tip(self, cx, id, t(tip))
                    .child(Icon::new(icon).size_3())
            },
        )))
    }

    /// Takes note of what the window's top edge needs for this frame (called at the start of every render).
    ///
    /// # Parameters
    /// - `first`: the first column that is drawn.
    /// - `window`: the window (its full-screen state: no buttons are drawn then, so no room is kept for them).
    pub(super) fn chrome_frame(&mut self, first: First, window: &Window) {
        self.first_column = first;
        self.lights = if OWN_EDGE && !window.is_fullscreen() {
            LIGHTS_WIDTH
        } else {
            0.0
        };
    }

    /// Remembers the window's size: when it has changed since the last frame, the new size goes into the settings file
    /// once it has stayed the same for a moment. Called at the start of every render.
    ///
    /// A maximised or full-screen window is left alone: its restore size is what is worth keeping, and that is the
    /// size it had before, already saved. The first frame only notes the size the window opened with.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the view context (the short wait before the write runs on it).
    // TEST:settings::tests[only_a_real_resize_is_a_change]; resized in a real window (docs/design.md, "Window size")
    pub(super) fn remember_window_size(&mut self, window: &Window, cx: &mut Context<Self>) {
        let WindowBounds::Windowed(bounds) = window.window_bounds() else {
            return;
        };
        let Some(now) = (WindowSize {
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        })
        .valid() else {
            return;
        };
        let changed = window_size_changed(self.window_seen, now);
        self.window_seen = Some(now);
        if !changed {
            return;
        }
        // Replacing the task drops the one that still waits for an older size: only the last size of a drag is written.
        self.window_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SIZE_SAVE_AFTER).await;
            let _ = this.update(cx, |app, _| {
                if app.settings.window_size != app.window_seen {
                    app.settings.window_size = app.window_seen;
                    app.save_settings();
                }
                app.window_save = None;
            });
        }));
    }

    /// Makes a part of the top edge drag the window (and zoom it on a double click). Does nothing off macOS.
    ///
    /// # Parameters
    /// - `el`: the empty part.
    /// - `cx`: the view context.
    pub(super) fn drag_handle(&self, el: Div, cx: &mut Context<Self>) -> Div {
        if !OWN_EDGE {
            return el;
        }
        el.on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, ev: &MouseDownEvent, window, _| {
                if ev.click_count == 2 {
                    this.drag_from = None;
                    window.titlebar_double_click();
                } else {
                    this.drag_from = Some(ev.position);
                }
            }),
        )
    }

    /// The root's pointer moves: a press on a drag handle that moved far enough starts moving the window.
    ///
    /// # Parameters
    /// - `ev`: the pointer move.
    /// - `window`: the window to move.
    pub(super) fn drag_window(&mut self, ev: &MouseMoveEvent, window: &mut Window) {
        let Some(from) = self.drag_from else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.drag_from = None;
        } else if moved_far(from, ev.position) {
            self.drag_from = None;
            window.start_window_move();
        }
    }

    /// The picture and the name of the app.
    fn brand(&self) -> Div {
        h_flex()
            .gap_1()
            .items_center()
            .min_w_0()
            .child(
                // The iOS app icon (an SVG asset with its own colours), with the rounded corners an app icon has.
                img(APP_PATH)
                    .size(self.ui(BRAND_SIDE))
                    .flex_none()
                    .rounded(self.ui(BRAND_SIDE * 0.22))
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(self.palette.foreground)
                    .child(NAME),
            )
    }

    /// The gear that opens the settings (also Cmd+, / Ctrl+,): a small square button of the title row.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handler).
    pub(super) fn settings_gear(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        // A newer Dogr was found: a small dot on the gear, so the person sees it without opening the settings.
        let update_dot = matches!(
            self.app_update,
            Some(crate::app_update::Status::Available(_))
        )
        .then(|| {
            div()
                .absolute()
                .top(self.ui(3.0))
                .right(self.ui(3.0))
                .size(self.ui(7.0))
                .rounded_full()
                .bg(p.accent)
        });
        div()
            .id("open-settings")
            .relative()
            .size(self.ui(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            .tip_keys(
                self,
                cx,
                "open-settings",
                t("settings.title"),
                Some(crate::hover_tip::command_caps(",").into()),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                let anchor = this.trigger(GEAR_KEY, window);
                this.open_settings(anchor, window, cx);
            }))
            .child(Icon::new(IconName::Settings).size_4())
            .children(update_dot)
            .child(self.track(GEAR_KEY))
    }

    /// The magnifier at the right end of the terminal column's bar, which is the top right corner of the window: it
    /// opens the search panel on its "Go to" page (also Cmd+P / Ctrl+Shift+O), the way into every workspace, pane,
    /// agent and quick command.
    ///
    /// # Parameters
    /// - `cx`: the view context (the hover hint and the click handler).
    pub(super) fn search_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        div()
            .id("open-search")
            .size(self.ui(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            .tip_keys(
                self,
                cx,
                "open-search",
                t("desktop.search.open"),
                Some(
                    search_area::Page::Goto
                        .shortcut(cfg!(target_os = "macos"))
                        .into(),
                ),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_search(search_area::Page::Goto, window, cx);
            }))
            .child(Icon::new(IconName::Search).size_4())
    }

    /// The strip above the header of the first column, when this column is the first one drawn.
    ///
    /// # Parameters
    /// - `column`: the column that asks.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The strip, or `None` when this system has its own title bar or another column is the first one drawn.
    // TEST:layout::tests[the_first_column_is_the_leftmost_one_that_is_drawn]
    pub(super) fn window_strip(&self, column: First, cx: &mut Context<Self>) -> Option<Div> {
        if !OWN_EDGE || self.first_column != column {
            return None;
        }
        Some(
            h_flex()
                .h(px(STRIP_HEIGHT))
                .flex_none()
                .items_center()
                .gap_0p5()
                .pr_0p5()
                // The room of the window buttons, then the picture and the name; the empty rest drags the window.
                .child(
                    self.drag_handle(
                        div()
                            .w(px(self.lights + LIGHTS_GAP - 2.0))
                            .h_full()
                            .flex_none(),
                        cx,
                    ),
                )
                .child(self.drag_handle(self.brand().flex_1().h_full(), cx))
                // The settings gear at the right end of the title row (the machines header has none on macOS).
                .child(self.settings_gear(cx).size(self.ui(GEAR_SIDE))),
        )
    }

    /// The settings gear at the right end of the terminal column's bar, next to its buttons, when the terminal column
    /// is the first one drawn (the other columns, which carry the gear in their title row, are folded away).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The gear, or `None` when another column is the first one drawn or this system has its own title bar.
    pub(super) fn terminal_bar_gear(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        (OWN_EDGE && self.first_column == First::Terminal).then(|| self.settings_gear(cx))
    }

    /// What stands at the left of the terminal column's bar: room for the window buttons, the picture and the name when
    /// the terminal column is the first one drawn (the machines and spaces columns are folded away), else nothing. It
    /// takes only the room it needs: the quick-command buttons stand right after it, and the rest of the bar drags the
    /// window.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn terminal_bar_start(&self, cx: &mut Context<Self>) -> Div {
        if !OWN_EDGE || self.first_column != First::Terminal {
            return div().flex_none();
        }
        self.drag_handle(
            h_flex()
                .flex_none()
                .h_full()
                .items_center()
                .gap_1p5()
                .child(div().w(px(self.lights)).flex_none())
                .child(self.brand()),
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::moved_far;
    use gpui_kit::{point, px};

    #[test]
    fn a_press_moves_the_window_only_after_a_few_pixels() {
        let from = point(px(100.0), px(10.0));
        assert!(!moved_far(from, point(px(103.0), px(12.0))));
        assert!(moved_far(from, point(px(105.0), px(10.0))));
        assert!(moved_far(from, point(px(98.0), px(15.0))));
    }
}
