//! The list of themes the person can choose from: the themes that ship with the app (the iOS app's folder, embedded at
//! build time) and the ones in the person's own folder, which may replace a shipped one of the same name. Like the iOS
//! app, the list runs from the lightest theme to the darkest, and a theme file that cannot be used is reported with the
//! reason instead of being dropped silently.
//!
//! This is plain data (no GPUI), so the order, the replacement and the reports are tested here.
// TEST:catalog::tests (this file)
use crate::{Theme, by_name, from_json, rgba};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/shipped.rs"));

/// The text of a shipped theme file.
///
/// # Parameters
/// - `name`: the theme's name (the file stem).
///
/// # Returns
/// The file's text, or `None` when no shipped file has that name (or none ships at all: see `build.rs`).
pub fn shipped_text(name: &str) -> Option<&'static str> {
    SHIPPED
        .binary_search_by_key(&name, |(n, _)| n)
        .ok()
        .map(|i| SHIPPED[i].1)
}

/// Where a theme of the list comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// It ships with the app (the `dogr` theme, the presets and the files of the shipped folder).
    Shipped,
    /// It is a file in the person's themes folder.
    User,
}

/// A theme of the list.
#[derive(Clone, Debug)]
pub struct Entry {
    /// The theme's name: the file stem, which is also what the settings keep.
    pub id: String,
    /// Where it comes from.
    pub origin: Origin,
    /// How light its terminal background is, from 0 (black) to 1 (white); the list is ordered by it.
    pub lightness: f32,
    /// Whether the app treats it as a light theme (the same test that picks the toolkit's light or dark mode).
    pub light: bool,
    /// The few colours the settings list draws before its name.
    pub preview: Preview,
}

/// The tokens a preview shows as thin bars after the three areas: the accent and ANSI red, green, yellow, blue, magenta
/// and cyan (ANSI 1 to 6), in this order.
pub const PREVIEW_TOKENS: [&str; PREVIEW_COLOURS] = [
    "accent", "ansi1", "ansi2", "ansi3", "ansi4", "ansi5", "ansi6",
];

/// How many bars a [`Preview`] shows after the three areas.
pub const PREVIEW_COLOURS: usize = 7;

/// The basic colours of a theme, for the picture before its name in the settings list: the three areas of the window
/// (two narrow, one wide, like the columns), the terminal text on the wide one, and a bar for each of a few colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preview {
    /// The machines column's colour (the `popover` token), `[red, green, blue]`.
    pub machines: [u8; 3],
    /// The spaces column's colour (the `chrome` token).
    pub spaces: [u8; 3],
    /// The terminal's page colour (the `background` token).
    pub pane: [u8; 3],
    /// The terminal's text colour (the `terminal_foreground` token), drawn as a small piece in the middle of the pane.
    pub text: [u8; 3],
    /// The bars, in the order of [`PREVIEW_TOKENS`].
    pub colours: [[u8; 3]; PREVIEW_COLOURS],
}

/// The preview of a theme.
///
/// # Parameters
/// - `theme`: the resolved tokens.
///
/// # Returns
/// The colours of the tokens; a missing or unreadable token is magenta, like everywhere else, so a mistake shows.
/// TEST:dogr-theme::catalog::tests[a_preview_holds_the_three_areas_the_text_and_seven_colours_in_order]
pub fn preview(theme: &Theme) -> Preview {
    let read =
        |token: &str| rgba(theme, token).map_or([0xff, 0x00, 0xff], |[r, g, b, _]| [r, g, b]);
    Preview {
        machines: read("popover"),
        spaces: read("chrome"),
        pane: read("background"),
        text: read("terminal_foreground"),
        colours: PREVIEW_TOKENS.map(read),
    }
}

/// A theme file that could not be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The file's name.
    pub file: String,
    /// Why it was refused (herdr-app's own complaint about the file).
    pub reason: String,
}

/// How light a theme is: the luminance of its terminal background (the same weights as `is_light`).
///
/// # Parameters
/// - `theme`: the resolved tokens.
///
/// # Returns
/// A number from 0 to 1; 0 when the background token is missing.
pub fn lightness(theme: &Theme) -> f32 {
    rgba(theme, "background").map_or(0.0, |[r, g, b, _]| {
        (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) / 255.0
    })
}

/// What the list says about a theme.
///
/// # Parameters
/// - `id`: its name.
/// - `origin`: where it comes from.
/// - `theme`: its resolved tokens.
fn entry(id: &str, origin: Origin, theme: &Theme) -> Entry {
    Entry {
        id: id.to_owned(),
        origin,
        lightness: lightness(theme),
        light: crate::is_light_theme(theme),
        preview: preview(theme),
    }
}

