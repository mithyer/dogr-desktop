//! The settings panel: theme, language, interface text scale, terminal text size, the backends installed on this
//! computer (and the steps to give each of them Full Disk Access), and the look for a newer Dogr. (Which core session a machine card belongs to is no setting any more: each
//! card names its session in its details, and the add page makes one card per session.)
//!
//! The panel only shows and asks. It never changes the app itself: each choice is sent to the window as a
//! [`SettingsEvent`], which applies it, saves it and sends the new state back with [`SettingsPanel::show`]. So there
//! is one place that decides what the settings are (the window), and the panel is a picture of them.
//!
//! Every text is a key of the shared table; file names, paths and the words of an error are shown as they are. The
//! twelve language names are the languages' own names (data, not UI text), the same as the iOS app shows.
// TEST:settings_panel::tests (this file)
use crate::access_buttons::access_buttons;
use crate::access_toast::{self, DiskRow};
use crate::app_install::{Install, Problem as InstallProblem, Step as InstallStep};
use crate::app_update::{Problem as AppProblem, Status as AppUpdate};
use crate::backends::{Current, Row};
use crate::commander_settings::{
    Change, CommanderPage, CommanderSettings, Found, Limit, ModelChoice,
    Problem as CommanderProblem, Seat, raised, with_model, without,
};
use crate::dgrs_tool::{self, LinkState};
use crate::i18n::{LANGUAGES, t, tf};
use crate::notify::{self, Field, Rules};
use crate::palette::Palette;
use crate::session::{CoreUpdate, CoreVersions, Upgrade, can_update};
use crate::settings::{
    HAS_CTRL_V_PASTE_SWITCH, MAX_FONT_SIZE, MAX_UI_SCALE, MIN_FONT_SIZE, MIN_UI_SCALE,
    SYSTEM_LANGUAGE, Settings, UI_SCALE_STEP,
};
use crate::setup::Failure;
use crate::theme_picker::{ThemePicker, ThemePickerEvent};
use crate::version_note::{self, ServerNote};
use dogr_shell::{BackendKind, ScopedMachineId};
use dogr_theme::catalog::Problem;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, IconName, IndexPath, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

// The themes of the list are described in the picker's module; the window builds them.
pub use crate::theme_picker::ThemeRow;

/// What the panel tells the window.
pub enum SettingsEvent {
    /// The person picked a theme (its name).
    Theme(String),
    /// The person picked a language: a column name or `system`.
    Language(String),
    /// The person asked for another terminal text size, in points.
    FontSize(f32),
    /// The person changed whether plain Ctrl+V pastes in Windows terminals.
    CtrlVPastes(bool),
    /// The person changed whether small pictures show beside an agent's `read` lines.
    ReadPictures(bool),
    /// The person asked for another interface scale, in percent.
    UiScale(u32),
    /// The person changed the notification rules (the whole new set; the window keeps it tidy and saves it).
    Notify(Rules),
    /// The person typed the default parent folder of new worktrees (trimmed, and one the machine would take: see
    /// [`crate::settings::clean_worktree_parent`]; empty means the built-in place).
    WorktreeParent(String),
    /// The person asked to read the themes folder again.
    ReloadThemes,
    /// The person opened the commander's page or asked to read its settings again.
    ReadCommander,
    /// The person changed the settings of the commander.
    ChangeCommander(Change),
    /// The person asked to install a backend that is not on this computer (a button of the backends table). The window
    /// downloads and checks it, then looks again ([`crate::backends`]).
    InstallBackend(BackendKind),
    /// The person asked to update a backend now (the update button of the backends table or of the reminder: `hc update` for
    /// herdr-core, `dgrn update` for dogr-backend; the window starts again when it worked).
    UpdateBackend(BackendKind),
    /// The person asked to look for a newer Dogr now (works while the automatic look is off).
    CheckUpdate,
    /// The person switched the automatic look for a newer Dogr on or off.
    UpdateCheck(bool),
    /// The person switched checking for preview updates on or off.
    UpdatePreview(bool),
    /// The person asked to open the release page of the newer Dogr that was found.
    OpenRelease,
    /// The "What's new" button: open the page of the desktop app's release notes on the web site.
    OpenWhatsNew,
    /// The person asked to install the newer Dogr that was found: download it, check it and keep it ready.
    InstallUpdate,
    /// The person asked to download the newer Dogr directly in their browser (when in-app install is unavailable).
    DownloadUpdate,
    /// The person asked to finish the install now: replace the app and start it again.
    FinishUpdate,
}

/// Everything the panel shows. The window builds it from its own state.
#[derive(Clone)]
pub struct PanelState {
    /// The saved choices.
    pub settings: Settings,
    /// Whether this run is tied to a temporary scratch core (`DOGR_SESSION=scratch`): its core runs from the installed
    /// `hc`, so the page offers no update for it.
    pub scratch: bool,
    /// The version of herdr-core the window is connected to, the recommended one, and what the start did about it.
    pub core: CoreVersions,
    /// What the "Update now" button of herdr-core is doing.
    pub core_update: CoreUpdate,
    /// What the "Update now" button of dogr-backend is doing.
    pub backend_update: CoreUpdate,
    /// The lines of the backends table (recommended version, current version or the install button of each backend).
    pub backends: Vec<Row>,
    /// Why the last install or update from the table did not work, with the backend it was for.
    pub backends_failure: Option<(BackendKind, crate::backends::Step, Failure)>,
    /// The Rex servers that run an older version than the one the library was tested with (`version_note`); empty when
    /// none is. The page only tells; a Rex server is updated where it runs.
    pub servers: Vec<ServerNote>,
    /// The backends of the Full Disk Access section (`crate::access_toast::disk_rows`); empty off macOS, which leaves
    /// the section out.
    pub disk: Vec<DiskRow>,
    /// The backend the section's drop-down starts on: the one of the machine chosen in the window.
    pub disk_default: BackendKind,
    /// The settings of the commander of the chosen machine.
    pub commander: CommanderPage,
    /// What the app knows about a newer Dogr (`crate::app_update`); `None` on a system that has no update file, where
    /// the section is left out.
    pub app_update: Option<AppUpdate>,
    /// What the install of the newer Dogr is doing; `None` while nothing was started.
    pub app_install: Option<Install>,
    /// Whether this copy can replace itself (it runs from an app folder); without it the section offers the release
    /// page only.
    pub can_install: bool,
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

/// The command that updates herdr-core by hand (shown as it is typed, never translated).
const MANUAL_UPDATE: &str = "hc update";

/// The command that updates dogr-backend by hand (shown as it is typed, never translated).
const MANUAL_UPDATE_DGRN: &str = "dgrn update";

/// The pages of the settings, in the order of the tab bar under the title.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    /// Theme, language and the size of the interface.
    #[default]
    General,
    /// Text size, pasting, pictures beside `read` lines and the folder of new worktrees.
    Terminal,
    /// What a finished agent says in a system notification.
    Notifications,
    /// Which herdr-core to use, the table of backends (recommended and current version, install), updates of herdr-core,
    /// whether macOS gives each backend Full Disk Access (a drop-down picks the backend), and the `dgrs` command.
    Backends,
    /// The models and limits of the commander and its agents on the chosen machine.
    Commander,
    /// Updates of Dogr itself and where the settings file is.
    About,
}

impl SettingsTab {
    /// Every page, in the order of the tab bar.
    pub const ALL: [SettingsTab; 6] = [
        SettingsTab::General,
        SettingsTab::Terminal,
        SettingsTab::Notifications,
        SettingsTab::Backends,
        SettingsTab::Commander,
        SettingsTab::About,
    ];

    /// The text key of the tab's label.
    ///
    /// # Returns
    /// A key of `resources/strings.csv`.
    // TEST:settings_panel::tests[every_tab_has_a_label_and_a_place]
    pub fn key(self) -> &'static str {
        match self {
            SettingsTab::General => "desktop.settings.tab.general",
            SettingsTab::Terminal => "desktop.settings.tab.terminal",
            SettingsTab::Notifications => "desktop.settings.tab.notifications",
            SettingsTab::Backends => "desktop.settings.tab.backends",
            SettingsTab::Commander => "desktop.settings.tab.commander",
            SettingsTab::About => "desktop.settings.tab.about",
        }
    }

    /// The place of the page in the tab bar.
    ///
    /// # Returns
    /// The index into [`SettingsTab::ALL`].
    // TEST:settings_panel::tests[every_tab_has_a_label_and_a_place]
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }
}

/// The text shown for a version: the version itself, or a dash when the core did not say.
///
/// # Parameters
/// - `version`: the version text of the core (empty when unknown).
// TEST:settings_panel::tests[the_core_section_names_what_the_start_did]
fn shown_version(version: &str) -> String {
    if version.is_empty() {
        "\u{2013}".to_owned()
    } else {
        version.to_owned()
    }
}

