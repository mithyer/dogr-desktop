//! The theme drop-down of the settings panel.
//!
//! It is our own drop-down, not the toolkit's `Select`, for one reason: the open menu has a "Light" and a "Dark" box to
//! the left of the search box, and the toolkit's menu draws its search box itself with no place beside it. The pieces
//! are still the toolkit's: a popover for the menu (placement, dismissal with a click outside or Escape, focus), an
//! input for the search, and a list for the rows (scrolling, scroll bar, selection, the check mark on the theme in
//! use).
//!
//! Each row shows a small picture of the theme's colours before its name ([`Swatch`]); the closed drop-down shows the
//! theme in use the same way. The picker only asks: a choice leaves as [`ThemePickerEvent::Chosen`] and the window
//! applies it and sends the new state back with [`ThemePicker::set`].
// TEST:theme_picker::tests (this file)
use crate::i18n::t;
use dogr_theme::catalog::{PREVIEW_COLOURS, Preview};
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::{List, ListDelegate, ListEvent, ListItem, ListState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, IndexPath, h_flex, v_flex};
use gpui_kit::*;

/// One theme of the list: its name and the few colours that are drawn beside it.
// TEST:theme_picker::tests[a_theme_row_carries_a_picture_of_its_colours]
#[derive(Clone, PartialEq)]
pub struct ThemeRow {
    /// The theme's name (the file stem), which is also what the settings keep.
    pub name: String,
    /// Its background and basic colours.
    pub preview: Preview,
    /// Whether it is a light theme (what the "Light" and "Dark" boxes above the list filter by).
    pub light: bool,
}

/// Whether a theme shows in the list for the two boxes "Light" and "Dark".
///
/// Both ticked shows everything, and so does neither ticked (an empty list would only look like a mistake); one ticked
/// shows only the themes of that kind.
///
/// # Parameters
/// - `light`: whether the theme is a light one.
/// - `show_light`: whether the "Light" box is ticked.
/// - `show_dark`: whether the "Dark" box is ticked.
///
/// # Returns
/// `true` when the theme belongs in the list.
// TEST:theme_picker::tests[the_light_and_dark_boxes_filter_the_theme_list]
pub fn theme_shown(light: bool, show_light: bool, show_dark: bool) -> bool {
    if show_light == show_dark {
        true
    } else if light {
        show_light
    } else {
        show_dark
    }
}

/// The rows that show for the two boxes and the words typed in the search box.
///
/// # Parameters
/// - `rows`: every theme, in the list's order.
/// - `query`: what is typed in the search box (a part of a name; capitals do not matter; empty matches everything).
/// - `show_light`: whether the "Light" box is ticked.
/// - `show_dark`: whether the "Dark" box is ticked.
///
/// # Returns
/// The indexes into `rows` of the themes to list, in the same order.
// TEST:theme_picker::tests[the_search_and_the_boxes_work_together]
pub fn shown_rows(rows: &[ThemeRow], query: &str, show_light: bool, show_dark: bool) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    rows.iter()
        .enumerate()
        .filter(|(_, row)| {
            theme_shown(row.light, show_light, show_dark)
                && (query.is_empty() || row.name.to_lowercase().contains(&query))
        })
        .map(|(at, _)| at)
        .collect()
}

/// Which listed row to highlight when the menu opens or the list changes.
///
/// With nothing typed it is the theme in use (so the menu opens on it); once something is typed it is the first match,
/// the row Enter would choose.
///
/// # Parameters
/// - `rows`: every theme.
/// - `shown`: the indexes into `rows` that are listed.
/// - `current`: the name of the theme in use.
/// - `query`: what is typed in the search box.
///
/// # Returns
/// The position among the listed rows, or `None` when nothing fits.
// TEST:theme_picker::tests[the_menu_opens_on_the_theme_in_use]
pub fn first_selection(
    rows: &[ThemeRow],
    shown: &[usize],
    current: &str,
    query: &str,
) -> Option<usize> {
    // The theme in use only counts while the search box is empty: a typed word moves the highlight to the first match.
    if query.trim().is_empty()
        && let Some(at) = shown.iter().position(|&i| rows[i].name == current)
    {
        return Some(at);
    }
    (!shown.is_empty()).then_some(0)
}

