//! The texts of the app. Every user-visible text is a key of the shared table (AGENTS.md rule 5), never a literal.
//!
//! The table is the iOS app's `strings.csv` (twelve languages, English is the source), embedded at build time by
//! `build.rs`. Use [`t`] for a plain text and [`tf`] for one with `%lld` or `%@` places, which are filled in order.
//! Data that is not language (names, paths, key caps) is shown as it is, not through this module.
use gpui_kit::SharedString;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::{Arc, RwLock};

/// The table text (`table,key,en,de,es,ko,ja,zh,zh-TW,ru,it,fr,pt,tr`), or empty when the build found no file.
const EMBEDDED: &str = include_str!(concat!(env!("OUT_DIR"), "/strings.csv"));

/// The language columns of the table, in table order. `zh` is simplified, `zh-TW` traditional Chinese.
pub const LANGUAGES: [&str; 12] = [
    "en", "de", "es", "ko", "ja", "zh", "zh-TW", "ru", "it", "fr", "pt", "tr",
];

/// The texts of the `Localizable` table in one language.
pub struct Strings {
    /// The language's column in a row.
    column: usize,
    /// The English column in a row (the fallback).
    english: usize,
    /// Key to the row's fields, in header order.
    rows: HashMap<String, Vec<String>>,
}

impl Strings {
    /// Reads a table.
    ///
    /// # Parameters
    /// - `table`: the csv text with its header line.
    /// - `language`: a column name of [`LANGUAGES`]; an unknown one gives English.
    ///
    /// # Returns
    /// The texts of the `Localizable` rows (the other tables are for iOS only); empty for an empty or broken table.
    pub fn parse(table: &str, language: &str) -> Strings {
        let mut reader = csv::ReaderBuilder::new()
            .flexible(true)
            .from_reader(table.as_bytes());
        let header: Vec<String> = reader
            .headers()
            .map(|h| h.iter().map(str::to_owned).collect())
            .unwrap_or_default();
        let english = header.iter().position(|h| h == "en").unwrap_or(0);
        let column = header.iter().position(|h| h == language).unwrap_or(english);
        let mut rows = HashMap::new();
        for record in reader.records().flatten() {
            // Column 0 is the table, column 1 the key.
            if record.get(0) == Some("Localizable")
                && let Some(key) = record.get(1)
            {
                rows.insert(key.to_owned(), record.iter().map(str::to_owned).collect());
            }
        }
        Strings {
            column,
            english,
            rows,
        }
    }

    /// The text of a key in the language; the English text when the language has none; the key itself when the table
    /// has no such row (so a missing text is visible, not blank).
    ///
    /// # Parameters
    /// - `key`: the table key, such as `stage.machines`.
    pub fn text(&self, key: &str) -> String {
        let Some(row) = self.rows.get(key) else {
            return key.to_owned();
        };
        let non_empty = |i: usize| row.get(i).filter(|s| !s.is_empty());
        non_empty(self.column)
            .or_else(|| non_empty(self.english))
            .map_or_else(|| key.to_owned(), Clone::clone)
    }

    /// The text of a key with its `%lld` and `%@` places filled in order.
    ///
    /// # Parameters
    /// - `key`: the table key.
    /// - `args`: the values, one for each place, in the order the places appear.
    pub fn text_with(&self, key: &str, args: &[&dyn Display]) -> String {
        fill(&self.text(key), args)
    }
}

/// Fills the `%lld` and `%@` places of a text, in order. A place with no value is left as it is.
///
/// # Parameters
/// - `template`: the text with places.
/// - `args`: the values.
///
/// # Returns
/// The finished text.
/// TEST:i18n::tests[places_are_filled_in_order]
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(template.len() + 8);
    let mut rest = template;
    let mut next = args.iter();
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        let place = ["%lld", "%@"].into_iter().find(|p| after.starts_with(p));
        match (place, place.and_then(|_| next.next())) {
            (Some(p), Some(value)) => {
                out.push_str(&value.to_string());
                rest = &after[p.len()..];
            }
            // Not a place (or no value left): keep the percent sign and go on after it.
            _ => {
                out.push('%');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The table column for a language or locale tag.
///
/// # Parameters
/// - `tag`: a column name, or a system locale such as `zh-Hans-CN`, `zh_TW`, `pt-BR`, `de`.
///
/// # Returns
/// A column name of [`LANGUAGES`]; `en` for a language the table does not have.
/// TEST:i18n::tests[locale_tags_map_to_columns]
pub fn column_for(tag: &str) -> &'static str {
    let lower = tag.trim().to_lowercase().replace('_', "-");
    if lower.starts_with("zh") {
        // Traditional Chinese is named by its script (Hant) or by Taiwan, Hong Kong and Macau.
        let traditional =
            lower.contains("hant") || ["-tw", "-hk", "-mo"].iter().any(|r| lower.ends_with(r));
        return if traditional { "zh-TW" } else { "zh" };
    }
    let primary = lower.split('-').next().unwrap_or("");
    LANGUAGES
        .iter()
        .copied()
        .find(|l| *l == primary)
        .unwrap_or("en")
}

/// Picks the language to show from the three places it can come from.
///
/// # Parameters
/// - `forced`: the `DOGR_LANG` environment variable (for pictures and checks); it wins when set.
/// - `setting`: the person's choice: a language column, or `system` / empty / `None` for no choice.
/// - `system`: the system's locale tag.
///
/// # Returns
/// A column name of [`LANGUAGES`]; English when nothing is known.
/// TEST:i18n::tests[the_environment_beats_the_setting_which_beats_the_system]
pub fn choose(forced: Option<&str>, setting: Option<&str>, system: Option<&str>) -> &'static str {
    if let Some(forced) = forced.filter(|f| !f.trim().is_empty()) {
        return column_for(forced);
    }
    if let Some(chosen) = setting.filter(|s| !s.trim().is_empty() && *s != "system") {
        return column_for(chosen);
    }
    system.map_or("en", column_for)
}

