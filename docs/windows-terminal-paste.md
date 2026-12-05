# Windows terminal paste: diagnosis and proposed shortcuts

Recorded on 2026-12-05. The first part is a diagnosis and a recommendation. The owner chose a plan on the same day
(see "Decision and plan" at the end); nothing of it is implemented yet, so the current shortcuts are unchanged.

## What was reported

In Dogr on Windows, copied text was available in Notepad, and a remote shell running `cat` accepted ordinary typing.
The key comparison resolved the apparent local-versus-remote paste failure: `Ctrl+Shift+V` pasted successfully into
that remote terminal, but `Ctrl+V` did not. The report that `Ctrl+V` worked in a local terminal does not establish
which local program handled the key.

## Why the two keys behave differently

| Key in Dogr on Windows | Current behavior |
| --- | --- |
| `Ctrl+Shift+V` | Dogr reads the Windows clipboard. For text, it encodes the paste for the terminal and sends the bytes to the current pane, whether local or remote. |
| `Ctrl+V` | For plain text, Dogr sends the key to the terminal program, not the clipboard contents. A local program that implements paste can read the Windows clipboard. A remote program receiving the key has no access to that clipboard through the terminal input stream. |

The shortcut is selected in [`crates/dogr-term/src/input.rs`](../crates/dogr-term/src/input.rs); the two paths meet
in `TerminalView::key_down` in [`crates/dogr-term/src/view.rs`](../crates/dogr-term/src/view.rs). There is a separate
exception for pictures: for a remote pane, bare `Ctrl+V` can upload a clipboard picture and paste its path. That
exception does not make bare `Ctrl+V` a text-paste shortcut.