/// Height of the picture of a theme's colours, in points at 100 percent interface size.
const SWATCH_HEIGHT: f32 = 16.0;
/// Width of each of the two narrow areas (machines and spaces) in it.
const SWATCH_NARROW: f32 = 8.0;
/// Width of the wide area (the terminal) in it.
const SWATCH_WIDE: f32 = 26.0;
/// Width and height of the small piece of text colour in the middle of the wide area.
const SWATCH_TEXT: (f32, f32) = (12.0, 3.0);
/// Width of one colour bar after the areas.
const SWATCH_BAR: f32 = 2.0;
/// Space between two bars (the space at the two ends of the bars is one and a half times it).
const SWATCH_BAR_GAP: f32 = 2.0;
/// Alpha of the outline (the theme's own text colour), so a theme whose columns are close to the list's colour still
/// shows where its picture ends.
pub const SWATCH_EDGE: f32 = 0.35;

/// Width of the open menu, in points at 100 percent interface size.
const MENU_WIDTH: f32 = 380.0;
/// Greatest height of the list in the open menu, in points at 100 percent interface size.
const MENU_LIST_HEIGHT: f32 = 320.0;

/// A theme's colours as a small picture of the window: two narrow areas and a wide one (the machines column, the spaces
/// column and the terminal, each in its own colour), a small piece of the terminal's text colour in the middle of the
/// wide one, and after them a thin vertical bar for each of a few colours (the accent and six ANSI colours), on the
/// terminal's page colour.
///
/// Every colour is a token of that theme (the picture shows another theme, not the one in use), so none is a literal.
// TEST:theme_picker::tests[a_theme_row_carries_a_picture_of_its_colours]
#[derive(Clone)]
pub struct Swatch {
    /// The machines column's colour.
    pub machines: Hsla,
    /// The spaces column's colour.
    pub spaces: Hsla,
    /// The terminal's page colour.
    pub pane: Hsla,
    /// The terminal's text colour (the small piece in the middle of the wide area).
    pub text: Hsla,
    /// The outline, the terminal's text colour made faint.
    pub edge: Hsla,
    /// The bars, in the order of [`dogr_theme::catalog::PREVIEW_TOKENS`].
    pub colours: [Hsla; PREVIEW_COLOURS],
    /// The interface size as a factor, so the picture grows with the text around it.
    pub scale: f32,
}

impl Swatch {
    /// Makes the picture of a theme.
    ///
    /// # Parameters
    /// - `preview`: the theme's colours.
    /// - `scale`: the interface size as a factor (1.0 at 100 percent).
    pub fn new(preview: &Preview, scale: f32) -> Swatch {
        let hsla = |[r, g, b]: [u8; 3]| -> Hsla {
            rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into()
        };
        Swatch {
            machines: hsla(preview.machines),
            spaces: hsla(preview.spaces),
            pane: hsla(preview.pane),
            text: hsla(preview.text),
            edge: hsla(preview.text).opacity(SWATCH_EDGE),
            colours: preview.colours.map(hsla),
            scale,
        }
    }

    /// Draws the picture.
    pub fn view(&self) -> Div {
        let s = self.scale;
        // The bars sit on the terminal's own page colour, so a dark colour stays visible on a dark list and a light one
        // on a light list: the picture never depends on the colour of the list it is drawn in.
        let bars = h_flex()
            .h_full()
            .items_center()
            .gap(px(SWATCH_BAR_GAP * s))
            .px(px(SWATCH_BAR_GAP * 1.5 * s))
            .rounded_r(px(2.0 * s))
            .bg(self.pane)
            .children(self.colours.iter().map(|colour| {
                div()
                    .w(px(SWATCH_BAR * s))
                    .h(px((SWATCH_HEIGHT - 6.0) * s))
                    .rounded(px(1.0 * s))
                    .bg(*colour)
            }));
        // The three areas side by side, then the bars, inside one outline. The outer corners are rounded on the first and
        // last piece themselves, because the engine clips to rectangles only.
        h_flex()
            .flex_none()
            .h(px(SWATCH_HEIGHT * s))
            .border_1()
            .border_color(self.edge)
            .rounded(px(3.0 * s))
            .child(
                div()
                    .w(px(SWATCH_NARROW * s))
                    .h_full()
                    .rounded_l(px(2.0 * s))
                    .bg(self.machines),
            )
            .child(div().w(px(SWATCH_NARROW * s)).h_full().bg(self.spaces))
            .child(
                div()
                    .w(px(SWATCH_WIDE * s))
                    .h_full()
                    .bg(self.pane)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(SWATCH_TEXT.0 * s))
                            .h(px(SWATCH_TEXT.1 * s))
                            .rounded(px(1.0 * s))
                            .bg(self.text),
                    ),
            )
            .child(bars)
    }
}