/// The language to show at start: `DOGR_LANG` if set, else the stored choice, else the system's, else English.
///
/// # Parameters
/// - `setting`: the stored language setting (`None` or `system` for no choice).
pub fn detect_with(setting: Option<&str>) -> &'static str {
    let forced = std::env::var("DOGR_LANG").ok();
    choose(
        forced.as_deref(),
        setting,
        sys_locale::get_locale().as_deref(),
    )
}

/// The texts in use and their language. `None` until the first use. A lock, not a one-time cell, because the settings
/// page switches the language while the app runs.
static CURRENT: RwLock<Option<(&'static str, Arc<Strings>)>> = RwLock::new(None);

/// The texts in use (the detected language, read from the embedded table at the first call).
fn current() -> Arc<Strings> {
    if let Some((_, strings)) = CURRENT.read().expect("texts lock").as_ref() {
        return strings.clone();
    }
    let mut guard = CURRENT.write().expect("texts lock");
    let (_, strings) = guard.get_or_insert_with(|| {
        let language = detect_with(None);
        (language, Arc::new(Strings::parse(EMBEDDED, language)))
    });
    strings.clone()
}

/// Switches the language of every text asked for after this call.
///
/// # Parameters
/// - `tag`: a column name or locale tag; an unknown one gives English.
// TEST:i18n::tests[switching_the_language_changes_the_texts]
pub fn set_language(tag: &str) {
    let language = column_for(tag);
    *CURRENT.write().expect("texts lock") =
        Some((language, Arc::new(Strings::parse(EMBEDDED, language))));
}

/// Switches the language to a saved setting: a language column, or `system` for the system's language.
///
/// Unlike the start, the environment variable `DOGR_LANG` does not win here: the person has just chosen.
///
/// # Parameters
/// - `setting`: the language setting.
pub fn set_from_setting(setting: &str) {
    set_language(choose(
        None,
        Some(setting),
        sys_locale::get_locale().as_deref(),
    ));
}

/// The column of the language in use.
pub fn language() -> &'static str {
    current();
    CURRENT
        .read()
        .expect("texts lock")
        .as_ref()
        .map_or("en", |(language, _)| language)
}

/// The text of a key in the language in use.
///
/// # Parameters
/// - `key`: the table key.
pub fn t(key: &str) -> SharedString {
    current().text(key).into()
}

/// The text of a key with its places filled.
///
/// # Parameters
/// - `key`: the table key.
/// - `args`: the values, in the order of the places.
pub fn tf(key: &str, args: &[&dyn Display]) -> SharedString {
    current().text_with(key, args).into()
}

/// Checks that a key has a text in every language of the table. For the tests of the modules whose keys are chosen in
/// code (a table, a `match`) and so are not found by the scan of the literal calls below.
///
/// # Parameters
/// - `key`: the key.
///
/// # Returns
/// `Ok` when every language has a text for it (or the build had no table, where nothing can be said), else the first
/// language that lacks it.
// TEST:i18n::tests[every_key_in_the_code_has_twelve_texts]
#[cfg(test)]
pub(crate) fn twelve_texts(key: &str) -> Result<(), String> {
    if EMBEDDED.is_empty() {
        return Ok(());
    }
    for language in LANGUAGES {
        let strings = Strings::parse(EMBEDDED, language);
        let text = strings
            .rows
            .get(key)
            .and_then(|row| row.get(strings.column))
            .map(String::as_str);
        if !text.is_some_and(|s| !s.is_empty()) {
            return Err(format!("key {key:?} has no {language} text"));
        }
    }
    Ok(())
}

