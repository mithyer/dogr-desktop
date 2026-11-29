//! The settings panel: theme, language, interface text scale, terminal text size and which herdr-core the window talks
//! to.
//!
//! The panel only shows and asks. It never changes the app itself: each choice is sent to the window as a
//! [`SettingsEvent`], which applies it, saves it and sends the new state back with [`SettingsPanel::show`]. So there
//! is one place that decides what the settings are (the window), and the panel is a picture of them.
//!
//! Every text is a key of the shared table; file names, paths and the words of an error are shown as they are. The
//! twelve language names are the languages' own names (data, not UI text), the same as the iOS app shows.
// TEST:settings_panel::tests (this file)
use crate::i18n::{LANGUAGES, t, tf};
use crate::palette::Palette;
use crate::settings::{
    MAX_FONT_SIZE, MAX_UI_SCALE, MIN_FONT_SIZE, MIN_UI_SCALE, SYSTEM_LANGUAGE, SessionKind,
    Settings, UI_SCALE_STEP,
};
use dogr_theme::catalog::{PREVIEW_COLOURS, Preview, Problem};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{Disableable, IconName, IndexPath, h_flex, v_flex};
use gpui_kit::*;

/// What the panel tells the window.
pub enum SettingsEvent {
    /// The person picked a theme (its name).
    Theme(String),
    /// The person picked a language: a column name or `system`.
    Language(String),
    /// The person asked for another terminal text size, in points.
    FontSize(f32),
    /// The person asked for another interface scale, in percent.
    UiScale(u32),
    /// The person picked which herdr-core to use.
    Session(SessionKind),
    /// The person asked to read the themes folder again.
    ReloadThemes,
    /// The person asked to start the app again (for a changed session).
    Restart,
}

/// One theme of the list: its name and the few colours that are drawn beside it.
// TEST:settings_panel::tests[a_theme_row_carries_a_picture_of_its_colours]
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
// TEST:settings_panel::tests[the_light_and_dark_boxes_filter_the_theme_list]
fn theme_shown(light: bool, show_light: bool, show_dark: bool) -> bool {
    if show_light == show_dark {
        true
    } else if light {
        show_light
    } else {
        show_dark
    }
}

/// Everything the panel shows. The window builds it from its own state.
#[derive(Clone)]
pub struct PanelState {
    /// The saved choices.
    pub settings: Settings,
    /// The session this run really uses (it can differ from the saved choice until the next start).
    pub session_in_use: SessionKind,
    /// The themes, lightest first, each with the colours drawn beside its name.
    pub themes: Vec<ThemeRow>,
    /// Theme files that could not be used.
    pub problems: Vec<Problem>,
    /// The folder with the person's own themes.
    pub themes_dir: Option<String>,
    /// The folder the settings file is in.
    pub config_dir: Option<String>,
    /// A sentence about the settings file itself (could not be read or saved), verbatim from the app.
    pub notice: Option<String>,
    /// The key caps of the text size shortcuts: larger, smaller, reset.
    pub shortcuts: [String; 3],
}

/// One row of a drop-down: what is kept (`value`) and what is read (`title`).
#[derive(Clone)]
struct Choice {
    /// The theme name or language column.
    value: SharedString,
    /// The words on the row.
    title: SharedString,
    /// The picture of a theme's colours drawn before the words (none for a language).
    swatch: Option<Swatch>,
}

impl Choice {
    /// The content of the row: for a theme the picture of its colours first, then the words.
    ///
    /// The picture comes first because the list gives a row only the width of its content: a picture at the right end
    /// would follow each name at a different place, while at the left end the pictures line up in one column.
    fn row(&self) -> AnyElement {
        let words = self.title.clone();
        match &self.swatch {
            Some(swatch) => h_flex()
                .gap_2()
                .items_center()
                .child(swatch.view())
                .child(div().min_w_0().truncate().child(words))
                .into_any_element(),
            None => words.into_any_element(),
        }
    }
}

impl SearchableListItem for Choice {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    /// The closed drop-down shows the chosen theme with its picture too.
    fn display_title(&self) -> Option<AnyElement> {
        self.swatch.as_ref().map(|_| self.row())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.row()
    }