/// The words of the failure of the start to update herdr-core, or `None` when the start did not fail. The other outcomes
/// of the start (updated, not needed, skipped) need no sentence: the table shows the version that runs.
///
/// # Parameters
/// - `upgrade`: what the start did about a core older than the recommended version.
///
/// # Returns
/// What the computer said when the update failed.
// TEST:settings_panel::tests[the_core_section_names_what_the_start_did]
fn start_failure(upgrade: &Upgrade) -> Option<&str> {
    match upgrade {
        Upgrade::Failed { message } => Some(message),
        Upgrade::NotNeeded | Upgrade::Upgraded { .. } | Upgrade::Skipped => None,
    }
}

/// The sentence of the updates section: the key of its text, the value it holds, and whether it is a failure.
///
/// # Parameters
/// - `status`: what the app knows about a newer Dogr.
///
/// # Returns
/// `None` while no look was made (the section then shows only its buttons).
// TEST:settings_panel::tests[the_update_section_says_what_the_look_found]
pub(crate) fn update_note(status: &AppUpdate) -> Option<(&'static str, Option<String>, bool)> {
    match status {
        AppUpdate::Idle => None,
        AppUpdate::Checking => Some(("desktop.settings.update.checking", None, false)),
        AppUpdate::UpToDate => Some(("desktop.settings.update.upToDate", None, false)),
        AppUpdate::Available(offer) => Some((
            "desktop.settings.update.available",
            Some(offer.shown_version()),
            false,
        )),
        AppUpdate::Failed(AppProblem::Fetch(why)) => Some((
            "desktop.settings.update.error.fetch",
            Some(why.clone()),
            true,
        )),
        AppUpdate::Failed(AppProblem::Invalid) => {
            Some(("desktop.settings.update.error.invalid", None, true))
        }
        AppUpdate::Failed(AppProblem::TooNew) => {
            Some(("desktop.settings.update.error.tooNew", None, true))
        }
    }
}

/// The sentence of the updates section while an install runs, waits or has failed: the key of its text, the value it
/// holds, and whether it is a failure. It takes the place of [`update_note`].
///
/// # Parameters
/// - `install`: what the install is doing.
// TEST:settings_panel::tests[the_install_says_what_it_is_doing]
pub(crate) fn install_note(install: &Install) -> (&'static str, Option<String>, bool) {
    match install {
        Install::Working(InstallStep::Downloading, version) => (
            "desktop.settings.update.working.download",
            Some(crate::about::short_version(version)),
            false,
        ),
        Install::Working(InstallStep::Checking, version) => (
            "desktop.settings.update.working.check",
            Some(crate::about::short_version(version)),
            false,
        ),
        Install::Ready(staged) => (
            "desktop.settings.update.ready",
            Some(crate::about::short_version(&staged.version)),
            false,
        ),
        Install::Failed(InstallProblem::Download(why)) => (
            "desktop.settings.update.error.download",
            Some(why.clone()),
            true,
        ),
        Install::Failed(InstallProblem::Damaged) => {
            ("desktop.settings.update.error.damaged", None, true)
        }
        Install::Failed(InstallProblem::Unpack) => {
            ("desktop.settings.update.error.unpack", None, true)
        }
        Install::Failed(InstallProblem::NotTrusted) => {
            ("desktop.settings.update.error.untrusted", None, true)
        }
        Install::Failed(InstallProblem::NotHere) => {
            ("desktop.settings.update.error.notHere", None, true)
        }
        Install::Failed(InstallProblem::Swap(why)) => (
            "desktop.settings.update.error.swap",
            Some(why.clone()),
            true,
        ),
    }
}

