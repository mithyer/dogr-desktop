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
use dogr_theme::catalog::Problem;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{Disableable, IndexPath, h_flex, v_flex};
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

/// Everything the panel shows. The window builds it from its own state.
#[derive(Clone)]
pub struct PanelState {
    /// The saved choices.
    pub settings: Settings,
    /// The session this run really uses (it can differ from the saved choice until the next start).
    pub session_in_use: SessionKind,
    /// The names of the themes, lightest first.
    pub themes: Vec<String>,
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
}

impl SearchableListItem for Choice {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &SharedString {
        &self.value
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
    }];
    rows.extend(LANGUAGES.iter().zip(ENDONYMS).map(|(code, name)| Choice {
        value: (*code).into(),
        title: name.into(),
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
        let theme_rows = Self::theme_choices(&state);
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
            themes,
            languages,
        }
    }

    /// The rows of the theme drop-down.
    ///
    /// # Parameters
    /// - `state`: what the panel shows (the theme names).
    fn theme_choices(state: &PanelState) -> Vec<Choice> {
        state
            .themes
            .iter()
            .map(|name| Choice {
                value: name.clone().into(),
                title: name.clone().into(),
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
        let theme_rows = Self::theme_choices(&state);
        let theme_at = position(&theme_rows, &state.settings.theme);
        self.themes.update(cx, |select, cx| {
            if state.themes != self.state.themes {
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
                            .label(t("settings.fontSize.smaller"))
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
                            .label(t("settings.fontSize.larger"))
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
                            .label(t("settings.fontSize.smaller"))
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
                            .label(t("settings.fontSize.larger"))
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
    use super::{ENDONYMS, language_choices, position};
    use crate::i18n::LANGUAGES;
    use crate::settings::SYSTEM_LANGUAGE;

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
}