    fn value(&self) -> &SharedString {
        &self.value
    }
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
const SWATCH_EDGE: f32 = 0.35;

/// A theme's colours as a small picture of the window: two narrow areas and a wide one (the machines column, the spaces
/// column and the terminal, each in its own colour), a small piece of the terminal's text colour in the middle of the
/// wide one, and after them a thin vertical bar for each of a few colours (the accent and six ANSI colours), on the
/// terminal's page colour.
///
/// Every colour is a token of that theme (the picture shows another theme, not the one in use), so none is a literal.
// TEST:settings_panel::tests[a_theme_row_carries_a_picture_of_its_colours]
#[derive(Clone)]
struct Swatch {
    /// The machines column's colour.
    machines: Hsla,
    /// The spaces column's colour.
    spaces: Hsla,
    /// The terminal's page colour.
    pane: Hsla,
    /// The terminal's text colour (the small piece in the middle of the wide area).
    text: Hsla,
    /// The outline, the terminal's text colour made faint.
    edge: Hsla,
    /// The bars, in the order of [`dogr_theme::catalog::PREVIEW_TOKENS`].
    colours: [Hsla; PREVIEW_COLOURS],
    /// The interface size as a factor, so the picture grows with the text around it.
    scale: f32,
}

impl Swatch {
    /// Makes the picture of a theme.
    ///
    /// # Parameters
    /// - `preview`: the theme's colours.
    /// - `scale`: the interface size as a factor (1.0 at 100 percent).
    fn new(preview: &Preview, scale: f32) -> Swatch {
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
    fn view(&self) -> Div {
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

/// The languages' own names, in the order of [`LANGUAGES`].
const ENDONYMS: [&str; 12] = [
    "English",
    "Deutsch",
    "Espa\u{f1}ol",
    "\u{d55c}\u{ad6d}\u{c5b4}",
    "\u{65e5}\u{672c}\u{8a9e}",
    "\u{7b80}\u{4f53}\u{4e2d}\u{6587}",
    "\u{7e41}\u{9ad4}\u{4e2d}\u{6587}",
    "\u{420}\u{443}\u{441}\u{441}\u{43a}\u{438}\u{439}",
    "Italiano",
    "Fran\u{e7}ais",
    "Portugu\u{ea}s",
    "T\u{fc}rk\u{e7}e",
];

/// The rows of the language drop-down: "System" (in the language in use), then each language by its own name.
///
/// # Returns
/// Thirteen rows; the first has the value `system`.
// TEST:settings_panel::tests[the_language_rows_cover_every_column]
fn language_choices() -> Vec<Choice> {
    let mut rows = vec![Choice {
        value: SYSTEM_LANGUAGE.into(),
        title: t("settings.language.system"),
        swatch: None,
    }];
    rows.extend(LANGUAGES.iter().zip(ENDONYMS).map(|(code, name)| Choice {
        value: (*code).into(),
        title: name.into(),
        swatch: None,
    }));
    rows
}

/// The position of a value among rows.
///
/// # Parameters
/// - `rows`: the rows of a drop-down.
/// - `value`: what is kept for the chosen row.
///
/// # Returns
/// The index of the row, or `None` when no row has that value.
fn position(rows: &[Choice], value: &str) -> Option<IndexPath> {
    rows.iter()
        .position(|r| r.value.as_ref() == value)
        .map(IndexPath::new)
}

/// The panel.
pub struct SettingsPanel {
    /// The colours of the theme.
    palette: Palette,
    /// What is shown.
    state: PanelState,
    /// Whether the "Light" box above the theme list is ticked (in memory only: a reopened panel starts with both ticked).
    show_light: bool,
    /// Whether the "Dark" box above the theme list is ticked.
    show_dark: bool,
    /// The theme drop-down (searchable: there are hundreds of themes).
    themes: Entity<SelectState<gpui_kit::component::select::SearchableVec<Choice>>>,
    /// The language drop-down.
    languages: Entity<SelectState<gpui_kit::component::select::SearchableVec<Choice>>>,
}

impl EventEmitter<SettingsEvent> for SettingsPanel {}

impl SettingsPanel {
    /// Builds the panel.
    ///
    /// # Parameters
    /// - `state`: what to show.
    /// - `palette`: the colours.
    /// - `window`: the window (the drop-downs need it).
    /// - `cx`: the panel's context.
    pub fn new(
        state: PanelState,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme_rows = Self::theme_choices(&state, true, true);
        let theme_at = position(&theme_rows, &state.settings.theme);
        let themes = cx.new(|cx| {
            SelectState::new(
                gpui_kit::component::select::SearchableVec::new(theme_rows),
                theme_at,
                window,
                cx,
            )
            .searchable(true)
        });
        cx.subscribe_in(
            &themes,
            window,
            |_,
             _,
             event: &SelectEvent<gpui_kit::component::select::SearchableVec<Choice>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    cx.emit(SettingsEvent::Theme(value.to_string()));
                }
            },
        )
        .detach();
        let language_rows = language_choices();
        let language_at = position(&language_rows, &state.settings.language);
        let languages = cx.new(|cx| {
            SelectState::new(
                gpui_kit::component::select::SearchableVec::new(language_rows),
                language_at,
                window,
                cx,
            )
        });
        cx.subscribe_in(
            &languages,
            window,
            |_,
             _,
             event: &SelectEvent<gpui_kit::component::select::SearchableVec<Choice>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    cx.emit(SettingsEvent::Language(value.to_string()));
                }
            },
        )
        .detach();
        SettingsPanel {
            palette,
            state,
            show_light: true,
            show_dark: true,
            themes,
            languages,
        }
    }

