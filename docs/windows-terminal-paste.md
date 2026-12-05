# Windows terminal paste: diagnosis and proposed shortcuts

Recorded on 2026-12-05. This is a diagnosis and a recommendation, not a change to the current shortcuts.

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