/// Works out the shipped themes.
///
/// # Returns
/// Their entries by name, and the files that could not be used.
fn read_shipped() -> (HashMap<String, Entry>, Vec<Problem>) {
    // The `dogr` theme and the presets are known by name even when no folder is embedded.
    let entries = crate::PRESETS
        .iter()
        .copied()
        .chain([crate::DEFAULT_NAME])
        .chain(SHIPPED.iter().map(|(name, _)| *name))
        .filter_map(|name| {
            let theme = by_name(name)?;
            Some((name.to_owned(), entry(name, Origin::Shipped, &theme)))
        })
        .collect();
    // A shipped file that does not parse is a build mistake, not the person's: it is reported like any other.
    let problems = SHIPPED
        .iter()
        .filter_map(|(name, text)| {
            let reason = from_json(name, text).err()?;
            Some(Problem {
                file: format!("{name}.json"),
                reason,
            })
        })
        .collect();
    (entries, problems)
}

/// The themes to choose from.
pub struct Catalog {
    /// The person's themes folder, if there is one.
    user_dir: Option<PathBuf>,
    /// The shipped themes by name. They cannot change while the app runs, so they are worked out once.
    shipped: HashMap<String, Entry>,
    /// The shipped files that could not be used (a build mistake).
    shipped_problems: Vec<Problem>,
    /// The list, lightest first.
    entries: Vec<Entry>,
    /// The resolved tokens of the person's themes by name.
    user: HashMap<String, Theme>,
    /// The files that could not be used.
    problems: Vec<Problem>,
}

impl Catalog {
    /// Reads the shipped themes and the person's folder.
    ///
    /// # Parameters
    /// - `user_dir`: the folder with the person's theme files (it may not exist), or `None` for no such folder.
    pub fn new(user_dir: Option<&Path>) -> Catalog {
        let (shipped, shipped_problems) = read_shipped();
        let mut catalog = Catalog {
            user_dir: user_dir.map(Path::to_path_buf),
            shipped,
            shipped_problems,
            entries: Vec::new(),
            user: HashMap::new(),
            problems: Vec::new(),
        };
        catalog.read_folder();
        catalog.build_list();
        catalog
    }

    /// Reads the person's folder again. The window does this whenever the list of themes comes into view, so it leaves the
    /// shipped themes alone and is cheap when nothing changed.
    ///
    /// # Returns
    /// Whether a theme or a problem of the folder is another one than before.
    // TEST:catalog::tests[reading_the_folder_again_tells_whether_it_changed]
    pub fn refresh(&mut self) -> bool {
        let user = std::mem::take(&mut self.user);
        let problems = std::mem::take(&mut self.problems);
        self.read_folder();
        let changed = user != self.user || problems != self.problems;
        if changed {
            self.build_list();
        }
        changed
    }