    /// The rows of the theme drop-down.
    ///
    /// # Parameters
    /// - `state`: what the panel shows (the themes and the interface size).
    /// - `show_light`: whether the "Light" box is ticked.
    /// - `show_dark`: whether the "Dark" box is ticked.
    fn theme_choices(state: &PanelState, show_light: bool, show_dark: bool) -> Vec<Choice> {
        let scale = state.settings.ui_factor();
        state
            .themes
            .iter()
            .filter(|row| theme_shown(row.light, show_light, show_dark))
            .map(|row| Choice {
                value: row.name.clone().into(),
                title: row.name.clone().into(),
                swatch: Some(Swatch::new(&row.preview, scale)),
            })
            .collect()
    }

    /// Shows a new state: after a choice was applied, a theme list was read again or the language changed.
    ///
    /// # Parameters
    /// - `state`: what to show.
    /// - `palette`: the colours (they change with the theme).
    /// - `window`: the window (the drop-downs need it).
    /// - `cx`: the panel's context.
    pub fn show(
        &mut self,
        state: PanelState,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette = palette;
        let theme_rows = Self::theme_choices(&state, self.show_light, self.show_dark);
        let theme_at = position(&theme_rows, &state.settings.theme);
        self.themes.update(cx, |select, cx| {
            // The strips are drawn at the interface size, so a change of that size rebuilds the rows too.
            if state.themes != self.state.themes
                || state.settings.ui_scale != self.state.settings.ui_scale
            {
                select.set_items(
                    gpui_kit::component::select::SearchableVec::new(theme_rows),
                    window,
                    cx,
                );
            }
            select.set_selected_index(theme_at, window, cx);
        });
        // The rows are rebuilt every time: the first one ("System") is a text of the language in use.
        let language_rows = language_choices();
        let language_at = position(&language_rows, &state.settings.language);
        self.languages.update(cx, |select, cx| {
            select.set_items(
                gpui_kit::component::select::SearchableVec::new(language_rows),
                window,
                cx,
            );
            select.set_selected_index(language_at, window, cx);
        });
        self.state = state;
        cx.notify();
    }