The shared `herdr-core` relay was also checked independently. In the source for `hc 0.1.23`,
[`relay_in`](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/remote/viewers.rs#L182-L215)
forwards terminal input to the remote channel without interpreting it as typing or paste. Two isolated `hc 0.1.23`
instances on macOS were connected over real loopback OpenSSH. A program reading the terminal bytes got identical
counts and SHA-256 digests on the local and SSH paths for six inputs: individual keys, a plain paste, a bracketed
paste in one frame or split across three frames, UTF-8 text with mixed line endings, and a 32 KiB paste. This was
not a Windows clipboard test or a test of the owner's actual SSH host. The user's successful `Ctrl+Shift+V` test is
the direct evidence that the reported Windows-to-remote path can carry clipboard text. No existing terminal
sessions or SSH files were changed by the isolated test.

## Proposed behavior, not yet implemented

On Windows, make `Ctrl+V` paste from the Windows clipboard in both local and remote panes. Keep `Ctrl+Shift+V`
working, and provide a separate, configurable shortcut that sends a literal `Ctrl+V` to the terminal program
without reading the clipboard. The exact alternate key and how the setting is exposed are not decided here.

Avoid choosing automatically based on whether a terminal program is open. Even an idle command prompt is a shell,
and some shells use `Ctrl+V` to quote the next keystroke. Vim uses it for visual block selection. A terminal can
observe display modes or recognize some programs, but neither tells it reliably whether the current program wants
that key or whether the user meant paste. An explicit second shortcut keeps both actions available and makes the
same key mean the same thing in each pane. The trade-off is that users of the program's original `Ctrl+V` would
use a different binding to send it.

Before implementing, decide how the new text-paste shortcut should coexist with the existing picture exception.
Verify the shortcut in an actual Windows Dogr window with a local shell and an SSH shell, check that
`Ctrl+Shift+V` still pastes, and verify in a program such as Vim that the alternate shortcut sends the original key.

## Decision and plan (2026-12-05)

### Options that were weighed

| Option | What it does | Advantage | Disadvantage |
| --- | --- | --- | --- |
| A. Second shortcut | `Ctrl+V` pastes; a new configurable key sends a literal `Ctrl+V` | Both actions keep a shortcut | The new key has to be invented (`Ctrl+Alt+...` is AltGr on many European keyboards), and it needs a key-binding screen |
| **B. Switch (chosen)** | On Windows `Ctrl+V` pastes by default; one setting turns that off; `Ctrl+Shift+V` stays; `Shift+Insert` also pastes | Same as Windows Terminal and VS Code; the least code; no invented key | Someone who needs the program's own `Ctrl+V` has to turn the switch off |
| C. Guess from the program | Look at the foreground program and decide | No setting | A terminal cannot tell paste from the program's own key (see above), so it guesses wrong sometimes |
| D. Leave it | Only tell people to use `Ctrl+Shift+V` | No risk | Windows users keep hitting the problem |

### Behavior after the change

| Situation | Result |
| --- | --- |
| Windows, switch on (default) | `Ctrl+V`, `Ctrl+Shift+V` and `Shift+Insert` paste from the Windows clipboard into the current pane, local or remote, through `TerminalView::paste` (text as bracketed or plain paste, files as paths, a picture as a file path; for a remote pane the file is sent first). |
| Windows, switch off | The same as today: `Ctrl+V` goes to the program; `Ctrl+Shift+V` and `Shift+Insert` paste. |
| macOS | Unchanged (`Cmd+V`). The switch is neither shown nor read. |
| Linux | Unchanged (`Ctrl+Shift+V`), plus `Shift+Insert`, which no program needs for itself. The switch is neither shown nor read. |
| Picture exception (bare `Ctrl+V` on a remote pane uploads a clipboard picture) | With the switch on, `Ctrl+V` is a paste command and `paste` already handles pictures, so the exception in `TerminalView::key_down` is never reached on Windows. With the switch off, and on Linux, it works as before. |
| `Ctrl+C` | Unchanged: always the interrupt. Dogr copies on select by default, so a "copy when something is selected" rule would make the interrupt seem broken. |
| Vim block selection | Vim accepts `Ctrl+Q` as an alternative to `Ctrl+V`, and Dogr sends `Ctrl+Q` to the program. Vim's own help warns that some terminal connections swallow `Ctrl+Q` (flow control), so this is checked below; if it fails, the switch is the way out. |

### Steps

| # | File | Change |
| --- | --- | --- |
| 1 | `crates/dogr-term/src/input.rs` | `shortcut(k, mac)` gets a third parameter, `plain_ctrl_v: bool`. When it is `true` on a non-macOS system, plain `Ctrl+V` (no Shift, Alt or Cmd) is `Shortcut::Paste`. On every non-macOS system `Shift+Insert` (key name `insert`, only Shift) is `Shortcut::Paste` too. Update the doc comment, which now says Ctrl+Shift+V is the only paste key. |
| 2 | `crates/dogr-term/src/view.rs` | New public field `ctrl_v_pastes: bool` next to `copy_on_select` (default `false`, so the library alone behaves as today); `key_down` passes it to `shortcut`. No change to `paste` or to the picture exception. |
| 3 | `crates/dogr-app/src/settings.rs` | New field `ctrl_v_pastes` (`#[serde(rename = "ctrlVPastes")]`, default `true`; a settings file from before has no key and gets `true`), added to `Default`, the load test and the full-struct test. The value is stored on every system and only used on Windows, so a settings folder that moves between systems keeps the choice. |
| 4 | `crates/dogr-app/src/ui.rs` | Set `view.ctrl_v_pastes = cfg!(target_os = "windows") && self.settings.ctrl_v_pastes` where a pane view is created (next to `set_theme`), and a handler for the new event that updates every open pane the way `set_font_size` does. The one-line `cfg!` carries a comment: only Windows sends a program its own `Ctrl+V` in a way that makes this setting meaningful (rule 6 of `AGENTS.md`). |
| 5 | `crates/dogr-app/src/settings_panel.rs` | `SettingsEvent::CtrlVPastes(bool)` and a switch in the terminal part of the settings page, shown only on Windows (one-line `cfg!`). Label and hint say what `Ctrl+V` does and that `Ctrl+Shift+V` always works. |
| 6 | `resources/strings.csv` | Two keys in all twelve languages, for example `desktop.settings.ctrlV.label` and `desktop.settings.ctrlV.hint` (`i18n::tests[every_key_in_the_code_has_twelve_texts]` enforces the coverage). |
| 7 | Docs | `docs/design.md`: a row in the settings table and an update of the paragraph near the top that says the bindings are unchanged; this page: change the status line to "implemented" with the date. |

### Tests

| Test | What it proves |
| --- | --- |
| `input::tests[shortcuts_follow_the_system]` (extended) | With the flag, plain `Ctrl+V` is a paste on non-macOS and nothing on macOS; without it, `Ctrl+V` is still `None`. `Ctrl+Alt+V`, `Ctrl+Shift+Alt+V` and `Cmd+Ctrl+V` are never a paste. `Shift+Insert` is a paste on every non-macOS system, `Ctrl+Insert` and `Alt+Insert` are not. Plain `Ctrl+C` stays `None` with the flag on. |
| `settings::tests` (extended) | A file without the key loads as `true`; `false` survives a save and a load. |
| `settings_panel::tests` (extended) | The switch is built from the setting and emits the event on a click. |
| `i18n::tests[every_key_in_the_code_has_twelve_texts]` | The two new texts exist in all languages. |
| Windows job of `.github/workflows/macos-publish.yml` | The unit tests run on `windows-2022` as part of the publish workflow. |

### Check on a real Windows window (not possible from the Mac)

The owner checks these in a Windows Dogr window with the switch on and off. Use a scratch settings folder and a scratch core session
(`AGENTS.md`, "Safety when testing").

1. A local PowerShell and an SSH shell: copied text pastes with `Ctrl+V`, `Ctrl+Shift+V` and `Shift+Insert` (switch on); with the switch off `Ctrl+V` pastes only into the local PowerShell, which reads the clipboard itself.
2. A multi-line paste into a shell that did not ask for bracketed paste behaves as `Ctrl+Shift+V` does today.
3. Vim in the SSH shell: `Ctrl+Q` starts a block selection with the switch on. If the connection swallows it, say so here and keep the switch off for Vim users.
4. A screenshot on the clipboard: `Ctrl+V` pastes the path of a file on this machine, and in a remote pane the file is sent first and its remote path is pasted.
5. A pane with a program that reads the clipboard itself (a local PowerShell with PSReadLine) still pastes once, not twice.

### Rollback and left out

Rollback is the switch itself: with it off the behavior is today's, and reverting the commit removes the switch. Left out on purpose:
a smart `Ctrl+C`, paste on right click, and any change for macOS or Linux (except `Shift+Insert`).