/// What the picker tells the settings panel.
pub enum ThemePickerEvent {
    /// The person chose a theme (its name).
    Chosen(String),
    /// The menu opened: the time to look for new files in the person's own folder.
    Opened,
}

/// One listed theme: the words and the picture.
struct Entry {
    /// The theme's name.
    name: SharedString,
    /// The picture of its colours.
    swatch: Swatch,
}

/// The rows of the open menu, as the list asks for them.
struct ThemeList {
    /// Every theme, in the list's order (those the boxes and the search hide are still here).
    entries: Vec<Entry>,
    /// The indexes into `entries` that are listed now.
    shown: Vec<usize>,
    /// The name of the theme in use (it gets the check mark).
    current: SharedString,
    /// The highlighted row.
    selected: Option<IndexPath>,
}

impl ListDelegate for ThemeList {
    type Item = ListItem;

    fn items_count(&self, _section: usize, _cx: &App) -> usize {
        self.shown.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _window: &mut Window,
        _cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let entry = self.entries.get(*self.shown.get(ix.row)?)?;
        let row = h_flex()
            .gap_2()
            .items_center()
            .child(entry.swatch.view())
            .child(div().min_w_0().truncate().child(entry.name.clone()));
        Some(
            ListItem::new(ix.row)
                .check_icon(IconName::Check)
                .confirmed(entry.name == self.current)
                .child(row),
        )
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> impl IntoElement {
        div()
            .p_3()
            .text_color(cx.theme().muted_foreground)
            .child(t("theme.empty"))
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _window: &mut Window,
        _cx: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }
}

/// The theme drop-down.
pub struct ThemePicker {
    /// Every theme (the list's rows are built from these).
    rows: Vec<ThemeRow>,
    /// The interface size as a factor (the pictures and the menu grow with it).
    scale: f32,
    /// The name of the theme in use.
    current: String,
    /// Whether the "Light" box is ticked (in memory only: a reopened panel starts with both ticked).
    show_light: bool,
    /// Whether the "Dark" box is ticked.
    show_dark: bool,
    /// Whether the menu is open.
    open: bool,
    /// The rows of the menu.
    list: Entity<ListState<ThemeList>>,
    /// The search box of the menu.
    search: Entity<InputState>,
    /// What the list and the search box tell us; kept so they stay alive as long as the picker.
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ThemePickerEvent> for ThemePicker {}

impl ThemePicker {
    /// Builds the picker.
    ///
    /// # Parameters
    /// - `rows`: every theme.
    /// - `current`: the name of the theme in use.
    /// - `scale`: the interface size as a factor.
    /// - `window`: the window (the list and the search box need it).
    /// - `cx`: the picker's context.
    pub fn new(
        rows: Vec<ThemeRow>,
        current: String,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let delegate = ThemeList {
            entries: Self::entries(&rows, scale),
            shown: Vec::new(),
            current: current.clone().into(),
            selected: None,
        };
        let list = cx.new(|cx| ListState::new(delegate, window, cx).searchable(false));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("theme.search")));
        let subscriptions = vec![
            // A click on a row (or Enter with a row highlighted, see the search box below) chooses the theme.
            cx.subscribe_in(&list, window, |this, _, event: &ListEvent, window, cx| {
                if let ListEvent::Confirm(ix) = event {
                    this.choose_row(ix.row, window, cx);
                }
            }),
            // Typing narrows the list; Enter chooses the highlighted row.
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.refilter(window, cx),
                    InputEvent::PressEnter { .. } => {
                        let selected = this.list.read(cx).selected_index();
                        if let Some(ix) = selected {
                            this.choose_row(ix.row, window, cx);
                        }
                    }
                    _ => {}
                },
            ),
        ];
        let mut picker = ThemePicker {
            rows,
            scale,
            current,
            show_light: true,
            show_dark: true,
            open: false,
            list,
            search,
            _subscriptions: subscriptions,
        };
        picker.refilter(window, cx);
        picker
    }

    /// The list's entries for some themes.
    ///
    /// # Parameters
    /// - `rows`: every theme.
    /// - `scale`: the interface size as a factor.
    fn entries(rows: &[ThemeRow], scale: f32) -> Vec<Entry> {
        rows.iter()
            .map(|row| Entry {
                name: row.name.clone().into(),
                swatch: Swatch::new(&row.preview, scale),
            })
            .collect()
    }

    /// Shows a new state: after a choice was applied, a theme folder was read again or the interface size changed.
    ///
    /// # Parameters
    /// - `rows`: every theme.
    /// - `current`: the name of the theme in use.
    /// - `scale`: the interface size as a factor.
    /// - `window`: the window.
    /// - `cx`: the picker's context.
    pub fn set(
        &mut self,
        rows: Vec<ThemeRow>,
        current: String,
        scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The pictures are drawn at the interface size, so a change of that size rebuilds the entries too.
        let rebuild = rows != self.rows || (scale - self.scale).abs() > f32::EPSILON;
        self.rows = rows;
        self.scale = scale;
        self.current = current;
        if rebuild {
            let entries = Self::entries(&self.rows, self.scale);
            self.list
                .update(cx, |list, _| list.delegate_mut().entries = entries);
        }
        let current = SharedString::from(self.current.clone());
        self.list
            .update(cx, |list, _| list.delegate_mut().current = current);
        self.refilter(window, cx);
        cx.notify();
    }

    /// Lists the themes the boxes and the search box allow, and highlights one (see [`first_selection`]).
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the picker's context.
    fn refilter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        let shown = shown_rows(&self.rows, &query, self.show_light, self.show_dark);
        let at = first_selection(&self.rows, &shown, &self.current, &query);
        self.list.update(cx, |list, cx| {
            list.delegate_mut().shown = shown;
            let ix = at.map(IndexPath::new);
            list.set_selected_index(ix, window, cx);
            match ix {
                Some(ix) => list.scroll_to_item(ix, ScrollStrategy::Center, window, cx),
                None => cx.notify(),
            }
        });
        cx.notify();
    }

    /// Chooses the theme on a listed row and closes the menu.
    ///
    /// # Parameters
    /// - `row`: the position among the listed rows.
    /// - `window`: the window.
    /// - `cx`: the picker's context.
    fn choose_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .list
            .read(cx)
            .delegate()
            .shown
            .get(row)
            .map(|&at| self.rows[at].name.clone());
        if let Some(name) = name {
            cx.emit(ThemePickerEvent::Chosen(name));
        }
        self.set_open(false, window, cx);
    }

    /// Opens or closes the menu. Opening clears the search box, so the menu always starts on the theme in use.
    ///
    /// # Parameters
    /// - `open`: the new state.
    /// - `window`: the window.
    /// - `cx`: the picker's context.
    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open == self.open {
            return;
        }
        self.open = open;
        if open {
            self.search
                .update(cx, |search, cx| search.set_value("", window, cx));
            self.refilter(window, cx);
            cx.emit(ThemePickerEvent::Opened);
        }
        cx.notify();
    }

    /// Moves the highlight one row up or down (the arrow keys; Enter then chooses it).
    ///
    /// # Parameters
    /// - `down`: `true` for the next row, `false` for the previous one.
    /// - `window`: the window.
    /// - `cx`: the picker's context.
    fn step(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            let count = list.delegate().shown.len();
            if count == 0 {
                return;
            }
            let next = match (list.selected_index(), down) {
                (None, true) => 0,
                (None, false) => count - 1,
                (Some(ix), true) => (ix.row + 1).min(count - 1),
                (Some(ix), false) => ix.row.saturating_sub(1),
            };
            let ix = IndexPath::new(next);
            list.set_selected_index(Some(ix), window, cx);
            list.scroll_to_item(ix, ScrollStrategy::Top, window, cx);
        });
    }
}