/// Checks that a parameterized key has a text in all twelve languages and that filling `args` leaves no `%@` or `%lld`
/// place behind.
///
/// # Parameters
/// - `key`: the key.
/// - `args`: the placeholder values to format with.
///
/// # Returns
/// Each language tag with its formatted text, or why a language failed.
#[cfg(test)]
pub(crate) fn twelve_texts_with(
    key: &str,
    args: &[&dyn Display],
) -> Result<Vec<(&'static str, String)>, String> {
    twelve_texts(key)?;
    if EMBEDDED.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(LANGUAGES.len());
    for language in LANGUAGES {
        let strings = Strings::parse(EMBEDDED, language);
        let formatted = strings.text_with(key, args);
        if formatted.contains("%@") || formatted.contains("%lld") {
            return Err(format!(
                "key {key:?} in {language} left an unfilled place: {formatted:?}"
            ));
        }
        out.push((language, formatted));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_filled_in_order() {
        assert_eq!(
            fill("Spaces %lld \u{b7} Panes %lld", &[&2, &5]),
            "Spaces 2 \u{b7} Panes 5"
        );
        assert_eq!(
            fill("Use \u{201c}%@\u{201d}", &[&"Mac"]),
            "Use \u{201c}Mac\u{201d}"
        );
        // Too few values: the place stays; a lone percent sign stays.
        assert_eq!(fill("%lld of %lld, 50%", &[&1]), "1 of %lld, 50%");
    }

    #[test]
    fn locale_tags_map_to_columns() {
        for (tag, want) in [
            ("zh-Hans-CN", "zh"),
            ("zh_CN", "zh"),
            ("zh-Hant-TW", "zh-TW"),
            ("zh_HK", "zh-TW"),
            ("zh-TW", "zh-TW"),
            ("pt-BR", "pt"),
            ("de_DE", "de"),
            ("en-US", "en"),
            ("nl-NL", "en"),
            ("", "en"),
        ] {
            assert_eq!(column_for(tag), want, "{tag}");
        }
    }

    #[test]
    fn the_environment_beats_the_setting_which_beats_the_system() {
        assert_eq!(choose(Some("de"), Some("zh"), Some("fr")), "de");
        assert_eq!(choose(None, Some("zh-TW"), Some("fr")), "zh-TW");
        assert_eq!(choose(None, Some("system"), Some("fr-FR")), "fr");
        assert_eq!(choose(None, None, Some("pt-BR")), "pt");
        // An empty value counts as not set; nothing known gives English.
        assert_eq!(choose(Some(" "), Some(""), None), "en");
    }

    /// The language is process-wide, so this is the only test that changes it.
    #[test]
    fn switching_the_language_changes_the_texts() {
        if EMBEDDED.is_empty() {
            eprintln!("skipped: the texts table was not found at build time");
            return;
        }
        set_language("en");
        assert_eq!(language(), "en");
        let english = t("settings.title");
        set_language("zh");
        assert_eq!(language(), "zh");
        assert_ne!(t("settings.title"), english);
        set_language("xx");
        assert_eq!(language(), "en");
        assert_eq!(t("settings.title"), english);
    }

    #[test]
    fn a_language_falls_back_to_english_then_to_the_key() {
        let table = "table,key,en,de\nLocalizable,a,Hello,Hallo\nLocalizable,b,Only English,\nPush,c,Push text,Push Text\n";
        let de = Strings::parse(table, "de");
        assert_eq!(de.text("a"), "Hallo");
        assert_eq!(de.text("b"), "Only English");
        // Rows of another table and unknown keys give the key.
        assert_eq!(de.text("c"), "c");
        assert_eq!(de.text("nope"), "nope");
        // An unknown language is English; an empty table gives keys.
        assert_eq!(Strings::parse(table, "xx").text("a"), "Hello");
        assert_eq!(Strings::parse("", "de").text("a"), "a");
    }

    /// Every key the app's code asks for exists in the table and has a text in all twelve languages.
    /// Skipped when the build could not read the selected table, including an explicitly configured override.
    /// TEST:self (guards the keys used in `src/ui.rs` and the other modules)
    #[test]
    fn every_key_in_the_code_has_twelve_texts() {
        if EMBEDDED.is_empty() {
            eprintln!("skipped: the texts table was not found at build time");
            return;
        }
        // The calls of `t` and `tf` with a string literal, in every source file of this crate except this one.
        let call = regex::Regex::new(r#"\btf?\(\s*"([^"]+)""#).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        // Every `.rs` file under `src`, the ones in folders (`src/ui/...`) included.
        let mut files = Vec::new();
        let mut folders = vec![dir];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        let mut seen = 0;
        for path in files {
            // This file only has made-up keys in its own tests.
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("i18n.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            for capture in call.captures_iter(&source) {
                let key = &capture[1];
                if let Err(why) = twelve_texts(key) {
                    panic!("{}: {why}", path.display());
                }
                seen += 1;
            }
        }
        // The scan must find calls at all, or a changed call style would let this test pass for nothing.
        assert!(seen > 0, "no text calls found in the sources");
    }
}
