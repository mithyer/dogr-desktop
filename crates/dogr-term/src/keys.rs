//! What a key press sends to the program: GPUI keystrokes described to libghostty, which encodes them in the mode
//! the program asked for (legacy, kitty keyboard, modifyOtherKeys, win32 input).
//!
//! DOGR: `key_bytes`, `control_alias_bytes` and `map_key` are copied from herdr-app `src/terminal.rs` at 2d1464e
//! (Apache-2.0, see NOTICE). Changes are marked `DOGR:`. Left out: the Windows native character input check and the
//! Option side (`GHOSTTY_MODS_ALT_SIDE`), which need fields of herdr-app's patched GPUI.

use crate::vt::{OptionAsAlt, Vt};
use ghostty_sys::*;
use gpui_kit::Keystroke;

/// What a key press sends to the program: the key described to libghostty,
/// which encodes it once, in the mode the program asked for (as Ghostty does).
///
/// # Parameters
/// - `vt`: the program's screen state (its keyboard modes decide the encoding; `vt.option_as_alt` the Option key).
/// - `k`: the key press as GPUI reports it.
///
/// # Returns
/// The bytes to send, or `None` when the key sends nothing.
// TEST:keys::tests[common_keys_use_the_legacy_encoding, option_sends_alt_only_when_configured]
pub fn key_bytes(vt: &mut Vt, k: &Keystroke) -> Option<Vec<u8>> {
    let m = k.modifiers;
    // libghostty leaves these aliases to fixterms, but GPUI drops their
    // control text. Legacy needs explicit aliases; negotiated modes keep the chord.
    if !vt.win32.on && vt.kitty_keyboard_flags() == 0 && m.control && !m.alt && !m.platform && !m.function {
        let alias = match k.key.as_str() {
            "[" if !m.shift => Some((GHOSTTY_KEY_BRACKET_LEFT, GHOSTTY_KEY_ESCAPE)),
            "i" if !m.shift => Some((GHOSTTY_KEY_I, GHOSTTY_KEY_TAB)),
            "m" if !m.shift => Some((GHOSTTY_KEY_M, GHOSTTY_KEY_ENTER)),
            _ => None,
        };
        if let Some((key, alias)) = alias {
            let legacy = vt.encode_key(alias, 0, 0, None, None);
            return Some(control_alias_bytes(vt, key, &k.key, false, legacy));
        }
        if matches!(k.key.as_str(), "-" | "_") {
            let shifted = m.shift || k.key == "_";
            let text = if shifted { "_" } else { "-" };
            return Some(control_alias_bytes(vt, GHOSTTY_KEY_MINUS, text, shifted, vec![0x1f]));
        }
    }
    if vt.win32.on && vt.kitty_keyboard_flags() == 0 {
        if k.key == "enter" && (m.shift || m.control || m.alt) {
            return Some(crate::win32_keys::enter(m.shift, m.control, m.alt));
        }
        // ConPTY combines a bare Escape with the next key as an Alt chord.
        if k.key == "escape" {
            return Some(crate::win32_keys::escape(m.shift, m.control, m.alt));
        }
    }
    let Some((key, shifted, unshifted)) = map_key(&k.key) else {
        return k.key_char.as_ref().map(|text| text.as_bytes().to_vec());
    };
    let mut mods: GhosttyMods = 0;
    if m.shift || shifted {
        mods |= GHOSTTY_MODS_SHIFT as GhosttyMods;
    }
    if m.control {
        mods |= GHOSTTY_MODS_CTRL as GhosttyMods;
    }
    if m.alt {
        mods |= GHOSTTY_MODS_ALT as GhosttyMods;
    }
    if m.platform {
        mods |= GHOSTTY_MODS_SUPER as GhosttyMods;
    }
    let text = match k.key.as_str() {
        "space" => Some(" ".to_owned()),
        _ => k.key_char.clone(),
    };
    // macOS translates Option into text unless it is configured as Alt.
    // That text can be ASCII too (Slovenian Shift-Option-2 -> "@").
    // Other platforms keep Alt shortcuts unless they produced non-ASCII text.
    let mut consumed = mods & GHOSTTY_MODS_SHIFT as GhosttyMods;
    // DOGR: herdr-app asks its patched GPUI which Option key was pressed (`option_side`); gpui-fast does not say, so
    // any configured side counts for both. The key's own name (`s` for Option+S) is what Alt sends, not the composed text.
    let option_as_alt = cfg!(target_os = "macos") && vt.option_as_alt != OptionAsAlt::None;
    if m.alt && !option_as_alt && text.as_deref().is_some_and(|t| !t.is_empty() && (cfg!(target_os = "macos") || !t.is_ascii())) {
        consumed |= GHOSTTY_MODS_ALT as GhosttyMods;
    }
    Some(vt.encode_key(key, mods, consumed, text.as_deref(), unshifted))
}

fn control_alias_bytes(vt: &mut Vt, key: GhosttyKey, text: &str, shifted: bool, legacy: Vec<u8>) -> Vec<u8> {
    // libghostty has no mode-2 getter. Probe with printable base text so its
    // encoder can preserve the chord when modifyOtherKeys requests CSI 27.
    let mods = GHOSTTY_MODS_CTRL as GhosttyMods | if shifted { GHOSTTY_MODS_SHIFT as GhosttyMods } else { 0 };
    let encoded = vt.encode_key(key, mods, 0, Some(text), text.chars().next());
    if encoded.starts_with(b"\x1b[27;") { encoded } else { legacy }
}