    /// Builds the theme list again after the "Light" or "Dark" box changed.
    ///
    /// The theme in use may be filtered out; then the drop-down has no chosen row and shows its name as a placeholder.
    ///
    /// # Parameters
    /// - `window`: the window (the drop-down needs it).
    /// - `cx`: the panel's context.
    fn refilter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = Self::theme_choices(&self.state, self.show_light, self.show_dark);
        let at = position(&rows, &self.state.settings.theme);
        self.themes.update(cx, |select, cx| {
            select.set_items(
                gpui_kit::component::select::SearchableVec::new(rows),
                window,
                cx,
            );
            select.set_selected_index(at, window, cx);
        });
        cx.notify();
    }

    /// A heading of a section.
    ///
    /// # Parameters
    /// - `text`: the heading (a translated text).
    fn heading(&self, text: SharedString) -> Div {
        div()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(self.palette.foreground)
            .child(text)
    }

    /// A small quiet line under a control.
    ///
    /// # Parameters
    /// - `text`: the words.
    fn hint(&self, text: SharedString) -> Div {
        div().text_xs().text_color(self.palette.muted).child(text)
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette.clone();
        let state = self.state.clone();
        let size = state.settings.font_size;
        // Appearance: the theme, the folder for the person's own, the files that could not be used.
        let appearance = v_flex()
            .gap_2()
            .child(self.heading(t("theme.title")))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div().flex_1().child(
                            Select::new(&self.themes)
                                // Shown only when the filter hides the theme in use.
                                .placeholder(SharedString::from(state.settings.theme.clone()))
                                .search_placeholder(t("theme.search"))
                                .menu_max_h(px(320.0))
                                .empty(|_, _| t("theme.empty").into_any_element()),
                        ),
                    )
                    .child(
                        Button::new("themes-reload")
                            .label(t("theme.reload"))
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ReloadThemes)),
                            ),
                    ),
            )
            // Light and Dark: tick one to list only that kind, both (or neither) to list all.
            .child(
                h_flex()
                    .gap_4()
                    .items_center()
                    .child(
                        Checkbox::new("themes-light")
                            .label(t("settings.scheme.light"))
                            .checked(self.show_light)
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                this.show_light = *checked;
                                this.refilter(window, cx);
                            })),
                    )
                    .child(
                        Checkbox::new("themes-dark")
                            .label(t("settings.scheme.dark"))
                            .checked(self.show_dark)
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                this.show_dark = *checked;
                                this.refilter(window, cx);
                            })),
                    ),
            )
            .children(
                state
                    .themes_dir
                    .as_ref()
                    .map(|dir| self.hint(tf("desktop.settings.theme.folder", &[dir]))),
            )
            .children((!state.problems.is_empty()).then(|| {
                v_flex()
                    .gap_1()
                    .child(self.hint(t("theme.problems")))
                    .children(state.problems.iter().map(|problem| {
                        div()
                            .text_xs()
                            .text_color(p.blocked)
                            .child(SharedString::from(format!(
                                "{}: {}",
                                problem.file, problem.reason
                            )))
                    }))
            }));
        let language = v_flex()
            .gap_2()
            .child(self.heading(t("settings.language.title")))
            .child(Select::new(&self.languages).menu_max_h(px(320.0)));
        // The scale of the interface text, a step of 10 % at a time.
        let scale = state.settings.ui_scale;
        let ui_scale = v_flex()
            .gap_2()
            .child(self.heading(t("desktop.settings.uiScale.title")))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("ui-smaller")
                            .icon(IconName::Minus)
                            .disabled(scale <= MIN_UI_SCALE)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SettingsEvent::UiScale(
                                    scale.saturating_sub(UI_SCALE_STEP),
                                ));
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(48.0))
                            .flex()
                            .justify_center()
                            .text_color(p.foreground)
                            .child(SharedString::from(format!("{scale}%"))),
                    )
                    .child(
                        Button::new("ui-larger")
                            .icon(IconName::Plus)
                            .disabled(scale >= MAX_UI_SCALE)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SettingsEvent::UiScale(scale + UI_SCALE_STEP));
                            })),
                    ),
            )
            .child(self.hint(t("desktop.settings.uiScale.hint")));
        let text_size = v_flex()
            .gap_2()
            .child(self.heading(t("desktop.settings.terminalSize.title")))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("font-smaller")
                            .icon(IconName::Minus)
                            .disabled(size <= MIN_FONT_SIZE)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SettingsEvent::FontSize(size - 1.0));
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(40.0))
                            .flex()
                            .justify_center()
                            .text_color(p.foreground)
                            .child(SharedString::from(format!("{size:.0}"))),
                    )
                    .child(
                        Button::new("font-larger")
                            .icon(IconName::Plus)
                            .disabled(size >= MAX_FONT_SIZE)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SettingsEvent::FontSize(size + 1.0));
                            })),
                    ),
            )
            .child(self.hint(tf(
                "desktop.settings.size.hint",
                &[
                    &state.shortcuts[0],
                    &state.shortcuts[1],
                    &state.shortcuts[2],
                ],
            )));
        let chosen = state.settings.session;
        let session = v_flex()
            .gap_2()
            .child(self.heading(t("desktop.settings.session.title")))
            .child(
                RadioGroup::vertical("session")
                    .selected_index(Some(match chosen {
                        SessionKind::Temporary => 0,
                        SessionKind::Own => 1,
                    }))
                    .child(
                        Radio::new("session-temporary")
                            .label(t("desktop.settings.session.temporary")),
                    )
                    .child(Radio::new("session-own").label(t("desktop.settings.session.own")))
                    .on_click(cx.listener(|_, index: &usize, _, cx| {
                        cx.emit(SettingsEvent::Session(if *index == 1 {
                            SessionKind::Own
                        } else {
                            SessionKind::Temporary
                        }));
                    })),
            )
            .child(match chosen {
                SessionKind::Temporary => self.hint(t("desktop.settings.session.temporary.hint")),
                SessionKind::Own => self
                    .hint(t("desktop.settings.session.own.hint"))
                    .text_color(p.blocked),
            })
            .children((chosen != state.session_in_use).then(|| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(p.foreground)
                            .child(t("desktop.settings.restart.notice")),
                    )
                    .child(
                        Button::new("restart")
                            .primary()
                            .label(t("desktop.settings.restart.action"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Restart))),
                    )
            }));
        // Only the content: the pop window (`pop_window.rs`) draws the border, the background, the scroll and the arrow,
        // and closes on a click outside or Esc, so there is no "Done" button.
        v_flex()
            .gap_4()
            .p_4()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("settings.title")),
            )
            .children(state.notice.as_ref().map(|notice| {
                div()
                    .text_xs()
                    .text_color(p.blocked)
                    .child(SharedString::from(notice.clone()))
            }))
            .child(appearance)
            .child(language)
            .child(ui_scale)
            .child(text_size)
            .child(session)
            .children(
                state
                    .config_dir
                    .as_ref()
                    .map(|dir| self.hint(tf("desktop.settings.configPath", &[dir]))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ENDONYMS, PanelState, SWATCH_EDGE, SettingsPanel, Swatch, ThemeRow, language_choices,
        position, theme_shown,
    };
    use crate::i18n::LANGUAGES;
    use crate::settings::{SYSTEM_LANGUAGE, SessionKind, Settings};
    use dogr_theme::catalog::{Catalog, PREVIEW_COLOURS, Preview};
    use gpui_kit::{Hsla, rgb};

    #[test]
    fn the_language_rows_cover_every_column() {
        let rows = language_choices();
        // "System" first, then one row for each language of the table, in table order.
        assert_eq!(rows.len(), LANGUAGES.len() + 1);
        assert_eq!(rows[0].value.as_ref(), SYSTEM_LANGUAGE);
        for (row, code) in rows[1..].iter().zip(LANGUAGES) {
            assert_eq!(row.value.as_ref(), code);
            assert!(!row.title.is_empty());
        }
        assert_eq!(ENDONYMS.len(), LANGUAGES.len());
    }

    #[test]
    fn a_value_is_found_among_the_rows() {
        let rows = language_choices();
        assert_eq!(position(&rows, "system").map(|p| p.row), Some(0));
        assert_eq!(position(&rows, "zh-TW").map(|p| p.row), Some(7));
        assert!(position(&rows, "xx").is_none());
    }

    /// A state with the whole catalog as its theme list.
    fn state_with_the_catalog(ui_scale: u32) -> PanelState {
        let catalog = Catalog::new(None);
        PanelState {
            settings: Settings {
                ui_scale,
                ..Settings::default()
            },
            session_in_use: SessionKind::Temporary,
            themes: catalog
                .entries()
                .iter()
                .map(|e| ThemeRow {
                    name: e.id.clone(),
                    preview: e.preview,
                    light: e.light,
                })
                .collect(),
            problems: Vec::new(),
            themes_dir: None,
            config_dir: None,
            notice: None,
            shortcuts: Default::default(),
        }
    }

    #[test]
    fn a_theme_row_carries_a_picture_of_its_colours() {
        let state = state_with_the_catalog(100);
        let rows = SettingsPanel::theme_choices(&state, true, true);
        // One row per theme, in the list's order, each with a picture; the languages have none.
        assert_eq!(rows.len(), state.themes.len());
        assert!(rows.iter().all(|r| r.swatch.is_some()));
        assert!(language_choices().iter().all(|r| r.swatch.is_none()));
        assert_eq!(rows[0].value.as_ref(), state.themes[0].name);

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
        let bigger = SettingsPanel::theme_choices(&state_with_the_catalog(140), true, true);
        assert!((bigger[0].swatch.as_ref().expect("picture").scale - 1.4).abs() < 1e-6);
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
        let state = state_with_the_catalog(100);
        let all = SettingsPanel::theme_choices(&state, true, true);
        let light = SettingsPanel::theme_choices(&state, true, false);
        let dark = SettingsPanel::theme_choices(&state, false, true);
        assert_eq!(all.len(), state.themes.len());
        assert_eq!(
            SettingsPanel::theme_choices(&state, false, false).len(),
            all.len()
        );
        assert!(!light.is_empty() && !dark.is_empty());
        assert_eq!(light.len() + dark.len(), all.len());
        let kind = |name: &str| {
            state
                .themes
                .iter()
                .find(|r| r.name == name)
                .expect("listed")
                .light
        };
        assert!(light.iter().all(|r| kind(r.value.as_ref())));
        assert!(dark.iter().all(|r| !kind(r.value.as_ref())));
        // A filtered-out theme has no row, so the drop-down has nothing chosen and falls back to its placeholder.
        let in_use = dark[0].value.to_string();
        assert!(position(&light, &in_use).is_none());
        assert!(position(&dark, &in_use).is_some());
    }
}