    /// Makes the list from the shipped themes and the person's own, which replace a shipped one of the same name.
    fn build_list(&mut self) {
        let mut entries = self.shipped.clone();
        for (name, theme) in &self.user {
            entries.insert(name.clone(), entry(name, Origin::User, theme));
        }
        let mut list: Vec<Entry> = entries.into_values().collect();
        list.sort_by(|a, b| {
            b.lightness
                .total_cmp(&a.lightness)
                .then_with(|| a.id.to_lowercase().cmp(&b.id.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
        self.entries = list;
    }

    /// Reads the `.json` files of the person's folder into `user` and `problems`. A missing folder is not a problem.
    fn read_folder(&mut self) {
        self.user.clear();
        self.problems.clone_from(&self.shipped_problems);
        let Some(Ok(read)) = self.user_dir.as_deref().map(std::fs::read_dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        files.sort();
        for path in files {
            let file = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let stem = path
                .file_stem()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let outcome = std::fs::read_to_string(&path)
                .map_err(|e| format!("cannot read the file ({e})"))
                .and_then(|text| from_json(&stem, &text));
            // herdr-app's parser starts its message with `themes/<name>.json: `; the file name is already shown beside it.
            let outcome = outcome.map_err(|reason| {
                reason
                    .strip_prefix(&format!("themes/{stem}.json: "))
                    .map_or(reason.clone(), str::to_owned)
            });
            match outcome {
                Ok(theme) => {
                    self.user.insert(stem, theme);
                }
                Err(reason) => self.problems.push(Problem { file, reason }),
            }
        }
    }

    /// The themes, lightest first (equally light ones by name).
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The theme files that could not be used.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// The person's themes folder, if the catalog has one.
    pub fn user_dir(&self) -> Option<&Path> {
        self.user_dir.as_deref()
    }

    /// The tokens of a theme of the list.
    ///
    /// # Parameters
    /// - `id`: the theme's name.
    ///
    /// # Returns
    /// The resolved tokens (the person's file first, then the shipped one), or `None` for a name not in the list.
    pub fn theme(&self, id: &str) -> Option<Theme> {
        self.user.get(id).cloned().or_else(|| by_name(id))
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, Origin, PREVIEW_TOKENS, SHIPPED, lightness, preview};
    use crate::{DEFAULT_NAME, PRESETS, by_name, rgba};

    /// A scratch folder that removes itself.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir =
                std::env::temp_dir().join(format!("dogr-theme-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch dir");
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A theme file with the given terminal background (and plain other colours).
    fn file(background: &str) -> String {
        let ansi: Vec<String> = (0..16)
            .map(|i| format!("\"#{:02x}{:02x}{:02x}\"", i * 10, 20, 30))
            .collect();
        format!(
            "{{\"background\":\"{background}\",\"foreground\":\"#808080\",\"selection\":\"#404040\",\"cursor\":\"#808080\",\"ansi\":[{}]}}",
            ansi.join(",")
        )
    }

    #[test]
    fn the_list_runs_from_light_to_dark_and_always_has_the_default() {
        let catalog = Catalog::new(None);
        let list = catalog.entries();
        assert!(list.iter().any(|e| e.id == DEFAULT_NAME));
        for name in PRESETS {
            assert!(list.iter().any(|e| e.id == *name), "preset {name}");
        }
        assert!(list.windows(2).all(|w| w[0].lightness >= w[1].lightness));
        assert!(list.iter().all(|e| e.origin == Origin::Shipped));
    }

    #[test]
    fn a_user_theme_is_listed_and_replaces_a_shipped_one_of_the_same_name() {
        let scratch = Scratch::new("user");
        std::fs::write(scratch.0.join("0-whiteout.json"), file("#ffffff")).unwrap();
        std::fs::write(scratch.0.join("graphite.json"), file("#fefefe")).unwrap();
        let catalog = Catalog::new(Some(&scratch.0));
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let list = catalog.entries();
        // Several shipped themes are pure white too; equally light themes go by name, and "0-" sorts first.
        assert_eq!(list[0].id, "0-whiteout");
        assert_eq!(list[0].origin, Origin::User);
        // `graphite` appears once and is now the person's file.
        let graphite: Vec<_> = list.iter().filter(|e| e.id == "graphite").collect();
        assert_eq!(graphite.len(), 1);
        assert_eq!(graphite[0].origin, Origin::User);
        let tokens = catalog.theme("graphite").expect("theme");
        assert_eq!(rgba(&tokens, "background"), Some([0xfe, 0xfe, 0xfe, 255]));
    }

    #[test]
    fn a_file_that_cannot_be_used_is_reported_and_left_out() {
        let scratch = Scratch::new("bad");
        std::fs::write(scratch.0.join("broken.json"), "{ not json").unwrap();
        std::fs::write(scratch.0.join("fine.json"), file("#101010")).unwrap();
        std::fs::write(scratch.0.join("notes.txt"), "ignored").unwrap();
        let catalog = Catalog::new(Some(&scratch.0));
        assert_eq!(catalog.problems().len(), 1);
        assert_eq!(catalog.problems()[0].file, "broken.json");
        assert!(!catalog.problems()[0].reason.is_empty());
        // The parser's own `themes/<name>.json: ` prefix is cut: the file name is shown beside the reason.
        assert!(
            !catalog.problems()[0].reason.starts_with("themes/"),
            "{}",
            catalog.problems()[0].reason
        );
        assert!(catalog.entries().iter().any(|e| e.id == "fine"));
        assert!(!catalog.entries().iter().any(|e| e.id == "broken"));
    }

    #[test]
    fn reading_the_folder_again_tells_whether_it_changed() {
        let scratch = Scratch::new("refresh");
        let mut catalog = Catalog::new(Some(&scratch.0));
        let shipped = catalog.entries().len();
        assert!(!catalog.refresh());
        // A new file, and one with the name of a shipped theme.
        let (later, graphite) = (
            scratch.0.join("later.json"),
            scratch.0.join("graphite.json"),
        );
        std::fs::write(&later, file("#222222")).unwrap();
        std::fs::write(&graphite, file("#fefefe")).unwrap();
        assert!(catalog.refresh());
        assert!(catalog.entries().iter().any(|e| e.id == "later"));
        assert_eq!(catalog.entries().len(), shipped + 1);
        assert!(!catalog.refresh());
        // A file that was edited, then one that broke.
        std::fs::write(&later, file("#333333")).unwrap();
        assert!(catalog.refresh());
        let tokens = catalog.theme("later").expect("theme");
        assert_eq!(rgba(&tokens, "background"), Some([0x33, 0x33, 0x33, 255]));
        std::fs::write(&later, "{ not json").unwrap();
        assert!(catalog.refresh());
        assert_eq!(catalog.problems().len(), 1);
        assert!(!catalog.refresh());
        // Without the files the shipped theme of that name is back and nothing is left to report.
        std::fs::remove_file(&later).unwrap();
        std::fs::remove_file(&graphite).unwrap();
        assert!(catalog.refresh());
        assert!(catalog.problems().is_empty());
        assert_eq!(catalog.entries().len(), shipped);
        assert!(
            catalog
                .entries()
                .iter()
                .all(|e| e.origin == Origin::Shipped)
        );
    }

    #[test]
    fn a_missing_folder_is_not_a_problem() {
        let catalog = Catalog::new(Some(std::path::Path::new("/nonexistent/dogr-themes")));
        assert!(catalog.problems().is_empty());
        assert!(!catalog.entries().is_empty());
    }

    #[test]
    fn lightness_follows_the_background() {
        let white = by_name("paper").expect("paper");
        let dark = by_name("ink").expect("ink");
        assert!(lightness(&white) > 0.5 && lightness(&dark) < 0.5);
    }

    #[test]
    fn a_preview_holds_the_three_areas_the_text_and_seven_colours_in_order() {
        let theme = by_name("dogr").expect("dogr");
        let p = preview(&theme);
        let byte = |token: &str| {
            let [r, g, b, _] = rgba(&theme, token).expect(token);
            [r, g, b]
        };
        // The areas are the columns' own colours: machines, spaces, terminal; the text sits on the terminal.
        assert_eq!(p.machines, byte("popover"));
        assert_eq!(p.spaces, byte("chrome"));
        assert_eq!(p.pane, byte("background"));
        assert_eq!(p.text, byte("terminal_foreground"));
        assert_eq!(p.colours.len(), PREVIEW_TOKENS.len());
        for (colour, token) in p.colours.iter().zip(PREVIEW_TOKENS) {
            assert_eq!(*colour, byte(token), "{token}");
        }
        // The first bar is the accent and the second is ANSI red: the order the settings list relies on.
        assert_eq!(p.colours[0], byte("accent"));
        assert_eq!(p.colours[1], byte("ansi1"));
        // Every entry of the catalog carries its own preview.
        let catalog = Catalog::new(None);
        let entry = catalog
            .entries()
            .iter()
            .find(|e| e.id == "dogr")
            .expect("dogr listed");
        assert_eq!(entry.preview, p);
    }

    #[test]
    fn every_entry_says_whether_it_is_light_the_way_the_app_does() {
        let catalog = Catalog::new(None);
        assert!(catalog.entries().iter().any(|e| e.light));
        assert!(catalog.entries().iter().any(|e| !e.light));
        for entry in catalog.entries() {
            let theme = catalog.theme(&entry.id).expect("listed theme");
            assert_eq!(entry.light, crate::is_light_theme(&theme), "{}", entry.id);
            // The list runs from light to dark, so the flag agrees with the order's own measure.
            assert_eq!(entry.light, entry.lightness > 0.5, "{}", entry.id);
        }
    }

    /// Every shipped theme file parses, and gives every colour the app reads (when a themes folder is embedded).
    #[test]
    fn every_shipped_theme_gives_all_the_colours_the_app_reads() {
        if SHIPPED.is_empty() {
            eprintln!("skipped: no shipped themes folder was embedded");
            return;
        }
        let mut tokens: Vec<String> = [
            "background",
            "terminal_foreground",
            "foreground",
            "selection",
            "cursor",
            "canvas",
            "chrome",
            "popover",
            "raised",
            "hover",
            "selected",
            "border",
            "input",
            "muted",
            "dim",
            "accent",
            "accent_foreground",
            "working",
            "blocked",
            "done",
            "idle",
        ]
        .iter()
        .map(|t| (*t).to_owned())
        .collect();
        tokens.extend((0..16).map(|i| format!("ansi{i}")));
        let catalog = Catalog::new(None);
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        for (name, _) in SHIPPED {
            let theme = catalog
                .theme(name)
                .unwrap_or_else(|| panic!("{name} has no tokens"));
            for token in &tokens {
                assert!(rgba(&theme, token).is_some(), "{name}: token {token}");
            }
        }
    }
}
