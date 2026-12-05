# Windows terminal paste: diagnosis and shortcuts

Diagnosed and implemented on 2026-12-05. The first part describes the old behavior; "Decision and implementation"
records the new shortcuts. The Windows window and SSH checklist still needs a real Windows check.

## What was reported

In Dogr on Windows, copied text was available in Notepad, and a remote shell running `cat` accepted ordinary typing.
The key comparison resolved the apparent local-versus-remote paste failure: `Ctrl+Shift+V` pasted successfully into
that remote terminal, but `Ctrl+V` did not. The report that `Ctrl+V` worked in a local terminal does not establish
which local program handled the key.

## Why the two keys behave differently

| Key in Dogr on Windows | Behavior before the switch |
| --- | --- |
| `Ctrl+Shift+V` | Dogr reads the Windows clipboard. For text, it encodes the paste for the terminal and sends the bytes to the current pane, whether local or remote. |
| `Ctrl+V` | For plain text, Dogr sends the key to the terminal program, not the clipboard contents. A local program that implements paste can read the Windows clipboard. A remote program receiving the key has no access to that clipboard through the terminal input stream. |

The shortcut is selected in [`crates/dogr-term/src/input.rs`](../crates/dogr-term/src/input.rs); the two paths meet
in `TerminalView::key_down` in [`crates/dogr-term/src/view.rs`](../crates/dogr-term/src/view.rs). When bare `Ctrl+V`
is not a paste shortcut, there is a separate exception for pictures: for a remote pane, it can upload a clipboard
picture and paste its path. That exception does not make it a text-paste shortcut.

The shared `herdr-core` relay was also checked independently. In the source for `hc 0.1.23`,
[`relay_in`](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/crates/herdr-core/src/remote/viewers.rs#L182-L215)
forwards terminal input to the remote channel without interpreting it as typing or paste. Two isolated `hc 0.1.23`
instances on macOS were connected over real loopback OpenSSH. A program reading the terminal bytes got identical
counts and SHA-256 digests on the local and SSH paths for six inputs: individual keys, a plain paste, a bracketed
paste in one frame or split across three frames, UTF-8 text with mixed line endings, and a 32 KiB paste. This was
not a Windows clipboard test or a test of the owner's actual SSH host. The user's successful `Ctrl+Shift+V` test is
the direct evidence that the reported Windows-to-remote path can carry clipboard text. No existing terminal
sessions or SSH files were changed by the isolated test.

## Why the app does not guess

Even an idle command prompt is a shell, and some shells use `Ctrl+V` to quote the next keystroke. Vim uses it for
visual block selection. A terminal can observe display modes or recognize some programs, but neither tells it
reliably whether the current program wants that key or whether the user meant paste.

## Decision and implementation (2026-12-05)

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
| Windows, switch off | `Ctrl+V` goes to the program as before, subject to the remote picture exception below; `Ctrl+Shift+V` and `Shift+Insert` paste. |
| macOS | Unchanged (`Cmd+V`). The switch is neither shown nor applied. |
| Linux | Keeps `Ctrl+Shift+V` and adds `Shift+Insert`; bare `Ctrl+V` keeps its old meaning. The switch is neither shown nor applied. |
| Picture exception (bare `Ctrl+V` on a remote pane uploads a clipboard picture) | With the switch on, `Ctrl+V` is a paste command and `paste` already handles pictures, so the exception in `TerminalView::key_down` is never reached on Windows. With the switch off, and on Linux, it works as before. |
| `Ctrl+C` | Unchanged: always the interrupt. Dogr copies on select by default, so a "copy when something is selected" rule would make the interrupt seem broken. |
| Vim block selection | Vim accepts `Ctrl+Q` as an alternative to `Ctrl+V`, and Dogr sends `Ctrl+Q` to the program. Vim's own help warns that some terminal connections swallow `Ctrl+Q` (flow control), so this is checked below; if it fails, the switch is the way out. |

### Where the behavior lives

| Area | Implementation |
| --- | --- |
| Terminal input | `crates/dogr-term/src/input.rs` selects the exact shortcut. `TerminalView::key_down` uses its `ctrl_v_pastes` flag and the existing `TerminalView::paste` path. The flag starts off for standalone views. |
| Saved setting | `crates/dogr-app/src/settings.rs` reads and writes `ctrlVPastes`. Old files default to `true`; the choice is preserved if the settings folder moves between systems. `HAS_CTRL_V_PASTE_SWITCH` makes Windows the only platform that applies it. |
| Running panes | `crates/dogr-app/src/ui.rs` applies the choice at pane creation and updates open panes immediately without reattaching them. |
| Settings page | `crates/dogr-app/src/settings_panel.rs` shows the Windows switch and sends `SettingsEvent::CtrlVPastes(bool)`; `resources/strings.csv` provides the label and hint in all twelve languages. |

### Tests

| Test | What it proves |
| --- | --- |
| `input::tests[shortcuts_follow_the_system, paste_shortcuts_keep_program_keys_separate]` | Both settings values, both platform rules, and modifier combinations that must not trigger paste. Plain `Ctrl+C` stays a program key. |
| `settings::tests[an_old_file_pastes_on_ctrl_v_by_default, save_then_load_gives_the_same_settings]` | A file without the key loads as `true`; `false` survives a save and a load. |
| `i18n::tests[every_key_in_the_code_has_twelve_texts]` | The two new texts exist in all languages. |
| Windows job of `.github/workflows/macos-publish.yml` | Runs the unit tests on `windows-2022` when dispatched; this change has not run there yet. |
| Real Windows checklist below | Still to verify: the visible switch starts in the saved position, changes an open pane immediately, and works in both local and SSH panes. |

### Check on a real Windows window (not possible from the Mac)

The owner checks these in a Windows Dogr window with the switch on and off. Use a scratch settings folder and a scratch core session
(`AGENTS.md`, "Safety when testing").

1. Open a local PowerShell and an SSH shell. With the switch on, all three keys paste. Turn it off without reopening
   either pane: `Ctrl+Shift+V` and `Shift+Insert` still paste; `Ctrl+V` now reaches the program as a key instead of
   sending clipboard text. A local PowerShell configured to read the clipboard can still paste it itself.
2. A multi-line paste into a shell that did not ask for bracketed paste behaves as `Ctrl+Shift+V` does today.
3. Vim in the SSH shell: `Ctrl+Q` starts a block selection with the switch on. If the connection swallows it, say so here and keep the switch off for Vim users.
4. A screenshot on the clipboard: `Ctrl+V` pastes the path of a file on this machine, and in a remote pane the file is sent first and its remote path is pasted.
5. A pane with a program that reads the clipboard itself (a local PowerShell with PSReadLine) still pastes once, not twice.

### Rollback and left out

Turn off the switch to recover the old behavior of bare `Ctrl+V`; `Shift+Insert` remains available. Reverting the
implementation removes both additions. Left out on purpose: a smart `Ctrl+C`, paste on right click, and any change
for macOS or Linux (except `Shift+Insert`).