fn map_key(key: &str) -> Option<(GhosttyKey, bool, Option<char>)> {
    let named = match key {
        "enter" => GHOSTTY_KEY_ENTER,
        "tab" => GHOSTTY_KEY_TAB,
        "escape" => GHOSTTY_KEY_ESCAPE,
        "backspace" => GHOSTTY_KEY_BACKSPACE,
        "space" => return Some((GHOSTTY_KEY_SPACE, false, Some(' '))),
        "delete" => GHOSTTY_KEY_DELETE,
        "insert" => GHOSTTY_KEY_INSERT,
        "home" => GHOSTTY_KEY_HOME,
        "end" => GHOSTTY_KEY_END,
        "pageup" => GHOSTTY_KEY_PAGE_UP,
        "pagedown" => GHOSTTY_KEY_PAGE_DOWN,
        "up" => GHOSTTY_KEY_ARROW_UP,
        "down" => GHOSTTY_KEY_ARROW_DOWN,
        "left" => GHOSTTY_KEY_ARROW_LEFT,
        "right" => GHOSTTY_KEY_ARROW_RIGHT,
        _ => GHOSTTY_KEY_UNIDENTIFIED,
    };
    if named != GHOSTTY_KEY_UNIDENTIFIED {
        return Some((named, false, None));
    }
    // C enums are int on Linux and unsigned on macOS, so offsets take the constants' own type.
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
        && (1..=12).contains(&n)
    {
        return Some((GHOSTTY_KEY_F1 + (n - 1) as GhosttyKey, false, None));
    }
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    const SHIFTED: &[(char, char)] = &[
        ('~', '`'), ('!', '1'), ('@', '2'), ('#', '3'), ('$', '4'), ('%', '5'), ('^', '6'), ('&', '7'),
        ('*', '8'), ('(', '9'), (')', '0'), ('_', '-'), ('+', '='), ('{', '['), ('}', ']'), ('|', '\\'),
        (':', ';'), ('"', '\''), ('<', ','), ('>', '.'), ('?', '/'),
    ];
    let (base, shifted) = match SHIFTED.iter().find(|(s, _)| *s == c) {
        Some((_, b)) => (*b, true),
        None => (c, false),
    };
    let code = match base {
        'a'..='z' => GHOSTTY_KEY_A + (base as u8 - b'a') as GhosttyKey,
        '0'..='9' => GHOSTTY_KEY_DIGIT_0 + (base as u8 - b'0') as GhosttyKey,
        '`' => GHOSTTY_KEY_BACKQUOTE,
        '\\' => GHOSTTY_KEY_BACKSLASH,
        '[' => GHOSTTY_KEY_BRACKET_LEFT,
        ']' => GHOSTTY_KEY_BRACKET_RIGHT,
        ',' => GHOSTTY_KEY_COMMA,
        '=' => GHOSTTY_KEY_EQUAL,
        '-' => GHOSTTY_KEY_MINUS,
        '.' => GHOSTTY_KEY_PERIOD,
        '\'' => GHOSTTY_KEY_QUOTE,
        ';' => GHOSTTY_KEY_SEMICOLON,
        '/' => GHOSTTY_KEY_SLASH,
        _ => GHOSTTY_KEY_UNIDENTIFIED,
    };
    Some((code, shifted, Some(base)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::Modifiers;

    /// A keystroke as GPUI reports a typed character: the key name and the text it makes.
    fn typed(key: &str, text: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke { modifiers, key: key.into(), key_char: Some(text.into()) }
    }

    /// DOGR: the common keys reach the program in the legacy encoding; arrows follow the program's cursor-key mode.
    #[test]
    fn common_keys_use_the_legacy_encoding() {
        let mut vt = Vt::new(80, 24);
        assert_eq!(key_bytes(&mut vt, &typed("a", "a", Modifiers::default())).unwrap(), b"a");
        assert_eq!(key_bytes(&mut vt, &Keystroke::parse("enter").unwrap()).unwrap(), b"\r");
        assert_eq!(key_bytes(&mut vt, &Keystroke::parse("up").unwrap()).unwrap(), b"\x1b[A");
        assert_eq!(key_bytes(&mut vt, &Keystroke::parse("ctrl-c").unwrap()).unwrap(), b"\x03");
        // Ctrl+[ is Escape and Ctrl+I is Tab in the legacy encoding (the aliases the first block of `key_bytes` adds).
        assert_eq!(key_bytes(&mut vt, &Keystroke::parse("ctrl-[").unwrap()).unwrap(), b"\x1b");
        assert_eq!(key_bytes(&mut vt, &Keystroke::parse("ctrl-i").unwrap()).unwrap(), b"\t");
        // A program that asks for application cursor keys (DECCKM) gets `ESC O A`.
        vt.write(b"\x1b[?1h");
        assert_eq!(key_bytes(&mut vt, &Keystroke::parse("up").unwrap()).unwrap(), b"\x1bOA");
    }

    /// DOGR: on a Mac, Option+B sends Alt+B (`ESC b`) once Option is set as Alt, and the composed character otherwise.
    #[cfg(target_os = "macos")]
    #[test]
    fn option_sends_alt_only_when_configured() {
        let option = Modifiers { alt: true, ..Default::default() };
        let mut vt = Vt::new(80, 24);
        assert_eq!(key_bytes(&mut vt, &typed("b", "\u{222b}", option)).unwrap(), "\u{222b}".as_bytes());
        vt.option_as_alt = OptionAsAlt::Both;
        assert_eq!(key_bytes(&mut vt, &typed("b", "\u{222b}", option)).unwrap(), b"\x1bb");
    }
}