/// One row of a drop-down: what is kept (`value`) and what is read (`title`).
#[derive(Clone)]
struct Choice {
    /// The language column.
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

/// The rows of the Full Disk Access drop-down: the backends, named as the backends table names them.
///
/// # Returns
/// Three rows, in the order of [`access_toast::DISK_KINDS`]; a row's value is [`access_toast::kind_value`].
// TEST:access_toast::tests[every_backend_has_a_label_a_name_and_a_distinct_choice_value]
fn disk_choices() -> Vec<Choice> {
    access_toast::DISK_KINDS
        .iter()
        .map(|kind| Choice {
            value: access_toast::kind_value(*kind).into(),
            title: access_toast::kind_label(*kind).into(),
        })
        .collect()
}

/// The rows of the drop-down that says for whom a model is added.
fn seat_choices() -> Vec<Choice> {
    Seat::ALL
        .iter()
        .map(|seat| Choice {
            value: seat.name().into(),
            title: seat_label(*seat),
        })
        .collect()
}

/// What the commander's page says when the settings could not be read or changed.
///
/// # Parameters
/// - `why`: what went wrong.
/// - `machine`: the machine's name.
fn problem_text(why: &CommanderProblem, machine: &str) -> SharedString {
    let key = match why {
        // In the words of the program or its shell.
        CommanderProblem::Said(text) => return SharedString::from(text.clone()),
        CommanderProblem::TimedOut => "desktop.settings.commander.timedOut",
        CommanderProblem::Silent => "desktop.settings.commander.silent",
        CommanderProblem::Unreadable => "desktop.settings.commander.unreadable",
    };
    tf(key, &[&machine])
}

/// The name of a seat on the page.
fn seat_label(seat: Seat) -> SharedString {
    t(match seat {
        Seat::Commander => "desktop.settings.commander.role.commander",
        Seat::Planner => "desktop.settings.commander.role.planner",
        Seat::Coder => "desktop.settings.commander.role.coder",
        Seat::Debugger => "desktop.settings.commander.role.debugger",
    })
}

/// The rows of the drop-downs with the models and with the thinking levels; the first level is pi's own default. Models and
/// levels are names of pi and shown as they are.
fn model_and_level_choices(page: &CommanderPage) -> (Vec<Choice>, Vec<Choice>) {
    let row = |name: &String| Choice {
        value: name.clone().into(),
        title: name.clone().into(),
    };
    let mut levels = vec![Choice {
        value: "".into(),
        title: t("desktop.settings.commander.defaultThinking"),
    }];
    let Found::Ready(found) = &page.found else {
        return (Vec::new(), levels);
    };
    levels.extend(found.levels.iter().map(row));
    (found.models.iter().map(row).collect(), levels)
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

/// Looks at the person's link to `dgrs` ([`dgrs_tool::person_state`]); a few file calls, made only when the panel is built
/// or shown again.
fn look_at_dgrs() -> LinkState {
    match dgrs_tool::home_and_exe() {
        Some((home, exe)) => dgrs_tool::person_state(Some(&home), Some(&exe)),
        None => LinkState::Unavailable,
    }
}

/// Why the last change of the person's `dgrs` link failed, stored so the panel translates every cause instead of showing
/// a literal sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DgrFailure {
    /// Something other than a link to Dogr sits at `~/.local/bin/dgrs`.
    Blocked,
    /// An I/O error with its system kind text.
    Io(String),
}

/// Turns a link change outcome into a panel failure; `Unavailable` hides the whole section through `look_at_dgrs`.
///
/// # Parameters
/// - `result`: what `install_person_link` or `remove_person_link` returned.
// TEST:settings_panel::tests[the_dgrs_section_follows_the_link_state_and_translates_failures]
fn dgrs_failure_of(result: Result<(), dgrs_tool::LinkError>) -> Option<DgrFailure> {
    match result {
        Ok(()) | Err(dgrs_tool::LinkError::Unavailable) => None,
        Err(dgrs_tool::LinkError::Blocked) => Some(DgrFailure::Blocked),
        Err(dgrs_tool::LinkError::Io(error)) => Some(DgrFailure::Io(error.kind().to_string())),
    }
}

/// What the settings' `dgrs` section shows for the link state and the last failure.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DgrPlan {
    /// Translation key for the status line under the hint.
    status_key: &'static str,
    /// Optional target path shown as the second placeholder after `~/.local/bin/dgrs`.
    target: Option<String>,
    /// Whether the status line itself is drawn in the failure colour (when a click found it blocked).
    status_blocked: bool,
    /// Translation key for the make or repoint button, when offered.
    make_key: Option<&'static str>,
    /// Whether the remove button is offered.
    remove: bool,
    /// Optional extra failure line: `(translation_key, placeholder_arg)`.
    failure: Option<(&'static str, String)>,
}

/// Plans what the `dgrs` section shows for a link state and optional failure.
///
/// # Parameters
/// - `state`: what is at `~/.local/bin/dgrs`.
/// - `failure`: the last failure from clicking a link button, if any.
///
/// # Returns
/// `None` when links are not offered (`Unavailable`), else the keys and buttons to draw.
// TEST:settings_panel::tests[the_dgrs_section_follows_the_link_state_and_translates_failures]
fn dgrs_plan(state: &LinkState, failure: Option<&DgrFailure>) -> Option<DgrPlan> {
    let (status_key, target, make_key, remove) = match state {
        LinkState::Unavailable => return None,
        LinkState::Missing => (
            "desktop.settings.dgrs.missing",
            None,
            Some("desktop.settings.dgrs.link"),
            false,
        ),
        LinkState::Linked => ("desktop.settings.dgrs.linked", None, None, true),
        LinkState::Other(target) => (
            "desktop.settings.dgrs.other",
            Some(target.display().to_string()),
            Some("desktop.settings.dgrs.relink"),
            true,
        ),
        LinkState::Dangling(target) => (
            "desktop.settings.dgrs.dangling",
            Some(target.display().to_string()),
            Some("desktop.settings.dgrs.relink"),
            true,
        ),
        // The person's own file or link: said, and left alone (no button).
        LinkState::Blocked => ("desktop.settings.dgrs.blocked", None, None, false),
    };
    let (status_blocked, failure) = match failure {
        None => (false, None),
        // Avoid repeating the same blocked sentence twice when the state line already explains it.
        Some(DgrFailure::Blocked) if matches!(state, LinkState::Blocked) => (true, None),
        Some(DgrFailure::Blocked) => (
            false,
            Some((
                "desktop.settings.dgrs.blocked",
                dgrs_tool::PERSON_LINK_TEXT.to_owned(),
            )),
        ),
        Some(DgrFailure::Io(why)) => (false, Some(("desktop.settings.dgrs.failed", why.clone()))),
    };
    Some(DgrPlan {
        status_key,
        target,
        status_blocked,
        make_key,
        remove,
        failure,
    })
}

/// The panel.
pub struct SettingsPanel {
    /// The colours of the theme.
    palette: Palette,
    /// What is shown.
    state: PanelState,
    /// The theme drop-down (searchable: there are hundreds of themes; its open menu has the Light and Dark boxes).
    themes: Entity<ThemePicker>,
    /// The language drop-down.
    languages: Entity<SelectState<gpui_kit::component::select::SearchableVec<Choice>>>,
    /// The drop-down of the Full Disk Access section: which backend the section speaks about.
    disk_kinds: Entity<SelectState<gpui_kit::component::select::SearchableVec<Choice>>>,
    /// The backend the Full Disk Access section shows now. It is the panel's own choice: it starts on
    /// [`PanelState::disk_default`] and is neither saved nor sent to the window.
    disk_pick: BackendKind,
    /// The field for the default parent folder of new worktrees (empty means the built-in place).
    worktree_parent: Entity<InputState>,
    /// The drop-downs of the line that adds a model on the commander's page: for whom, which model, which thinking level.
    commander_seats: Entity<SelectState<gpui_kit::component::select::SearchableVec<Choice>>>,
    /// See [`SettingsPanel::commander_seats`].
    commander_models: Entity<SelectState<gpui_kit::component::select::SearchableVec<Choice>>>,
    /// See [`SettingsPanel::commander_seats`].
    commander_levels: Entity<SelectState<gpui_kit::component::select::SearchableVec<Choice>>>,
    /// What is chosen in the three drop-downs: the seat, the model (empty: none yet) and the level (empty: pi's default).
    commander_pick: (Seat, String, String),
    /// What is at the person's link to the `dgrs` command ([`dgrs_tool`]), looked at when the panel opens, whenever it is
    /// shown again and after each change of the link.
    dgrs: LinkState,
    /// Why the last change of the link failed, kept until the next try or until the link state changes.
    dgrs_failure: Option<DgrFailure>,
    /// The page on show. It stays the same while the panel is open (a choice that redraws the panel does not go back to
    /// the first page), and starts at the first page when the panel is opened again.
    tab: SettingsTab,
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
        let themes = cx.new(|cx| {
            ThemePicker::new(
                state.themes.clone(),
                state.settings.theme.clone(),
                state.settings.ui_factor(),
                window,
                cx,
            )
        });
        cx.subscribe_in(&themes, window, |_, _, event: &ThemePickerEvent, _, cx| {
            let ThemePickerEvent::Chosen(name) = event;
            cx.emit(SettingsEvent::Theme(name.clone()));
        })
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
        let disk_pick = state.disk_default;
        let disk_rows = disk_choices();
        let disk_at = position(&disk_rows, access_toast::kind_value(disk_pick));
        let disk_kinds = cx.new(|cx| {
            SelectState::new(
                gpui_kit::component::select::SearchableVec::new(disk_rows),
                disk_at,
                window,
                cx,
            )
        });
        cx.subscribe_in(
            &disk_kinds,
            window,
            |this,
             _,
             event: &SelectEvent<gpui_kit::component::select::SearchableVec<Choice>>,
             _,
             cx| {
                if let SelectEvent::Confirm(Some(value)) = event
                    && let Some(kind) = access_toast::DISK_KINDS
                        .into_iter()
                        .find(|kind| access_toast::kind_value(*kind) == value.as_ref())
                {
                    this.disk_pick = kind;
                    cx.notify();
                }
            },
        )
        .detach();
        let commander_pick = (Seat::Coder, String::new(), String::new());
        let (model_rows, level_rows) = model_and_level_choices(&state.commander);
        // Only the models get a search field: some logins offer hundreds of them.
        let mut select = |rows: Vec<Choice>, value: &str, search: bool| {
            let at = position(&rows, value);
            let rows = gpui_kit::component::select::SearchableVec::new(rows);
            cx.new(|cx| SelectState::new(rows, at, window, cx).searchable(search))
        };
        let commander_seats = select(seat_choices(), commander_pick.0.name(), false);
        let commander_models = select(model_rows, "", true);
        let commander_levels = select(level_rows, "", false);
        for (which, select) in [&commander_seats, &commander_models, &commander_levels]
            .into_iter()
            .enumerate()
        {
            cx.subscribe_in(
                select,
                window,
                move |this,
                      _,
                      event: &SelectEvent<gpui_kit::component::select::SearchableVec<Choice>>,
                      _,
                      cx| {
                    let SelectEvent::Confirm(Some(value)) = event else {
                        return;
                    };
                    match which {
                        0 => {
                            let chosen = Seat::ALL.into_iter().find(|s| s.name() == value.as_ref());
                            this.commander_pick.0 = chosen.unwrap_or(Seat::Coder);
                        }
                        1 => this.commander_pick.1 = value.to_string(),
                        _ => this.commander_pick.2 = value.to_string(),
                    }
                    cx.notify();
                },
            )
            .detach();
        }
        let worktree_parent = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder(SharedString::from(dogr_hc::worktree::DEFAULT_PARENTS));
            input.set_value(state.settings.worktree_parent.clone(), window, cx);
            input
        });
        // Every text the machine would take is kept at once; leaving the field puts the saved text back when what stands
        // there is refused (the red line says why while the person types).
        cx.subscribe_in(
            &worktree_parent,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.keep_worktree_parent(false, window, cx),
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    this.keep_worktree_parent(true, window, cx)
                }
                InputEvent::Focus => {}
            },
        )
        .detach();
        SettingsPanel {
            palette,
            state,
            themes,
            languages,
            disk_kinds,
            disk_pick,
            worktree_parent,
            commander_seats,
            commander_models,
            commander_levels,
            commander_pick,
            dgrs: look_at_dgrs(),
            dgrs_failure: None,
            tab: SettingsTab::default(),
        }
    }

    /// Makes the person's link to `dgrs` point at this app, or removes it, and looks at it again.
    ///
    /// The link is the person's own file, so nothing is written unless the button was pressed, and a file that is not a link
    /// to a Dogr is never touched ([`dgrs_tool::install_person_link`]).
    ///
    /// # Parameters
    /// - `make`: `true` to make or repoint the link, `false` to remove it.
    /// - `cx`: the panel's context.
    // TEST:dgrs_tool::tests[a_link_is_made_replaced_and_removed_but_a_file_is_never_touched]
    fn change_dgrs_link(&mut self, make: bool, cx: &mut Context<Self>) {
        let result = match dgrs_tool::home_and_exe() {
            Some((home, exe)) if make => dgrs_tool::install_person_link(&home, &exe),
            Some((home, exe)) => dgrs_tool::remove_person_link(&home, &exe),
            None => Err(dgrs_tool::LinkError::Unavailable),
        };
        self.dgrs_failure = dgrs_failure_of(result);
        self.dgrs = look_at_dgrs();
        cx.notify();
    }

    /// Takes the default parent folder of new worktrees from its field: tells the window the text when the machine would
    /// take it and it differs from the saved one.
    ///
    /// # Parameters
    /// - `tidy`: the field is being left (Enter, or the focus went away): when the text is refused, put the saved text
    ///   back; when it is taken, also remove the spaces around it. Never done while the person types.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    // TEST:settings::tests[a_worktree_parent_is_kept_only_when_the_machine_would_take_it]
    fn keep_worktree_parent(&mut self, tidy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.worktree_parent.read(cx).value().to_string();
        let text = typed.trim();
        let taken = dogr_hc::worktree::parent_ok(text);
        if tidy {
            let shown = if taken {
                text.to_owned()
            } else {
                self.state.settings.worktree_parent.clone()
            };
            if typed != shown {
                self.worktree_parent
                    .update(cx, |input, cx| input.set_value(shown, window, cx));
            }
        }
        if taken && text != self.state.settings.worktree_parent {
            cx.emit(SettingsEvent::WorktreeParent(text.to_owned()));
        }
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
        // The picker rebuilds its pictures when the themes or the interface size changed.
        let (themes, theme, scale) = (
            state.themes.clone(),
            state.settings.theme.clone(),
            state.settings.ui_factor(),
        );
        self.themes.update(cx, |picker, cx| {
            picker.set(themes, theme, scale, window, cx)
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
        // The same for the drop-downs of the commander's page, whose rows also come from the machine. A model that is not
        // offered any more is not chosen any more.
        let (model_rows, level_rows) = model_and_level_choices(&state.commander);
        if position(&model_rows, &self.commander_pick.1).is_none() {
            self.commander_pick.1.clear();
        }
        if position(&level_rows, &self.commander_pick.2).is_none() {
            self.commander_pick.2.clear();
        }
        let (seat, model, level) = self.commander_pick.clone();
        for (select, rows, value) in [
            (&self.commander_seats, seat_choices(), seat.name()),
            (&self.commander_models, model_rows, model.as_str()),
            (&self.commander_levels, level_rows, level.as_str()),
        ] {
            let at = position(&rows, value);
            select.update(cx, |select, cx| {
                let rows = gpui_kit::component::select::SearchableVec::new(rows);
                select.set_items(rows, window, cx);
                select.set_selected_index(at, window, cx);
            });
        }
        // The worktree folder field follows the saved text, but never while the person is typing in it.
        let typing = self
            .worktree_parent
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        if !typing {
            let shown = state.settings.worktree_parent.clone();
            self.worktree_parent.update(cx, |input, cx| {
                if input.value().as_ref() != shown.as_str() {
                    input.set_value(shown, window, cx);
                }
            });
        }
        self.state = state;
        // Someone may have made or removed the link in a terminal meanwhile; clear a stale failure if the state changed.
        let latest = look_at_dgrs();
        if latest != self.dgrs {
            self.dgrs = latest;
            self.dgrs_failure = None;
        }
        cx.notify();
    }

    /// Asks for the commander's settings again when the page shows them and they are not those of the machine that can be
    /// asked now: another one was chosen, or one connected or was lost. The window that handles the question reads them.
    ///
    /// # Parameters
    /// - `machine`: the machine that can be asked now.
    /// - `cx`: the panel's context.
    // TEST:checked in a real window
    pub fn follow_commander_machine(
        &mut self,
        machine: Option<&ScopedMachineId>,
        cx: &mut Context<Self>,
    ) {
        if self.tab == SettingsTab::Commander && self.state.commander.id.as_ref() != machine {
            cx.emit(SettingsEvent::ReadCommander);
        }
    }

    /// Shows where Full Disk Access stands, without a new state of everything else: the reports of the cores change on a
    /// timer that has no window to hand over. The backend the person picked stays picked.
    ///
    /// # Parameters
    /// - `disk`: the new rows (empty leaves the section out).
    /// - `cx`: the panel's context.
    pub fn set_disk_access(&mut self, disk: Vec<DiskRow>, cx: &mut Context<Self>) {
        if self.state.disk != disk {
            self.state.disk = disk;
            cx.notify();
        }
    }

    /// Shows what the look for a newer Dogr found, without a new state of everything else: the look ends while the
    /// panel is open, on a timer that has no window to hand over.
    ///
    /// # Parameters
    /// - `status`: the new status (`None` leaves the section out).
    /// - `cx`: the panel's context.
    pub fn set_app_update(&mut self, status: Option<AppUpdate>, cx: &mut Context<Self>) {
        if self.state.app_update != status {
            self.state.app_update = status;
            cx.notify();
        }
    }

    /// Shows what the install of a newer Dogr is doing, like [`SettingsPanel::set_app_update`].
    ///
    /// # Parameters
    /// - `install`: the new state (`None` when nothing runs).
    /// - `cx`: the panel's context.
    pub fn set_app_install(&mut self, install: Option<Install>, cx: &mut Context<Self>) {
        if self.state.app_install != install {
            self.state.app_install = install;
            cx.notify();
        }
    }

    /// The rows about the `dgrs` command under the library's version: what it is, what is at the person's link and the
    /// buttons that make, repoint or remove it. Nothing where links are not made (not a Unix system).
    ///
    /// # Parameters
    /// - `cx`: the panel's context (the buttons listen to it).
    // TEST:settings_panel::tests[the_dgrs_section_follows_the_link_state_and_translates_failures]
    fn dgrs_rows(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(plan) = dgrs_plan(&self.dgrs, self.dgrs_failure.as_ref()) else {
            return Vec::new();
        };
        let here = dgrs_tool::PERSON_LINK_TEXT;
        let status_text = match &plan.target {
            Some(target) => tf(plan.status_key, &[&here, target]),
            None => tf(plan.status_key, &[&here]),
        };
        let mut status = self.hint(status_text);
        if plan.status_blocked {
            status = status.text_color(self.palette.blocked);
        }
        let buttons = (plan.make_key.is_some() || plan.remove).then(|| {
            h_flex()
                .gap_2()
                .children(plan.make_key.map(|label| {
                    Button::new("dgrs-link")
                        .outline()
                        .small()
                        .label(t(label))
                        .on_click(cx.listener(|this, _, _, cx| this.change_dgrs_link(true, cx)))
                }))
                .children(plan.remove.then(|| {
                    Button::new("dgrs-unlink")
                        .outline()
                        .small()
                        .label(t("desktop.settings.dgrs.unlink"))
                        .on_click(cx.listener(|this, _, _, cx| this.change_dgrs_link(false, cx)))
                }))
        });
        let failure = plan
            .failure
            .map(|(key, arg)| self.hint(tf(key, &[&arg])).text_color(self.palette.blocked));
        let mut rows = vec![self.hint(t("desktop.settings.dgrs.hint")), status];
        rows.extend(buttons);
        rows.extend(failure);
        rows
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

    /// The name of a program as a link: on hover it is underlined, and a click opens the program's project page in the
    /// browser. The caller puts it in a row (`h_flex`) so that only the name, not the whole cell, answers the pointer.
    ///
    /// # Parameters
    /// - `id`: the element id (unique among what the window draws).
    /// - `name`: the text shown (a program's name).
    /// - `url`: the page to open.
    ///
    /// # Returns
    /// The link element, which the caller may style further (a heading adds its weight).
    fn program_link(&self, id: String, name: SharedString, url: &'static str) -> Stateful<Div> {
        div()
            .id(SharedString::from(id))
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|style| style.underline())
            .on_click(move |_, _, _| {
                dogr_term::links::open(&dogr_term::links::Target::Url(url.to_owned()));
            })
            .child(name)
    }

    /// The way to update a backend by hand: a sentence, the command as it is typed, and a copy button.
    ///
    /// # Parameters
    /// - `id`: the element id of the copy button.
    /// - `command`: the command line (data, never translated).
    /// - `cx`: the view context (the copy handler).
    ///
    /// # Returns
    /// The block; not placed.
    fn manual_update_row(
        &self,
        id: &'static str,
        command: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &self.palette;
        v_flex()
            .gap_1()
            .child(self.hint(t("desktop.settings.core.manual")))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(p.border)
                            .bg(p.chrome)
                            .text_xs()
                            // A command, shown as it is typed.
                            .child(command),
                    )
                    .child(
                        Button::new(id)
                            .outline()
                            .small()
                            .icon(IconName::Copy)
                            .label(t("common.copy"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    command.to_owned(),
                                ));
                            })),
                    ),
            )
    }

    /// A small quiet line under a control.
    ///
    /// # Parameters
    /// - `text`: the words.
    fn hint(&self, text: SharedString) -> Div {
        div().text_xs().text_color(self.palette.muted).child(text)
    }

    /// A switch that changes one flag of the notification rules.
    ///
    /// # Parameters
    /// - `id`: the element id.
    /// - `label`: the words beside the switch (none for a bare switch).
    /// - `rules`: the rules now.
    /// - `get`: reads the flag from the rules.
    /// - `set`: writes the flag into a copy of the rules.
    /// - `cx`: the panel's context.
    // TEST:notify[a_step_stops_at_the_limit_and_the_clock_goes_round]
    fn notify_switch(
        &self,
        id: &'static str,
        label: Option<SharedString>,
        rules: Rules,
        get: fn(&Rules) -> bool,
        set: fn(&mut Rules, bool),
        cx: &mut Context<Self>,
    ) -> Switch {
        let switch = Switch::new(id).checked(get(&rules)).on_click(cx.listener(
            move |_, checked: &bool, _, cx| {
                let mut next = rules;
                set(&mut next, *checked);
                cx.emit(SettingsEvent::Notify(next));
            },
        ));
        match label {
            Some(label) => switch.label(label),
            None => switch,
        }
    }

    /// The commander's page: the models of every role, the line that adds one, and the limits.
    ///
    /// # Parameters
    /// - `page`: what is known about the chosen machine.
    /// - `cx`: the panel's context.
    // TEST:commander_settings::tests (the rules); the look is checked in a real window
    fn commander_page(&self, page: &CommanderPage, cx: &mut Context<Self>) -> Div {
        let Some(machine) = &page.machine else {
            return self.hint(t("desktop.settings.commander.noMachine"));
        };
        let body = match &page.found {
            Found::Waiting => self.hint(t("common.loading")),
            Found::Missing => self.hint(tf("desktop.settings.commander.missing", &[machine])),
            Found::Failed(why) => v_flex()
                .gap_2()
                .items_start()
                .child(
                    div()
                        .text_xs()
                        .text_color(self.palette.blocked)
                        .child(problem_text(why, machine)),
                )
                .child(
                    Button::new("commander-retry")
                        .label(t("problem.retry"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ReadCommander))),
                ),
            Found::Ready(found) => self.commander_controls(machine, found, page.saving, cx),
        };
        v_flex()
            .gap_4()
            .child(self.hint(tf("desktop.settings.commander.hint", &[machine])))
            .child(body)
    }

    /// The controls of the commander's page. Every press sends the whole new list of a role, and the page shows what the
    /// machine answers.
    ///
    /// # Parameters
    /// - `machine`: the machine's name.
    /// - `found`: the settings of the machine.
    /// - `saving`: a change is on its way, so the controls wait.
    /// - `cx`: the panel's context.
    fn commander_controls(
        &self,
        machine: &str,
        found: &CommanderSettings,
        saving: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        // A button that sends a list of models.
        let send = |id: String,
                    icon: IconName,
                    off: bool,
                    seat: Seat,
                    next: Vec<ModelChoice>,
                    cx: &mut Context<Self>| {
            Button::new(SharedString::from(id))
                .icon(icon)
                .small()
                .disabled(off || saving)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(SettingsEvent::ChangeCommander(Change::Models(
                        seat,
                        next.clone(),
                    )));
                }))
        };
        let mut page = v_flex().gap_4();
        // Without a list nothing can be added, so the page says why; the reason is in the words of pi.
        if found.models.is_empty() {
            let mut none = v_flex()
                .gap_1()
                .child(self.hint(tf("desktop.settings.commander.noModels", &[&machine])));
            if let Some(why) = &found.models_problem {
                none = none.child(
                    div()
                        .text_xs()
                        .text_color(self.palette.blocked)
                        .child(SharedString::from(why.clone())),
                );
            }
            page = page.child(none);
        }
        for seat in Seat::ALL {
            let choices = found.roles.of(seat);
            let mut group = v_flex().gap_1().child(self.heading(seat_label(seat)));
            if choices.is_empty() {
                group = group.child(self.hint(t(if seat == Seat::Commander {
                    "desktop.settings.commander.unset.commander"
                } else {
                    "desktop.settings.commander.unset.role"
                })));
            }
            for (at, choice) in choices.iter().enumerate() {
                let id = |what: &str| format!("commander-{}-{at}-{what}", seat.name());
                // Without a list nothing can be said about a single model.
                let unknown = !found.models.is_empty() && !found.models.contains(&choice.model);
                let level = choice.thinking.clone().unwrap_or_default();
                group = group.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .child(self.hint(SharedString::from(format!("{}.", at + 1))))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(self.palette.foreground)
                                .child(SharedString::from(choice.model.clone())),
                        )
                        .children(unknown.then(|| {
                            div()
                                .text_xs()
                                .text_color(self.palette.blocked)
                                .child(t("desktop.settings.commander.unknownModel"))
                        }))
                        .child(self.hint(SharedString::from(level)))
                        .child(send(
                            id("up"),
                            IconName::ArrowUp,
                            at == 0,
                            seat,
                            raised(choices, at),
                            cx,
                        ))
                        .child(send(
                            id("remove"),
                            IconName::Close,
                            false,
                            seat,
                            without(choices, at),
                            cx,
                        )),
                );
            }
            page = page.child(group);
        }
        let (seat, model, level) = self.commander_pick.clone();
        let added = with_model(
            found.roles.of(seat),
            ModelChoice {
                model: model.clone(),
                thinking: (!level.is_empty()).then_some(level),
            },
        );
        let add = v_flex()
            .gap_2()
            .child(self.heading(t("desktop.settings.commander.add")))
            .child(
                Select::new(&self.commander_models)
                    .placeholder(t("pane.details.model"))
                    .search_placeholder(t("desktop.settings.commander.search"))
                    .menu_max_h(px(320.0)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(Select::new(&self.commander_seats)))
                    .child(div().flex_1().child(Select::new(&self.commander_levels)))
                    .child(
                        Button::new("commander-add")
                            .label(t("common.add"))
                            .disabled(model.is_empty() || saving)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let change = Change::Models(seat, added.clone());
                                cx.emit(SettingsEvent::ChangeCommander(change));
                            })),
                    ),
            );
        let mut limits = v_flex()
            .gap_2()
            .child(self.heading(t("desktop.settings.commander.limits")));
        for limit in Limit::ALL {
            let now = found.limits.of(limit);
            let button = |icon: IconName, up: bool, cx: &mut Context<Self>| {
                let next = limit.step(now, up);
                Button::new(SharedString::from(format!(
                    "commander-{}-{up}",
                    limit.name()
                )))
                .icon(icon)
                .disabled(next.is_none() || saving)
                .on_click(cx.listener(move |_, _, _, cx| {
                    if let Some(next) = next {
                        cx.emit(SettingsEvent::ChangeCommander(Change::Limit(limit, next)));
                    }
                }))
            };
            let label = t(match limit {
                Limit::Agents => "desktop.settings.commander.limit.agents",
                Limit::Rounds => "desktop.settings.commander.limit.rounds",
                Limit::Minutes => "desktop.settings.commander.limit.minutes",
            });
            limits = limits.child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(div().flex_1().text_color(self.palette.muted).child(label))
                    .child(button(IconName::Minus, false, cx))
                    .child(
                        div()
                            .min_w(px(40.0))
                            .flex()
                            .justify_center()
                            .text_color(self.palette.foreground)
                            .child(SharedString::from(now.to_string())),
                    )
                    .child(button(IconName::Plus, true, cx)),
            );
        }
        page.child(add).child(limits)
    }

    /// A line with a name on the left and, on the right, a number with a minus and a plus.
    ///
    /// # Parameters
    /// - `id`: the base of the two buttons' ids.
    /// - `name`: what the number is.
    /// - `value`: the number as shown.
    /// - `field`: which number of the rules the buttons change.
    /// - `rules`: the rules now.
    /// - `cx`: the panel's context.
    // TEST:notify[a_step_stops_at_the_limit_and_the_clock_goes_round]
    fn notify_stepper(
        &self,
        id: &'static str,
        name: SharedString,
        value: SharedString,
        field: Field,
        rules: Rules,
        cx: &mut Context<Self>,
    ) -> Div {
        // The rules after each button; `None` at the limit, which disables the button.
        let less = rules.step(field, false);
        let more = rules.step(field, true);
        h_flex()
            .justify_between()
            .items_center()
            .gap_2()
            .text_sm()
            .child(div().text_color(self.palette.muted).child(name))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new(SharedString::from(format!("{id}-less")))
                            .icon(IconName::Minus)
                            .disabled(less.is_none())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                if let Some(next) = less {
                                    cx.emit(SettingsEvent::Notify(next));
                                }
                            })),
                    )
                    .child(
                        div()
                            .min_w(px(64.0))
                            .flex()
                            .justify_center()
                            .text_color(self.palette.foreground)
                            .child(value),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-more")))
                            .icon(IconName::Plus)
                            .disabled(more.is_none())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                if let Some(next) = more {
                                    cx.emit(SettingsEvent::Notify(next));
                                }
                            })),
                    ),
            )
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
                    // The drop-down: the theme in use with its colours; the open menu has the Light and Dark boxes
                    // to the left of the search box.
                    .child(div().flex_1().child(self.themes.clone()))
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
        // New worktrees: where they go when the create page's folder field is left empty. A text the machine would refuse is
        // not saved; the red line says why while it stands in the field.
        let worktree_typed = self.worktree_parent.read(cx).value().to_string();
        let worktrees = v_flex()
            .gap_2()
            .child(self.heading(t("desktop.settings.worktree.title")))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("desktop.settings.worktree.folder")),
                    )
                    .child(Input::new(&self.worktree_parent)),
            )
            .child(if dogr_hc::worktree::parent_ok(worktree_typed.trim()) {
                self.hint(t("desktop.settings.worktree.hint"))
            } else {
                self.hint(t("desktop.menu.error.parent"))
                    .text_color(p.blocked)
            });
        // Notifications: the main switch; when it is on, the rules of the iOS notification page (needs you, finished, a
        // wait, reminders, quiet hours) applied by this computer.
        let rules = state.settings.notify;
        let mut notifications = v_flex().gap_2().child(
            h_flex()
                .justify_between()
                .items_center()
                .child(self.heading(t("notify.title")))
                .child(self.notify_switch(
                    "notify-on",
                    None,
                    rules,
                    |r| r.on,
                    |r, on| r.on = on,
                    cx,
                )),
        );
        if rules.on {
            let seconds = |n: u32| tf("notify.seconds %lld", &[&n]);
            notifications = notifications
                .child(self.hint(t("desktop.notify.explain")))
                .child(self.notify_switch(
                    "notify-blocked",
                    Some(t("notify.event.blocked")),
                    rules,
                    |r| r.blocked.on,
                    |r, on| r.blocked.on = on,
                    cx,
                ))
                .children(rules.blocked.on.then(|| {
                    self.notify_stepper(
                        "notify-blocked-still",
                        t("desktop.notify.still"),
                        seconds(rules.blocked.still_sec),
                        Field::BlockedStill,
                        rules,
                        cx,
                    )
                }))
                .child(self.notify_switch(
                    "notify-done",
                    Some(t("notify.event.done")),
                    rules,
                    |r| r.done.on,
                    |r, on| r.done.on = on,
                    cx,
                ))
                .children(rules.done.on.then(|| {
                    self.notify_stepper(
                        "notify-done-still",
                        t("desktop.notify.still"),
                        seconds(rules.done.still_sec),
                        Field::DoneStill,
                        rules,
                        cx,
                    )
                }))
                .child(self.hint(t("desktop.notify.still.hint")))
                .child(self.notify_switch(
                    "notify-repeat",
                    Some(t("notify.repeat")),
                    rules,
                    |r| r.repeat.on,
                    |r, on| r.repeat.on = on,
                    cx,
                ))
                .children(rules.repeat.on.then(|| {
                    v_flex()
                        .gap_2()
                        .child(self.notify_stepper(
                            "notify-every",
                            t("notify.repeat.every"),
                            tf("notify.minutes %lld", &[&rules.repeat.every_min]),
                            Field::RepeatEvery,
                            rules,
                            cx,
                        ))
                        .child(self.notify_stepper(
                            "notify-count",
                            t("notify.repeat.count"),
                            tf("notify.times %lld", &[&rules.repeat.count]),
                            Field::RepeatCount,
                            rules,
                            cx,
                        ))
                }))
                .child(self.notify_switch(
                    "notify-quiet",
                    Some(t("notify.quiet")),
                    rules,
                    |r| r.quiet.on,
                    |r, on| r.quiet.on = on,
                    cx,
                ))
                .children(rules.quiet.on.then(|| {
                    v_flex()
                        .gap_2()
                        .child(self.notify_stepper(
                            "notify-from",
                            t("notify.quiet.from"),
                            SharedString::from(notify::clock_text(rules.quiet.from_min)),
                            Field::QuietFrom,
                            rules,
                            cx,
                        ))
                        .child(self.notify_stepper(
                            "notify-to",
                            t("notify.quiet.to"),
                            SharedString::from(notify::clock_text(rules.quiet.to_min)),
                            Field::QuietTo,
                            rules,
                            cx,
                        ))
                }))
                .child(self.hint(t("desktop.notify.system")));
        }
        // The library that talks to the cores (dogr-shell) has its own small section: its version is what a report names
        // beside the core's.
        let shell = v_flex()
            .gap_1()
            // The library's name opens its page, like the names in the backends table.
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.foreground)
                    .child(h_flex().child(self.program_link(
                        "shell-link".to_owned(),
                        t("desktop.settings.shell.title"),
                        version_note::SHELL_URL,
                    ))),
            )
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(t("desktop.settings.core.current")),
                    )
                    .child(div().child(SharedString::from(shown_version(
                        &crate::about::current_library_line(),
                    )))),
            )
            .children(self.dgrs_rows(cx));
        // Full Disk Access of the backends: each one is a program of its own for macOS and needs the switch for itself, so
        // a drop-down at the heading picks the backend the text below speaks about (it starts on the backend of the chosen
        // machine). The state is one line, and while a backend is off or cannot be read the steps and the buttons that lead
        // to the switch (the same buttons as the card of the corner, which a person may have closed for good). Left out
        // where there is nothing to show (off macOS).
        let disk = state
            .disk
            .iter()
            .find(|row| row.kind == self.disk_pick)
            .or_else(|| state.disk.first())
            .map(|row| {
                let name = access_toast::app_name(row.kind);
                let off = matches!(row.standing, Some(access_toast::Standing::Off { .. }));
                let status = self.hint(tf(access_toast::disk_state_key(row), &[&name]));
                let mut section = v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .child(self.heading(t("desktop.settings.disk.title")))
                            .child(
                                Select::new(&self.disk_kinds)
                                    .small()
                                    .w(px(150.0 * state.settings.ui_factor())),
                            ),
                    )
                    .child(if off {
                        status.text_color(p.blocked)
                    } else {
                        status
                    });
                if access_toast::disk_guides(row) {
                    section = section
                        .child(self.hint(tf("desktop.access.steps", &[&name])))
                        .child(div().pt_1().child(access_buttons(
                            ["disk-settings", "disk-app", "disk-copy"],
                            &row.app,
                            cx,
                        )));
                }
                section
            });
        // The table of the backends: for each program that can run terminals, the version the app recommends, the one that
        // is on this computer and, when there is none, the button that installs it (docs/design.md, "The backends table").
        let backends_table = {
            let head = h_flex()
                .gap_2()
                .text_xs()
                .text_color(p.muted)
                .child(
                    div()
                        .w(px(112.0))
                        .child(t("desktop.settings.backends.name")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(t("desktop.settings.core.recommended")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(t("desktop.settings.core.current")),
                );
            let rows: Vec<_> = state
                .backends
                .iter()
                .map(|row| {
                    let kind = row.kind;
                    let id = format!("backend-{}", version_note::program_name(kind));
                    // The cell that says what is here: a version, a wait, a button or a link.
                    let current: AnyElement = match &row.current {
                        Current::Checking => div()
                            .text_color(p.muted)
                            .child(t("desktop.settings.backends.checking"))
                            .into_any_element(),
                        Current::Version { shown, older } => h_flex()
                            .gap_2()
                            .items_center()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_color(if *older { p.blocked } else { p.foreground })
                                    // A version is data, shown as the program wrote it.
                                    .child(SharedString::from(shown_version(shown))),
                            )
                            // The button of an older version (the row decides who may update: a scratch core, and a Rex
                            // that Dogr did not install itself, have none).
                            .children(row.update.map(|update| {
                                Button::new(SharedString::from(format!("{id}-update")))
                                    .primary()
                                    .small()
                                    .disabled(update.busy || update.held)
                                    .label(if update.busy {
                                        t("desktop.settings.backends.updating")
                                    } else {
                                        t("desktop.settings.core.update")
                                    })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(SettingsEvent::UpdateBackend(kind))
                                    }))
                            }))
                            .into_any_element(),
                        Current::Install { busy, held } => Button::new(SharedString::from(id))
                            .primary()
                            .small()
                            .disabled(*busy || *held)
                            .label(if *busy {
                                t("desktop.settings.backends.installing")
                            } else {
                                t("desktop.settings.backends.install")
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SettingsEvent::InstallBackend(kind))
                            }))
                            .into_any_element(),
                        Current::Get => Button::new(SharedString::from(id))
                            .outline()
                            .small()
                            .label(t("desktop.add.rex.probe.install"))
                            .on_click(cx.listener(|_, _, _, _| {
                                dogr_term::links::open(&dogr_term::links::Target::Url(
                                    crate::rex_probe::INSTALL_URL.to_owned(),
                                ));
                            }))
                            .into_any_element(),
                        Current::Unavailable => div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("desktop.settings.backends.unavailable"))
                            .into_any_element(),
                    };
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        // The name of a program is not translated; it opens the program's page.
                        .child(div().w(px(112.0)).child(h_flex().child(self.program_link(
                            format!("backend-{}-link", version_note::program_name(kind)),
                            SharedString::from(version_note::program_name(kind)),
                            version_note::program_url(kind),
                        ))))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(SharedString::from(shown_version(&row.recommended))),
                        )
                        .child(div().flex_1().min_w_0().child(current))
                })
                .collect();
            // The reason the last install or update failed: the sentence, and under it what the computer said.
            let failed = state
                .backends_failure
                .as_ref()
                .map(|(kind, step, failure)| {
                    v_flex()
                        .gap_1()
                        .text_color(p.blocked)
                        .child(self.hint(tf(
                            match step {
                                crate::backends::Step::Install => {
                                    "desktop.settings.backends.failed"
                                }
                                crate::backends::Step::Update => {
                                    "desktop.settings.backends.updateFailed"
                                }
                            },
                            &[&version_note::program_name(*kind)],
                        )))
                        .child(self.hint(failure.text()))
                        .children(
                            failure
                                .detail
                                .as_ref()
                                .map(|detail| self.hint(SharedString::from(detail.clone()))),
                        )
                });
            // What the updates said, under the table: for each backend, the failure in red, a quiet line while its update
            // runs, and the command for doing it by hand once an automatic try has failed. herdr-core's own start-time
            // update is silent when it works (the version column shows the result) and says so only when it failed.
            let mut update_notes: Vec<Div> = Vec::new();
            let herdr_failed = match &state.core_update {
                CoreUpdate::Failed(why) => Some(why.as_str()),
                _ => None,
            };
            // A scratch core runs from the installed `hc`: the app never updates it, so it has no button and no notes.
            if can_update(&state.core, state.scratch) {
                let start_failed = start_failure(&state.core.upgrade);
                if let Some(why) = herdr_failed {
                    update_notes.push(
                        self.hint(tf("desktop.settings.core.updateFailed", &[&why]))
                            .text_color(p.blocked),
                    );
                } else if let Some(why) = start_failed {
                    update_notes.push(
                        self.hint(tf("desktop.settings.core.failed", &[&why]))
                            .text_color(p.blocked),
                    );
                }
                if herdr_failed.is_some() || start_failed.is_some() {
                    update_notes.push(self.manual_update_row(
                        "core-update-copy",
                        MANUAL_UPDATE,
                        cx,
                    ));
                }
            }
            if let CoreUpdate::Failed(why) = &state.backend_update {
                update_notes.push(
                    self.hint(tf("desktop.settings.core.updateFailed", &[&why]))
                        .text_color(p.blocked),
                );
                update_notes.push(self.manual_update_row(
                    "dgrn-update-copy",
                    MANUAL_UPDATE_DGRN,
                    cx,
                ));
            }
            // A running update is said once for the table, with the program's name.
            for (kind, running) in [
                (BackendKind::Herdr, state.core_update == CoreUpdate::Busy),
                (
                    BackendKind::DogrBackend,
                    state.backend_update == CoreUpdate::Busy,
                ),
            ] {
                if running {
                    update_notes.push(
                        self.hint(tf(
                            "desktop.settings.backends.updateNote",
                            &[&version_note::program_name(kind)],
                        ))
                        .text_color(p.accent),
                    );
                }
            }
            // One quiet line for each Rex server that is older than tested; there is no button, the update is made on the
            // computer where the server runs (`version_note`). The text names the program twice (the first and the last
            // place), so it is passed twice.
            update_notes.extend(state.servers.iter().map(|server| {
                self.hint(tf(
                    "desktop.settings.server.older",
                    &[
                        &server.name,
                        &server.program,
                        &server.running,
                        &server.tested,
                        &server.program,
                    ],
                ))
            }));
            v_flex()
                .gap_2()
                .child(self.heading(t("desktop.settings.tab.backends")))
                .child(head)
                .children(rows)
                .children(failed)
                .children(update_notes)
        };
        // Updates of Dogr itself: what the look at the small update file found, and what the install does. The buttons: look
        // now, install (download, check, keep ready), restart to finish, and the release page for doing it by hand.
        // (docs/design.md, "Looking for a newer Dogr" and "Installing a newer Dogr")
        let updates = state.app_update.as_ref().map(|status| {
            let checking = *status == AppUpdate::Checking;
            let available = matches!(status, AppUpdate::Available(_));
            let install = state.app_install.as_ref();
            let working = matches!(install, Some(Install::Working(..)));
            let ready = matches!(install, Some(Install::Ready(_)));
            // An install in progress, waiting or failed speaks instead of the look.
            let note = match install {
                Some(install) => Some(install_note(install)),
                None => update_note(status),
            }
            .map(|(key, value, failed)| {
                let text = match value {
                    Some(value) => tf(key, &[&value]),
                    None => t(key),
                };
                let line = self.hint(text);
                if failed {
                    line.text_color(p.blocked)
                } else if available || ready {
                    line.text_color(p.accent)
                } else {
                    line
                }
            });
            v_flex()
                .gap_2()
                .child(self.heading(t("desktop.settings.update.title")))
                .children(note)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("update-check")
                                .outline()
                                .disabled(checking || working)
                                .label(t("desktop.settings.update.check"))
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::CheckUpdate)),
                                ),
                        )
                        // Primary update action: install in place when supported, or open direct package download in browser.
                        .children((available && !working && !ready).then(|| {
                            if state.can_install {
                                Button::new("update-install")
                                    .primary()
                                    .label(t("desktop.settings.update.install"))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(SettingsEvent::InstallUpdate)
                                    }))
                            } else {
                                Button::new("update-download")
                                    .primary()
                                    .label(t("desktop.settings.update.download"))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(SettingsEvent::DownloadUpdate)
                                    }))
                            }
                        }))
                        .children(ready.then(|| {
                            Button::new("update-restart")
                                .primary()
                                .label(t("desktop.settings.restart.action"))
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::FinishUpdate)),
                                )
                        }))
                        .children(available.then(|| {
                            Button::new("update-page")
                                .outline()
                                .label(t("desktop.settings.update.page"))
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::OpenRelease)),
                                )
                        })),
                )
                .child(
                    Switch::new("update-auto")
                        .checked(state.settings.update_check)
                        .label(t("desktop.settings.update.auto"))
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::UpdateCheck(*checked));
                        })),
                )
                .child(
                    Switch::new("update-preview")
                        .checked(state.settings.update_preview)
                        .label(t("desktop.settings.update.preview"))
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::UpdatePreview(*checked));
                        })),
                )
                .child(self.hint(if state.can_install {
                    t("desktop.settings.update.hint")
                } else {
                    t("desktop.settings.update.hintManual")
                }))
        });
        // The saved choice follows the person across platforms, but only Windows offers the switch.
        let ctrl_v = HAS_CTRL_V_PASTE_SWITCH.then(|| {
            v_flex()
                .gap_2()
                .child(
                    Switch::new("ctrl-v-pastes")
                        .checked(state.settings.ctrl_v_pastes)
                        .label(t("desktop.settings.ctrlV.label"))
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::CtrlVPastes(*checked));
                        })),
                )
                .child(self.hint(t("desktop.settings.ctrlV.hint")))
        });
        let read_pictures = v_flex()
            .gap_2()
            .child(
                Switch::new("read-pictures")
                    .checked(state.settings.read_pictures)
                    .label(t("desktop.settings.readPictures.label"))
                    .on_click(cx.listener(|_, checked: &bool, _, cx| {
                        cx.emit(SettingsEvent::ReadPictures(*checked));
                    })),
            )
            .child(self.hint(t("desktop.settings.readPictures.hint")));
        // Where the settings file is: the last line of the last page.
        let config_dir = state
            .config_dir
            .as_ref()
            .map(|dir| self.hint(tf("desktop.settings.configPath", &[dir])));
        // What each page holds (docs/design.md, "The settings pages"). A page with something to say about a state that
        // is not there (the updates on a system with no update file, the herdr-core notes of a core that is fine) leaves
        // that part out.
        let tab = self.tab;
        let page: Vec<AnyElement> = match tab {
            SettingsTab::General => vec![
                appearance.into_any_element(),
                language.into_any_element(),
                ui_scale.into_any_element(),
            ],
            SettingsTab::Terminal => [
                Some(text_size),
                ctrl_v,
                Some(read_pictures),
                Some(worktrees),
            ]
            .into_iter()
            .flatten()
            .map(IntoElement::into_any_element)
            .collect(),
            SettingsTab::Notifications => vec![notifications.into_any_element()],
            SettingsTab::Backends => [Some(backends_table), disk, Some(shell)]
                .into_iter()
                .flatten()
                .map(IntoElement::into_any_element)
                .collect(),
            SettingsTab::Commander => {
                vec![self.commander_page(&state.commander, cx).into_any_element()]
            }
            SettingsTab::About => [updates, config_dir]
                .into_iter()
                .flatten()
                .map(IntoElement::into_any_element)
                .collect(),
        };
        // Only the content: the pop window (`pop_window.rs`) draws the border, the background, the scroll and the arrow,
        // and closes on a click outside or Esc, so there is no "Done" button.
        v_flex()
            .gap_4()
            .p_4()
            // The title, and on its right the version and the commit this build was made from (the iOS settings show
            // them too, at the bottom). The dialog scrolls and its end is out of sight, so the line sits where the
            // dialog opens: the first thing to say when something is wrong. It is data, not a translated text.
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("settings.title")),
                    )
                    .child(
                        // The version, and next to it the release notes. They are on the web site, so the button does not
                        // depend on the update look and is there on every system.
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(self.hint(SharedString::from(crate::about::current_line())))
                            .child(
                                Button::new("whats-new")
                                    .outline()
                                    .small()
                                    .label(t("desktop.settings.whatsNew"))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(SettingsEvent::OpenWhatsNew)
                                    })),
                            ),
                    ),
            )
            .children(state.notice.as_ref().map(|notice| {
                div()
                    .text_xs()
                    .text_color(p.blocked)
                    .child(SharedString::from(notice.clone()))
            }))
            // The pages: one bar under the title, and only the page that is chosen below it.
            .child(
                TabBar::new("settings-tabs")
                    .underline()
                    .selected_index(tab.index())
                    .on_click(cx.listener(|this, at: &usize, _, cx| {
                        if let Some(chosen) = SettingsTab::ALL.get(*at) {
                            this.tab = *chosen;
                            // Asking starts pi on the machine once, so it waits until somebody wants to see the page.
                            if *chosen == SettingsTab::Commander {
                                cx.emit(SettingsEvent::ReadCommander);
                            }
                            cx.notify();
                        }
                    }))
                    .children(
                        SettingsTab::ALL
                            .iter()
                            .map(|tab| Tab::new().label(t(tab.key()))),
                    ),
            )
            .children(page)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppProblem, AppUpdate, DgrFailure, ENDONYMS, Install, InstallProblem, InstallStep,
        SettingsTab, dgrs_failure_of, dgrs_plan, install_note, language_choices, position,
        shown_version, start_failure, update_note,
    };
    use crate::app_update::{Asset, Offer};
    use crate::dgrs_tool::{LinkError, LinkState};
    use crate::i18n::LANGUAGES;
    use crate::session::Upgrade;
    use crate::settings::SYSTEM_LANGUAGE;

    /// Every page has a label in the table of texts, and the tab bar's place of each is its place in the list (the click
    /// on the bar gives that number back).
    #[test]
    fn every_tab_has_a_label_and_a_place() {
        let csv = include_str!("../../../resources/strings.csv");
        for (at, tab) in SettingsTab::ALL.iter().enumerate() {
            assert!(
                csv.contains(&format!("Localizable,{},", tab.key())),
                "{}",
                tab.key()
            );
            assert_eq!(tab.index(), at);
        }
        // The panel opens on the first page.
        assert_eq!(SettingsTab::default(), SettingsTab::ALL[0]);
    }

    #[test]
    fn the_update_section_says_what_the_look_found() {
        assert_eq!(update_note(&AppUpdate::Idle), None);
        assert_eq!(
            update_note(&AppUpdate::Checking),
            Some(("desktop.settings.update.checking", None, false))
        );
        assert_eq!(
            update_note(&AppUpdate::UpToDate),
            Some(("desktop.settings.update.upToDate", None, false))
        );
        let offer = Offer {
            version: "0.3.0".into(),
            preview_build: None,
            published: None,
            tag: "v0.3.0-macos-arm64".into(),
            commit: "a".repeat(40),
            zip: Asset {
                name: "Dogr-0.3.0-aaaaaaaa-arm64.zip".into(),
                size: 1,
                sha256: "b".repeat(64),
            },
            installer: None,
            // The release summary is display-only and not part of this check.
            summary: Default::default(),
        };
        // The version is shown the short way, like the running one.
        assert_eq!(
            update_note(&AppUpdate::Available(Box::new(offer.clone()))),
            Some((
                "desktop.settings.update.available",
                Some("0.3".into()),
                false
            ))
        );
        // A preview offer shows its full preview label.
        let mut preview = offer;
        preview.version = "0.4.7".into();
        preview.preview_build = Some(2);
        assert_eq!(
            update_note(&AppUpdate::Available(Box::new(preview))),
            Some((
                "desktop.settings.update.available",
                Some("0.4.7-preview.2".into()),
                false
            ))
        );
        // Every failure is marked as one (it is drawn red).
        for problem in [
            AppProblem::Fetch("no network".into()),
            AppProblem::Invalid,
            AppProblem::TooNew,
        ] {
            assert!(update_note(&AppUpdate::Failed(problem)).is_some_and(|(_, _, failed)| failed));
        }
    }

    #[test]
    fn the_install_says_what_it_is_doing() {
        use std::path::PathBuf;
        // Working: the step and the version in the short form, not drawn as a failure.
        assert_eq!(
            install_note(&Install::Working(InstallStep::Downloading, "0.3.0".into())),
            (
                "desktop.settings.update.working.download",
                Some("0.3".into()),
                false
            )
        );
        assert_eq!(
            install_note(&Install::Working(InstallStep::Checking, "0.3.0".into())),
            (
                "desktop.settings.update.working.check",
                Some("0.3".into()),
                false
            )
        );
        let staged = crate::app_install::Staged {
            bundle: PathBuf::from("/Applications/Dogr.app"),
            staging: PathBuf::from("/Applications/.Dogr-update-0.3.0"),
            app: PathBuf::from("/Applications/.Dogr-update-0.3.0/Dogr.app"),
            version: "0.3.0".into(),
        };
        assert_eq!(
            install_note(&Install::Ready(staged)),
            ("desktop.settings.update.ready", Some("0.3".into()), false)
        );
        // Every failure has its own text and is drawn as one; the ones that carry a reason hold it.
        let failures = [
            (InstallProblem::Download("curl: (22)".into()), true),
            (InstallProblem::Damaged, false),
            (InstallProblem::Unpack, false),
            (InstallProblem::NotTrusted, false),
            (InstallProblem::NotHere, false),
            (InstallProblem::Swap("denied".into()), true),
        ];
        let mut keys = Vec::new();
        for (problem, has_reason) in failures {
            let (key, value, failed) = install_note(&Install::Failed(problem));
            assert!(failed, "{key}");
            assert_eq!(value.is_some(), has_reason, "{key}");
            keys.push(key);
        }
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 6, "each failure has a text of its own");
    }

    #[test]
    fn the_core_section_names_what_the_start_did() {
        // Only a failure has words; the table shows the version of the other outcomes.
        assert_eq!(start_failure(&Upgrade::NotNeeded), None);
        assert_eq!(
            start_failure(&Upgrade::Upgraded {
                from: "0.1.13".into()
            }),
            None
        );
        assert_eq!(start_failure(&Upgrade::Skipped), None);
        assert_eq!(
            start_failure(&Upgrade::Failed {
                message: "no network".into()
            }),
            Some("no network")
        );
        // A core that did not say its version shows a dash, never an empty cell.
        assert_eq!(shown_version(""), "\u{2013}");
        assert_eq!(shown_version("0.1.22"), "0.1.22");
    }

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

    #[test]
    fn the_dgrs_section_follows_the_link_state_and_translates_failures() {
        use std::path::PathBuf;
        assert_eq!(dgrs_plan(&LinkState::Unavailable, None), None);

        let missing = dgrs_plan(&LinkState::Missing, None).unwrap();
        assert_eq!(missing.status_key, "desktop.settings.dgrs.missing");
        assert_eq!(missing.make_key, Some("desktop.settings.dgrs.link"));
        assert!(!missing.remove);
        assert!(!missing.status_blocked);

        let linked = dgrs_plan(&LinkState::Linked, None).unwrap();
        assert_eq!(linked.status_key, "desktop.settings.dgrs.linked");
        assert_eq!(linked.make_key, None);
        assert!(linked.remove);

        let old = PathBuf::from("/old/Dogr.app/Contents/MacOS/dogr-app");
        let other = dgrs_plan(&LinkState::Other(old.clone()), None).unwrap();
        assert_eq!(other.status_key, "desktop.settings.dgrs.other");
        assert_eq!(
            other.target.as_deref(),
            Some("/old/Dogr.app/Contents/MacOS/dogr-app")
        );
        assert_eq!(other.make_key, Some("desktop.settings.dgrs.relink"));
        assert!(other.remove);

        let dangling = dgrs_plan(&LinkState::Dangling(old), None).unwrap();
        assert_eq!(dangling.status_key, "desktop.settings.dgrs.dangling");
        assert_eq!(dangling.make_key, Some("desktop.settings.dgrs.relink"));
        assert!(dangling.remove);

        let blocked = dgrs_plan(&LinkState::Blocked, None).unwrap();
        assert_eq!(blocked.status_key, "desktop.settings.dgrs.blocked");
        assert_eq!(blocked.make_key, None);
        assert!(!blocked.remove);
        assert!(!blocked.status_blocked);
        assert_eq!(blocked.failure, None);

        // A blocked failure highlights the translated status line instead of showing a hardcoded English reason.
        assert_eq!(
            dgrs_failure_of(Err(LinkError::Blocked)),
            Some(DgrFailure::Blocked)
        );
        let blocked_after_click =
            dgrs_plan(&LinkState::Blocked, Some(&DgrFailure::Blocked)).unwrap();
        assert!(blocked_after_click.status_blocked);
        assert_eq!(blocked_after_click.failure, None);

        // An I/O error passes its system error kind into the translated failure sentence.
        let io_err = LinkError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        let failure = dgrs_failure_of(Err(io_err)).unwrap();
        let failed = dgrs_plan(&LinkState::Missing, Some(&failure)).unwrap();
        assert!(!failed.status_blocked);
        assert!(matches!(
            failed.failure,
            Some(("desktop.settings.dgrs.failed", _))
        ));

        // Unavailable never leaves a misleading blocked error behind.
        assert_eq!(dgrs_failure_of(Err(LinkError::Unavailable)), None);
        assert_eq!(dgrs_failure_of(Ok(())), None);
    }
}