impl Render for ThemePicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picker = cx.entity();
        let scale = self.scale;
        let muted = cx.theme().muted_foreground;
        // The closed drop-down: the theme in use with its picture, and the caret.
        let swatch = self
            .rows
            .iter()
            .find(|row| row.name == self.current)
            .map(|row| Swatch::new(&row.preview, scale).view());
        let trigger = Button::new("theme-trigger").outline().w_full().child(
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .children(swatch)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(self.current.clone())),
                )
                .child(Icon::new(IconName::ChevronDown).text_color(muted)),
        );
        let list = self.list.clone();
        let search = self.search.clone();
        let (show_light, show_dark) = (self.show_light, self.show_dark);
        let on_open = picker.clone();
        let for_light = picker.clone();
        let for_dark = picker.clone();
        let for_keys = picker;
        Popover::new("theme-picker")
            .open(self.open)
            .appearance(true)
            .p_0()
            .w(px(MENU_WIDTH * scale))
            .track_focus(&search.read(cx).focus_handle(cx))
            .trigger_style(StyleRefinement::default().w_full())
            .on_open_change(move |open, window, cx| {
                let open = *open;
                on_open.update(cx, |picker, cx| picker.set_open(open, window, cx));
            })
            .trigger(trigger)
            .content(move |_, _, cx| {
                let for_light = for_light.clone();
                let for_dark = for_dark.clone();
                let up = for_keys.clone();
                let down = for_keys.clone();
                v_flex()
                    // The list's own key bindings (the arrows) apply in this context; the handlers below move the
                    // highlight because the focus is in the search box, outside the list element.
                    .key_context("List")
                    .on_action(move |_: &gpui_kit::base::actions::SelectUp, window, cx| {
                        up.update(cx, |picker, cx| picker.step(false, window, cx));
                    })
                    .on_action(move |_: &gpui_kit::base::actions::SelectDown, window, cx| {
                        down.update(cx, |picker, cx| picker.step(true, window, cx));
                    })
                    // The two boxes first, then the search box.
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .px_2()
                            .py_1p5()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                Checkbox::new("themes-light")
                                    .label(t("settings.scheme.light"))
                                    .checked(show_light)
                                    .on_click(move |checked: &bool, window, cx| {
                                        let checked = *checked;
                                        for_light.update(cx, |picker, cx| {
                                            picker.show_light = checked;
                                            picker.refilter(window, cx);
                                        });
                                    }),
                            )
                            .child(
                                Checkbox::new("themes-dark")
                                    .label(t("settings.scheme.dark"))
                                    .checked(show_dark)
                                    .on_click(move |checked: &bool, window, cx| {
                                        let checked = *checked;
                                        for_dark.update(cx, |picker, cx| {
                                            picker.show_dark = checked;
                                            picker.refilter(window, cx);
                                        });
                                    }),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&search)
                                        .prefix(
                                            Icon::new(IconName::Search)
                                                .text_color(cx.theme().muted_foreground),
                                        )
                                        .cleanable(true),
                                ),
                            ),
                    )
                    .child(List::new(&list).max_h(px(MENU_LIST_HEIGHT * scale)).p_1())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Preview, SWATCH_EDGE, Swatch, ThemeRow, first_selection, shown_rows, theme_shown};
    use dogr_theme::catalog::{Catalog, PREVIEW_COLOURS};
    use gpui_kit::{Hsla, rgb};

    /// The whole catalog as a theme list.
    fn catalog_rows() -> Vec<ThemeRow> {
        Catalog::new(None)
            .entries()
            .iter()
            .map(|e| ThemeRow {
                name: e.id.clone(),
                preview: e.preview,
                light: e.light,
            })
            .collect()
    }

    #[test]
    fn a_theme_row_carries_a_picture_of_its_colours() {
        // The picture is the theme's own colours, and grows with the interface size.
        let preview = Preview {
            machines: [0xff, 0x00, 0x00],
            spaces: [0x00, 0xff, 0x00],
            pane: [0x00, 0x00, 0xff],
            text: [0x10, 0x20, 0x30],
            colours: [[0x00, 0x80, 0xff]; PREVIEW_COLOURS],
        };
        let swatch = Swatch::new(&preview, 1.4);
        let hsla = |value: u32| -> Hsla { rgb(value).into() };
        assert_eq!(swatch.machines, hsla(0xff0000));
        assert_eq!(swatch.spaces, hsla(0x00ff00));
        assert_eq!(swatch.pane, hsla(0x0000ff));
        assert_eq!(swatch.text, hsla(0x102030));
        assert_eq!(swatch.edge, hsla(0x102030).opacity(SWATCH_EDGE));
        assert!(swatch.colours.iter().all(|c| *c == hsla(0x0080ff)));
        assert!((swatch.scale - 1.4).abs() < 1e-6);
        // Every theme of the catalog has the colours that make the picture.
        assert!(
            catalog_rows()
                .iter()
                .all(|row| row.preview.colours.len() == PREVIEW_COLOURS)
        );
    }

    #[test]
    fn the_light_and_dark_boxes_filter_the_theme_list() {
        // The truth table: one box ticked keeps that kind, both or neither keep everything.
        assert!(theme_shown(true, true, true) && theme_shown(false, true, true));
        assert!(theme_shown(true, false, false) && theme_shown(false, false, false));
        assert!(theme_shown(true, true, false) && !theme_shown(false, true, false));
        assert!(!theme_shown(true, false, true) && theme_shown(false, false, true));

        // On the real catalog: each kind alone is a part of the list, the two together are the whole list, and an
        // unfiltered list keeps the catalog's order.
        let rows = catalog_rows();
        let all = shown_rows(&rows, "", true, true);
        let light = shown_rows(&rows, "", true, false);
        let dark = shown_rows(&rows, "", false, true);
        assert_eq!(all, (0..rows.len()).collect::<Vec<_>>());
        assert_eq!(shown_rows(&rows, "", false, false), all);
        assert!(!light.is_empty() && !dark.is_empty());
        assert_eq!(light.len() + dark.len(), all.len());
        assert!(light.iter().all(|&i| rows[i].light));
        assert!(dark.iter().all(|&i| !rows[i].light));
    }

    #[test]
    fn the_search_and_the_boxes_work_together() {
        let preview = Preview {
            machines: [0; 3],
            spaces: [0; 3],
            pane: [0; 3],
            text: [0; 3],
            colours: [[0; 3]; PREVIEW_COLOURS],
        };
        let row = |name: &str, light: bool| ThemeRow {
            name: name.into(),
            preview,
            light,
        };
        let rows = vec![
            row("Solarized Light", true),
            row("Solarized Dark", false),
            row("Dracula", false),
        ];
        // Capitals and spaces around the words do not matter; a part of a name is enough.
        assert_eq!(shown_rows(&rows, " SOLAR ", true, true), vec![0, 1]);
        assert_eq!(shown_rows(&rows, "dra", true, true), vec![2]);
        // A box and a search together keep only what both allow, in the list's order.
        assert_eq!(shown_rows(&rows, "solar", false, true), vec![1]);
        assert_eq!(shown_rows(&rows, "solar", true, false), vec![0]);
        assert!(shown_rows(&rows, "nothing like it", true, true).is_empty());
    }

    #[test]
    fn the_menu_opens_on_the_theme_in_use() {
        let preview = Preview {
            machines: [0; 3],
            spaces: [0; 3],
            pane: [0; 3],
            text: [0; 3],
            colours: [[0; 3]; PREVIEW_COLOURS],
        };
        let row = |name: &str, light: bool| ThemeRow {
            name: name.into(),
            preview,
            light,
        };
        let rows = vec![row("A", true), row("B", false), row("C", false)];
        // Nothing typed: the theme in use, at its place among the listed rows (here the dark ones B and C).
        let dark = shown_rows(&rows, "", false, true);
        assert_eq!(first_selection(&rows, &dark, "C", ""), Some(1));
        // The theme in use is hidden by the boxes: the first listed row.
        assert_eq!(first_selection(&rows, &dark, "A", ""), Some(0));
        // Something typed: the first match, whatever is in use.
        let found = shown_rows(&rows, "c", true, true);
        assert_eq!(first_selection(&rows, &found, "B", "c"), Some(0));
        // Nothing listed, nothing highlighted.
        assert_eq!(first_selection(&rows, &[], "A", ""), None);
    }
}
