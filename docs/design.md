# Dogr Desktop: design and decisions

> This page was moved here on 2026-11-28 from the parent repository `herdogr-v2` (where it was the Chinese Wiki.js page
> `dogr-desktop.md`) and translated into English. The Chinese original stays in the parent repository's Git history.
> Wiki-style links to pages of the parent repository (`home`, `herdogr-app`, `connect-flow`, ...) are written as plain
> names of those pages. Keep this file in English only (`AGENTS.md`, rule 1).

## Current status

| Item | State |
| --- | --- |
| Phase | The small verification steps are mostly done: window, drawing cells, a real terminal, the keyboard, frame rate and idle CPU were all measured on this machine (see "Verification results"). Mouse, scrolling, selecting and copying, pasting, and composing text with a Chinese input method (2d) were also verified in a real window. A side-by-side comparison with the release build of herdr-app was done (2e: same screen, idle, flooding output). The positions of underline and strikethrough and the five underline styles are complete (2f). The three-column skeleton (machine column, space column, terminal column, theme switching, texts in twelve languages) was built and verified in a real window (C). Machines, spaces and panes are connected to real data, and adding and removing machines (this computer and SSH) works (D); it was verified in a real window against a temporary `sshd`. The settings page (theme, language, terminal font size, which terminal session to use, settings saved to disk, keyboard shortcuts) was also built and verified in a real window (E). Not done yet: a Retina screen, a window check of Shift plus drag, a check against the owner's real `default` session, renaming and ordering of panes |
| Next work | Step G (UI restructure after the iOS app) is confirmed and is being built item by item (see "UI restructure, step G"). Done: G1 (`PopWindow`), G2 (machine area), G3 (git through hc), G4 (local storage `workspace.json`, machine rename) G5 (workspace area) G6 (new workspace pop-up, per-card `+` menu, agent probe, worktrees) G7 (reorder by drag) and G8 (terminal area with the split layout), all 2026-11-28. Next: G9 (program pictures for the pane rows) |
| Repository | `mithyer/dogr-desktop` (private), placed as a submodule at `dogr-desktop/` of the parent repository `herdogr-v2`; its `AGENTS.md` is entirely English |
| Platform | macOS first (Apple silicon); the code leaves room for Linux and Windows from the start |
| Scope of version 1 | This computer and SSH machines, native terminal; **the chat view is only reserved, not built** (no web content, no Collie code) |
| Build tool | **`cargo` only, no more `blaze`** (the owner's decision of 2026-11-27; the findings of the `blaze` investigation are kept below as a record). The toolchain is pinned to Rust 1.98.1 (verified to build `gpui-kit` with `gpui-fast`) |
| Build output | `target/` stays inside the workspace and is ignored by Git; `tools/clean-target.sh` cleans it (a dry run by default), run in the background by the post-commit hook `tools/hooks/post-commit` (at most once every 12 hours; it is not a timer). The numbers are decided: 12 GB at most per `target`, 14 days idle, 3 days for scratch projects (see "Build output and cleanup rules") |

## Goal

Manage terminals and coding agents on a computer: see which one is busy and which one is waiting for you, enter any terminal at any time, and keep the programs running after you leave. The layout follows the iPad app, the terminal drawing and SSH follow herdr-app, and herdr-core is underneath.

## Decisions (2026-11-27)

| Question | Decision | Reason |
| --- | --- | --- |
| UI library | `gpui-kit` with `gpui-fast` turned on | Chosen by the owner; `gpui-fast` lets GPUI pop-ups be drawn over web content (macOS and Linux only), which will matter for the chat view later |
| Terminal | Follow herdr-app: libghostty keeps the screen state, GPUI draws the cells | Already works in herdr-app on three operating systems |
| Remote machines | The local `hc` connects through the system `ssh`; when `hc` is missing on the remote machine it is copied over on request | This is what herdr-app does, so the app needs no SSH code of its own |
| Chat view | Reserved, not built in version 1 | Make the plain terminal solid first, and avoid the limits of web components on Windows |
| Machines in version 1 | This computer plus SSH | The most reliable path; the five Collie ways (Tailscale, own domain, local network, tailcat, iroh) go to the second phase |
| iPhone-only features | In-app purchases and rating requests are dropped; push becomes local notifications; scanning a QR code becomes pasting a link | Nothing like them exists on the desktop |
| Order | Create the repository and documents first, then the small verification steps; web-related verification is postponed | The owner's request |

## Architecture: two channels

| Channel | Responsible for | Implementation | Version 1 |
| --- | --- | --- | --- |
| Terminal channel | Terminals, spaces, panes, agent status | The local herdr-core (`hc`) plus the system `ssh`; the app speaks framed JSON-RPC to an `hc connect` child process, and each terminal byte stream has its own channel | Built |
| Chat channel (optional) | Chat view, question cards, pictures, queued messages | Collie on the remote machine: the data layer `core-js` runs in Rust on QuickJS, the pages of `pane-web` are drawn in a WebView; the address comes from SSH port forwarding or one of the other five connection methods | Not built, only reserved |

- Only when "chat" is opened does the app check whether the remote machine has Collie. If it does not, the app offers "Install" (it runs the dogr script); the plain terminal keeps working without it.
- The `core-js` of Collie needs only 9 functions from its host (`fetch`, `cancelFetch`, `setTimer`, `clearTimer`, `storageGet`, `storageSet`, `storageRemove`, `log`, `timeoutScale`), so implementing them in QuickJS is small. This route is **a judgement on paper only**; it has not been run.
- A machine that is reachable only through Collie (no SSH) has no `hc` channel; its terminal could only be drawn from Collie's web mirror, which belongs to the second phase.

## Layout (after the landscape iPad)

| Area | Width share | Notes |
| --- | --- | --- |
| Machine column | 16% (pixel minimum 150, maximum 220) | Machine cards: name, connection state, kind, agent status dots |
| Space column | 22% (pixel minimum 190, maximum 300) | Spaces and the list of agents |
| Terminal column | The rest (about 62%) | Shows one pane at a time |

- The "stations" of iOS (a state machine that slides sideways) become **draggable dividers** on the desktop. When the window gets narrower the columns collapse in the order "machine column first, then space column"; the selected machine, space and pane stay the same.
- Each pane reserves a place for two views, "terminal" and "chat"; version 1 has only the terminal.
- The tabs and splits of herdr-app belong to the second phase; version 1 shows one pane at a time.

### Skeleton built (2026-11-27, option C)

| Part | State |
| --- | --- |
| Three columns and dividers | Machine column 16% (150 to 220 pixels), space column 22% (190 to 300 pixels), terminal column the rest; the two side columns together take at most 60% of the window; a narrower window collapses the machine column first, then the space column. The dividers can be dragged. The logic is a pure function with no UI (`dogr-app/src/layout.rs`, 5 unit tests) |
| Machine card and space card | Machine card: name, connection state (online / connecting / offline), "Spaces N · Panes M", the number of items that need you; a space card lists its panes (agent name, status dot). Selecting another machine clears the selected space and pane, following the iOS app (`dogr-app/src/model.rs`, 5 unit tests) |
| Terminal column | A thin bar on top with "machine / space · pane", and a "Screen / Chat" switch on the right (chat is greyed out, reserved); the content is a live terminal, demo lines or an empty hint |
| Colours | All from the theme: the new crate `dogr-theme` is herdr-app's colour code (byte for byte the same as the copy in the parent repository's `tools/herdr-theme-oracle`). The default theme is `dogr` (the same default as the iOS app, a light mint), and the environment variable `DOGR_THEME` (a theme name or a file path) can change it. The theme's colour names are wired to the toolkit's colours by herdr-app's own mapping (`dogr-app/src/palette.rs`); the terminal's 16 colours and its background follow the theme too |
| Texts | No hard-coded text: everything is a key, taken from the same master table as the iOS app, `app-ios/Herdogr/l10n/strings.csv` of the parent repository (copied in at build time by `build.rs`; the environment variable `DOGR_STRINGS_CSV` can point somewhere else), in twelve languages. The language follows the system, and the environment variable `DOGR_LANG` can force one. A test scans every key the code uses and checks that each key has text in all twelve languages |
| Data | No longer sample data: the machines, spaces and panes in the window all come from herdr-core (see the next section, "Machines, spaces, panes") |

### Machines, spaces, panes (2026-11-28, option D)

| Part | State |
| --- | --- |
| Where the data comes from | One connection to herdr-core plus an "observer" (`dogr-hc/src/watch.rs`): the event stream tells it when a terminal or the layout document changed, and a slow poll every 3 seconds re-reads the machine list (machines being added or removed raise no event). The observer sends a new "world" (machines, spaces, panes) to the window only when the content really changed |
| How spaces and panes are worked out | The rules are the same as the Collie that the iOS app uses (`collie/bridge/mux/herdr-core/layout.ts`), so herdr-app, Collie and Dogr see the same spaces: terminals carry the labels `herdr.space` and `herdr.tab`; names are taken in the order "the name in the document, the `where` label, the name of the foreground process or of the terminal's folder, the number"; a program with no status counts as "unknown" (not "idle"). The pure logic is in `dogr-hc/src/world.rs` (13 unit tests) |
| The terminal of a pane | A pane's terminal is attached only when the pane is selected (the call waits on a background thread, so the UI does not stall); attached terminals stay in memory, so switching back shows the screen again; when a pane disappears (closed, machine removed) it is released. The selected pane gets keyboard focus automatically |
| New space | The "+" in the space column: it opens a shell on the selected machine with a new pair of `herdr.space` / `herdr.tab` labels (only labels are written, not herdr-app's layout document). In the scratch session of this computer the shell is `/bin/zsh -f`; a remote machine uses its own shell |
| Close a pane, remove a machine | The selected pane has a × on its right (`terminal.kill`); the selected remote machine's card has "Remove machine" below it (`machine.rm`; the terminals on that machine keep running). After the current pane is closed the window selects the first pane automatically |
| Add a machine | The "+" of the machine column opens a panel (`dogr-app/src/add_panel.rs`): it lists the hosts in your `~/.ssh/config` (including `Include`), you fill in an ssh name or `user@host[:port]`, optionally a name and the name of the remote session, and Enter or "Add" runs `machine.add` (as in herdr-app, the system `ssh` does the connecting). Cases that need a person (a password, confirming a host key, the other side has no `hc` or an old one) cannot be answered by one call, so the panel shows the core's own words together with an "Install `hc`" check box and "Run in terminal": it opens a new space on this computer that runs `hc machine add ...` so that you can answer in the terminal, and when it finishes you press Enter to close it |
| Which core to connect to | By default the window's own scratch core (`IsolatedSession`, cleaned up on exit), which **does not touch the owner's real terminals**; if it is empty at start a shell is opened automatically. Only `DOGR_SESSION=default` connects to the owner's own core (real terminals and machines; it attaches to them and changes their size); do not use it without the owner's consent |
| New texts | 11 new keys were added to the master table `app-ios/Herdogr/l10n/strings.csv` (all twelve languages): `desktop.add.*` and `desktop.machines.state.needsLogin`; the rest reuse keys the iOS app already has |

### Settings page (2026-11-28, option E)

| Part | State |
| --- | --- |
| How to open it | The gear at the top of the machine column, or the shortcut `Cmd+,` (`Ctrl+,` on other systems). The panel covers the window and "Done" closes it (`dogr-app/src/settings_panel.rs`) |
| Theme | A searchable drop-down that lists every theme shipped with the iOS app (`dogr-theme/build.rs` embeds the 868 files from the parent repository's `app-ios/CollieKit/.../Resources/Themes` into the program at build time, and they are not committed), ordered from lightest to darkest (the same rule as the iOS app); choosing one changes it at once: the colours all over the window and the terminal's background and 16 colours change together. The owner's own themes go into `themes/` in the settings folder (herdr-app theme files, `.json`); a theme with the same name overrides the shipped one, and the "Reload" button of the panel reads them again; a file that cannot be read is listed in the panel with its file name and the reason, and does not affect the other themes (`dogr-theme/src/catalog.rs`, 7 unit tests) |
| Language | Twelve languages plus "System", each shown by its own native name (English, Deutsch, ...). Choosing one changes it at once, and the text of the whole UI changes on the spot; the priority is the environment variable `DOGR_LANG` over the setting, and the setting over the system (`dogr-app/src/i18n.rs`) |
| Terminal font size | Two buttons "Smaller" / "Larger" and the current value, 8 to 32 points, default 14, shortcuts `Cmd+=` / `Cmd+-` / `Cmd+0` (larger, smaller, reset). Every open terminal changes size at once; the number of cells is recalculated for the window and the programs in the terminals are told (`TerminalView::set_font_size`). Only the terminal text changes; the size of the rest of the UI text is not touched in this version (the iOS app's overall scaling from 80% to 140% was not brought over) |
| Terminal session | Two choices: "Scratch session (safe)" is the default, and "My own herdr-core" is the real session that used to need `DOGR_SESSION=default`. When "my own" is chosen the panel warns in red: "What you do here is real". A change of session takes effect after a restart, and the panel offers a "Restart now" button (the program starts itself again with the same arguments and environment variables, then exits). The environment variable `DOGR_SESSION` (`default` or `scratch`) still overrides the setting |
| Where it is stored | The settings folder: on macOS `~/Library/Application Support/dev.dogr.desktop`, on Windows `%APPDATA%\Dogr Desktop`, on other systems `dogr-desktop` under `$XDG_CONFIG_HOME` or `~/.config`; the environment variable `DOGR_CONFIG_DIR` can point elsewhere (a test must always use it, see the safety rules). Inside are `settings.json` (keys `theme`, `language`, `fontSize`, `session`) and `themes/`. A file that cannot be read gives the defaults, and the bad file is saved as `settings.json.broken` with a note at the top of the panel; a write goes to a temporary file first and is then renamed; when writing fails the panel shows the reason (`dogr-app/src/settings.rs`, 7 unit tests; `dogr-platform/src/dirs.rs`, 5 unit tests) |
| New texts | 12 new keys were added to the master table `app-ios/Herdogr/l10n/strings.csv` (all twelve languages): `desktop.settings.*`; the rest reuse keys the iOS app already has (`settings.*`, `theme.*`) |
| Not done in this version | Renaming and ordering panes and spaces (it needs writes to herdr-app's layout document, and a wrong write could mess up the owner's arrangement in herdr-app, so the risk is high and it comes later); actions on the "needs login" machine card; overall UI scaling; a "Restore defaults" button in the settings |

## UI restructure, step G (2026-11-28, specification only: written for the owner's confirmation, no code yet)

Source of the request: the owner asked on 2026-11-28 to re-sort the structure and the interactions of the whole window so that it follows the iOS app (`app-ios/Herdogr/Sources` in the parent repository, mainly `MachinesRegion.swift`, `WorkspacesRegion.swift`, `Controls.swift`), with one new shared control, `PopWindow`, and a new pane area with split buttons. This section is the plan. Nothing in it is built yet; the "Decisions of the owner" table is what was answered, the "Assumptions and open questions" table is what still needs a yes or a change.

### Decisions of the owner (answered on 2026-11-28)

| Question | Answer | Consequence |
| --- | --- | --- |
| Where does the split layout live? | In Dogr's own local storage (the settings folder), **not** in herdr-app's layout document. A new split terminal gets the same `herdr.space` / `herdr.tab` labels as the tab it was split from | No write to herdr-app's document, so the risk that blocked step F is gone; herdr-app and Collie still see the new pane in the same tab, but they do not see Dogr's arrangement |
| Split buttons | Exactly two: split right and split down. No four-way pop-up | Two icon buttons at the top right of the pane area |
| Data for cards (git branch, worktrees) | Do it all now. Git runs through herdr-core on each machine (`hc exec`, JSON-RPC `machine.exec`), local and remote alike | No Collie needed for worktree cards, branch lines and the "new worktree" menu; see "Git through `hc`" |
| What to deliver first | The specification, then wait for the owner's confirmation before any code | This section; the work list is "Work plan" below |
| Everything iOS has | Every behaviour of the iOS machine card and workspace card is wanted, except what depends on Collie (update Collie on the computer, demo machine) or on the phone (rotation, purchases) | "Left out" is listed per area |

### Overview of the new window

| Area | Header (left) | Header (right) | Body |
| --- | --- | --- | --- |
| Machines (about 16%) | `Machines` + count | `+` add machine, gear settings | Machine cards (iOS `MachineCard`) |
| Workspaces (about 22%) | `Workspaces` + count + `+` (new workspace) | needs-you filter, tree / urgency switch, fold switch | Workspace cards with their pane rows, or the flat urgency list |
| Terminal (the rest) | breadcrumb `machine / space · pane`, greyed Screen / Chat pill | split right, split down | The split layout of the selected tab: one terminal, or several terminals with draggable dividers |

- The three titles are fixed English words, not translated, the same as the iOS app since 2026-11-28 (`stage.machines`, `stage.workspaces` keep their keys but all twelve languages carry the English word). The owner's note said "workspaces" for the top left of the machine area; this is read as "Machines" (assumption A1 below).
- There is no tab strip like herdr-app's. A tab is reached through the workspace area: the panes of one tab sit in one group of the space card, separated from the next tab by a divider (iOS `TabDivider`). Choosing any pane of a group shows the whole group in the terminal area.
- Every window that used to cover the screen (settings, add machine) and every new detail or menu is a `PopWindow`.

### `PopWindow`: the shared pop-up control

A panel that opens **next to the element that was used** (the trigger: a button, a card, a row), with an arrow that points at the **middle of that element**, not at the exact spot of the click, floats above the whole UI, and moves its content so that it always fits in the window (the iPad Popover). New file `dogr-app/src/pop_window.rs`; no other code draws a pop-up.

| Part | Rule |
| --- | --- |
| Opening | The caller gives the trigger's bounds in window coordinates (the element is tracked while it is painted, see "Trigger" below; for a key shortcut the same record of the button), the arrow direction it wants, a preferred width and the content (any element). The app keeps one `Option<PopRequest>` for the whole window |
| Arrow direction | `ArrowDir::{Up, Down, Left, Right, Auto}`. `Up` means the arrow points up, so the panel is below the point. `Auto` prefers `Up`. The caller chooses; the control flips to the opposite direction when the chosen one does not fit, and when neither fits it takes the side with more room and the content scrolls |
| Fitting | The panel keeps 8 px from every window edge. If the trigger is near an edge the panel slides along the edge, and the arrow stays on the middle of the trigger: its offset along the panel edge is the trigger's middle, limited to the panel's corner radius plus half the arrow width. The width is the preferred width limited to the window width minus 16 px; the height is limited to the window height minus 16 px, and a taller content scrolls inside the panel |
| Look | Surface, border and arrow all come from the theme (the arrow has the surface colour and the border colour, no literal). Arrow: 10 px high, 18 px wide at the base. Corner radius and shadow follow the existing cards. No animation in the first version |
| Layer | Above every column, above the other overlays. It occludes the mouse over its own area. It must also be drawable above web content later (`gpui-fast`'s reason to exist), so it uses gpui-kit's deferred popup layer, never an ordinary child |
| Closing | Click outside (the click is swallowed and does not reach the UI below: assumption A3), `Esc`, the caller's own close button, or the click point leaving the window after a resize. Only one `PopWindow` at a time: opening another one replaces it. A window that needs a second level (for example "Remove machine?" asking again) changes its own content instead of opening another panel |
| Focus | On open, focus moves into the panel (first text field if there is one); on close, focus returns to what had it (usually the terminal) |
| Resize | While open, a window resize recomputes the placement from the same click point |
| Settings and add machine | `settings_panel.rs` and `add_panel.rs` keep their content and lose the full-window cover and the "Done" bar: the content is handed to `PopWindow` as it is. The gear and `+` of the machine area are the click points. Later pages follow the same way |

How it is built (done in G1, 2026-11-28; the spike chose option B, see the table):

| Option | How | Result |
| --- | --- | --- |
| A | gpui-kit `Popover`, controlled, with an invisible 1 x 1 trigger at the click point | Not used: the `Popover` of the published `gpui-base 0.11.0` has no way to report the side it chose to the arrow, and its focus and outside-click handling is built around a visible trigger |
| B (chosen) | `gpui_kit::base::Positioner::side` on a 1 x 1 rectangle at the click point (`Align::Center`, `offset` = the arrow height, `margin(8)`, `occlude()`), inside `deferred(..).with_priority(POPUP_PRIORITY)`; `on_position` hands the resolved bounds and side to the arrow | Works. The side, the flip and the clamp into the window come from the positioner; the arrow, the chrome (border, background, scroll) and the closing are ours |

What `pop_window.rs` contains, and how the plan above was changed by the spike:

| Part | Built as |
| --- | --- |
| Placement | There is no `place` function of our own: the positioner already does the flip, the slide and the clamp, so writing it again would only be a second copy. The pure code that is ours is the arrow: `arrow_offset` (where along the panel's edge the arrow sits: under the click, never nearer a corner than the corner radius plus half the base) and `arrow_triangle` (the three corners, for the outer triangle and the inner one). Both are plain `f32` code with unit tests (`// TEST:pop_window[...]`, six tests) |
| Arrow | A `canvas` element painted after the panel. It paints two triangles with `PathBuilder` and `Window::paint_path`: one in the border colour, and a second, smaller one in the panel colour that is moved into the panel by the border width, so it wipes the border line under the arrow and the outline looks like one line. The canvas reads the side the positioner chose from a shared cell that `on_position` writes before the children paint, so the arrow is right in the first frame (no flicker seen). The arrow tip is the click point; a click near a corner moves the arrow along the edge, never the panel |
| Layer and closing | The panel is in a `deferred` layer above everything; behind it, one layer lower, is a transparent full-window element that `occlude`s the mouse and closes the pop window on any mouse button (so the click is swallowed: A3). `Esc` is an action (`ClosePop`) bound in the key context `PopWindow`, which only exists while the keyboard focus is inside the panel, so the terminal still gets its own Esc. Esc works while a text field has the focus; with a drop-down open, Esc closes the drop-down first |
| Focus | `DogrApp` keeps a focus handle for the panel. The settings page (no input of its own) takes it on open; the add panel focuses its first field itself. When the panel closes the terminal gets the keyboard back (the existing `focus_pending`) |
| Trigger | (Changed 2026-11-28 after the owner saw arrows that "floated" beside the element.) The arrow pointed at the exact mouse position, so a click at the left end of a wide row put it far from the row's middle. Now every pop window is given the bounds of the element that opened it: a small canvas inside the element (`DogrApp::track(key)`) notes its bounds in a map while it is painted, and the click handler reads them with `DogrApp::trigger(key, window)`. The panel opens beside the trigger and the arrow points at the trigger's middle (`pop_window::trigger_middle`), wherever the click was. Keys: `gear`, `add-machine`, `machine-info:<machine>`, `machine-why:<machine>`, `machine-card:<machine>` (a right click anywhere on the card), `card-title:<machine>:<space>` (the card header, also for a right click) and `pane-row:<address>`. When the element is not on screen (the machines column is folded away) the trigger is a one-pixel place in the middle of the window under the top bar (`pop_window::around`) |
| Side | The header buttons (gear, `+`) open the page below themselves and the window flips it above when it does not fit. The details of a machine, workspace or pane open to the right of the card or row (`ArrowDir::Left`): those pages are tall, there is rarely room below a card in the left columns, and a panel that the positioner pushed back over its own trigger shows no arrow |
| Content | `settings_panel.rs` and `add_panel.rs` now return only their content (padding and gaps). The settings page lost its "Done" button and `SettingsEvent::Close`. The width is given by the caller (520 and 480), and is limited to the window width minus 16 px; the height is limited to the window height minus 26 px and scrolls |

Checked in a real window (scratch core, 2026-11-28): the arrow points at the gear and at `+` and joins the outline; Esc closes both pages (also with the cursor in a field); a click outside closes and does not reach the button below (the workspace `+` created no space); a theme chosen from the drop-down inside the settings page is applied and saved while the page stays open; after closing, typed keys reach the terminal; a window 560 px wide shows the page clamped to the window and scrolling, opened from `Cmd+,` with the arrow in the middle under the top bar. Not checked yet: all four corners of a large window with a card-sized panel (the cards come with G2 and G5), the Retina screen.

### Machine area

Follows iOS `MachinesRegion.swift`.

| Part | Specification | Source in iOS |
| --- | --- | --- |
| Header | Title `Machines`, the count, then at the right: `+` (add machine, opens `PopWindow` with the add panel) and the gear (settings). The order changes from today's (gear first) to iOS's (add first) | `RegionHeader`, `AddMachineButton`, `SettingsButton` |
| Empty list | Icon, `machines.empty.title` / `machines.empty.detail`, prominent button `machines.empty.action` that opens the add panel. No "Try the demo" link (the demo needs Collie's scene) | `BlankNotice` in `MachinesRegion` |
| Card, first line | Picture of the route (this computer, SSH), the name, and a small info button. A click on the name only selects the machine | `MachineIcon`, `MachineNameLine` |
| Card, second line | The address (`this computer`, or `user@host[:port]`); a lighter "(host name)" after it when the machine was renamed | `app.machines.addressLine` |
| Card, state | At the right: a mark (check for online, cross for offline, a small loading mark while connecting) and the state word in the state's colour: connecting, online, needs login (desktop only), offline. For offline a red "?" button opens a `PopWindow` with the causes (`MachineInfo.why`) | `MachineStateMark`, `HelpMarkButton` |
| Card, bottom | A capsule with the multiplexer name (`herdr-core`), the counts "N spaces, M panes" (`machines.counts`), and the agent dots at the right (every agent of the machine as a dot, two rows at most; more than that becomes per-state counts "dot x n") | `AgentDotsView`, `AgentDotPlan` |
| Click | A tap on a machine other than the chosen one chooses it and takes its first space and that space's first pane, so the terminal is not left empty (today's code clears the selection). A tap on the machine that is already chosen changes nothing | `MachineCard` tap, `StageNavigator.tapMachine(_:defaultSelection:)` in landscape |
| Details | The info button, or a right click on the card, opens a `PopWindow` at the click point: rename (pencil; the name is a local alias, assumption A2, the original name is shown under it), status, host name, connection method, address, multiplexer and version, number of spaces and panes. For a remote machine the red button "Remove machine" (`machines.forget`) changes the panel into a question "Remove?" with Cancel / Remove; the removal runs `machine.rm` and the terminals on that machine keep running. The "Remove machine" link under the selected card goes away | Details pop-up, `askToForget` |
| Left out | The "Update Collie on the computer" row (needs Collie), the demo machine, the "added on" date (hc does not record it), the narrow rail of icons (the column keeps today's rule of hiding first when the window is narrow) | |

As built in G2 (2026-11-28), where it differs from the table:

| Point | What was built | Why |
| --- | --- | --- |
| Card rows | Row 1 name and info button; row 2 route icon and address; row 3 state mark, state word and (offline only) the red "?"; row 4 counts; row 5 the `herdr-core` capsule (only while connected) and the agent dots at the right | The column is only 150 to 220 px wide, so the iOS single line of route, name and state does not fit |
| "?" pop-up | Title `offline.why`, the words herdr-core gives in the blocked colour, then `offline.asleep` | Same texts as iOS |
| Details | Name, status, computer name and address (remote only), connection, `herdr-core <version>`, counts; the red "Remove machine" button only for machines that were added. It asks "Remove this machine?" with Cancel and Remove | The rename page was built with G4 (local alias store, assumption A2); see "As built in G4" |
| Opening | Info button (the pop-up points at the button), or a right click anywhere on the card (it points at the middle of the card) | As specified, with the trigger rule above |
| Agent dots | `agent_dots.rs`, a port of `AgentDotPlan`: 8 per row, 2 rows, 9 dots split 5 and 4, more than 16 become one "dot x n" per state; shells are not counted; a pane whose program reports no state counts as "recent" | Same rule as iOS |
| Arrow | A tall pop-up that the positioner has to push over the click shows no arrow (`arrow_points_at_trigger`) | An arrow that points at nothing misleads |
| Texts | Three new rows in the shared table: `desktop.machines.route.local`, `desktop.machines.route.command`, `desktop.machines.forget.message` | Nothing in iOS's table said these |

Checked in a real window (scratch core, 2026-11-28): the new card, the "?" pop-up of an offline machine (a machine added through a `--via` script that is then made unreachable), the details pop-up opened by a right click (tall, so no arrow), the removal question with its arrow, and the removal itself (the machine disappears and the pop-up closes); nine agents show as two rows of 5 and 4 dots, and eighteen as "dot x 18". Not checked: the empty list (this computer always exists), and the working, ready and needs-you dot colours (a plain program reports no state, so only the "recent" colour was seen).

### Workspace area

Follows iOS `WorkspacesRegion.swift`. "Workspace" is the iOS word for a space.

| Part | Specification | Source in iOS |
| --- | --- | --- |
| Header, left | Title `Workspaces`, the count, and next to it `+` (new workspace). It is disabled when no machine is chosen or the chosen machine is not connected | `RegionHeader`, `NewSpaceButton`, `manage.canCreateSpace` |
| Header, right | Three icon switches: needs-you filter (`overview.needsYou`, only panes that need a person, tinted in the needs colour), tree / urgency mode (`workspaces.mode.title`), fold (`workspaces.fold`, tree mode only) | `HeaderToggle`, `HeaderStateButton` |
| New workspace (`+` at the title) | Opens a `PopWindow` at the click: the hint text, a folder field, a list of known folders (the distinct folders of the machine's spaces) that fill the field when clicked, and the button "New space" (`manage.newSpace`). It opens a shell in that folder with new `herdr.space` / `herdr.tab` labels (empty folder: the machine's home) | `NewSpaceContent` |
| Workspace card (tree mode) | A first-level card per space; the colour slot (each space gets the least-used colour of the machine, kept, taken from the theme's colours); the title button; the git line (branch, with the repository name when it differs from the space name); the pane rows; tab dividers between tab groups; worktrees nested as outlined boxes inside the card of their main checkout | `WorkspaceCard`, `SpaceColorBook`, `SpaceGitLine`, `SpaceChildren`, `TabDivider` |
| Pane row | Program icon, status dot (working blinks), the title (for an agent the rule of herdr-app; for a shell the end of its folder), a second line with the git branch of the pane's folder or `~`, and the age in herdr-app's short form (`12s`, `4m`, `2h`, `3d`) | `AgentRow` |
| Title button | On a card that is not selected: select the space (the most urgent pane). On the selected card: open the details | `WorkspaceCard` title |
| Details (`PopWindow`) | Rename (local alias, the original name stays visible under it); machine; folder (copyable; for a worktree its own folder, the repository and the base branch); branch; tabs and panes counts; id; "Close workspace" (closes every pane, asks again first) | `SpaceDetailsContent`, `askToCloseSpace` |
| Pane details (`PopWindow`) | Status, branch, id, age, rename (local alias), "Close pane" (asks again first). Opened by a right click on a pane row | pane details pop-up |
| Per-card `+` (selected card only) | A `PopWindow` menu: Terminal (a new tab group in the space), every installed agent, New worktree (new branch name, optional base branch, parent folder), Open existing worktree (list from the machine, or a typed path) | `NewTabButton`, `WorkspaceMenu` |
| Fold | With the switch on, a first-level card that is not selected shrinks to its title and one row of status dots (16 dots a row, 8 in a narrow column; more than that becomes per-state counts); the selected card stays open and is scrolled to the top of the list | `FoldedDots`, `keepChosenCardInView` |
| Urgency mode | One flat list of panes: needs a person, then done but not yet looked at, then working, then idle; plain terminals after the agents. Each row carries the mark of its space. While the pointer is over the list the order stays still (so a row does not jump under the mouse) | `HeldOrder`, urgency ordering |
| Reorder by hand | Press and drag a card (or a pane row inside its card, or a worktree among tab groups); only in tree mode and not while the filter is on. The order, the fold switch and the mode are stored per machine in Dogr's local storage | `ListReorder`, `SpaceOrderBook` |
| Notices | A line for "connecting" and for "core not reachable", the empty texts `overview.empty.title`, `overview.empty.needsYou`, `workspaces.noPanes` | `ProblemNotice`, `BlankNotice` |
| Left out | Rotation and station sliding, anything that needs Collie (chat, question cards), the `Add to workspace` button of the compact list (the desktop has no compact list) | |

"Done but not yet looked at" is tracked in memory by Dogr: a pane that goes from working to done or idle while it is not the selected pane stays marked until it is selected once. The mark does not survive a restart in the first version.

### Terminal area

| Part | Specification |
| --- | --- |
| Top bar | Left: the breadcrumb `machine / space · pane`, then the greyed Screen / Chat pill (chat is reserved, see rule 9 of `AGENTS.md`). Right: two icon buttons, **split right** (the new pane appears to the right) and **split down** (it appears below). No tab strip |
| Which panes are shown | The tab group of the selected pane: all panes that carry the same `herdr.space` and `herdr.tab` values. One pane: as today. Several: the split layout below |
| Split layout | A binary tree stored in Dogr's local storage per tab: a leaf is a pane address, a node has an axis (right = side by side, down = stacked), a ratio (default 0.5) and two children. Dividers are draggable and save the ratio; a leaf has a minimum of 160 x 80 px |
| Split button | Creates a terminal on the same machine with the same two labels as the focused pane and its folder, replaces the focused leaf with a node holding the old leaf and the new one, and focuses the new pane. The buttons are disabled with no pane selected or when the machine is not connected |
| Panes that the tree does not know | A pane that appears in the tab without Dogr (made in herdr-app or by an agent) is added to the right of the root; a pane that has gone is removed from the tree and its sibling takes its place |
| Focus | One focused leaf takes the keyboard; a click on a leaf focuses it; the focused leaf is marked by a border in the theme's accent colour. Every leaf of the shown tab is attached to its terminal at the same time (today only the selected pane is attached) |
| Closing | Closing a pane (the existing control, the details pop-up) removes its leaf; the last pane of a tab removes the tree |
| Sizes | Each leaf computes its own number of cells from its bounds and tells the core; when two clients (Dogr and herdr-app) attach to the same terminal they still fight over its size, as today |

### Git through `hc`

All git facts come from running git on the machine the pane lives on, with no terminal and nothing visible in the owner's terminals.

| Part | Rule |
| --- | --- |
| Call | `machine.exec` (the same as `hc exec --on <machine> --cwd <folder> ...`) through the existing `HcClient::call`; result is the exit code and the output. Folders are given as separate arguments to a fixed script, never pasted into a shell line, so a folder name cannot inject a command |
| Batching | One call per machine per refresh: a small POSIX script that takes every distinct folder of that machine as an argument and prints one record per folder (top level of the work tree, branch or short commit, the git directory and the common directory, which is how a worktree is told from a main checkout). So a machine costs one process per refresh, not one per pane |
| When | At start, when a pane appears or its folder changes, and every 10 seconds for the folders on screen; results are cached by folder with a 10-second life; one refresh at a time per machine, a 5-second limit on a call |
| Worktrees | `git worktree list --porcelain` (for "Open existing worktree" and nesting a worktree card under its main checkout) and `git worktree add -b <branch> <folder> [<base>]` (for "New worktree"). The base branch of a worktree made by Dogr is kept in Dogr's local storage; a worktree made elsewhere has no known base and the field is hidden |
| Failure | A failed or timed-out call shows no git line (not an error banner) and writes one log line; a machine without git, a folder that is not a repository, or a Windows remote machine (POSIX script, not supported in this version) all look the same: no branch line, `~` in the second line of the pane row |
| Writes | Only the two explicit actions above write anything (`git worktree add`, and closing a worktree space never removes the folder). Every other call only reads |
| Tests | The script's output parser is pure and has unit tests; one `#[ignore]` live test runs the script in a scratch session against a temporary repository with a worktree (`crates/dogr-hc/tests/live.rs`) |

As built in G3 (2026-11-28), where it differs from the table above:

| Point | What was built | Why |
| --- | --- | --- |
| Files | `crates/dogr-hc/src/exec.rs` (`exec`, `exec_params`, `parse_result`: `machine.exec` without a terminal) and `crates/dogr-hc/src/git.rs` (script, parser, `GitBook`, `fetch`, `list_worktrees`) | `hc.rs` is copied from herdr-app and stays as it is (AGENTS.md rule 7) |
| Script | `sh -c <script> dogr-git <folder>...`: the folders are `$@`. One `git rev-parse` gives the top, the git directory and the common directory; `git symbolic-ref` gives the branch, `git rev-parse --short HEAD` the commit of a detached head. Both directories are made absolute with `pwd -P` so that a main checkout (same directory) and a linked worktree (different) are told apart | One process per folder for the paths instead of three; relative `--git-common-dir` answers are common |
| Records | `@@<TAB>folder`, then `top`, `git`, `common` and `branch` or `detached` lines; a record that lacks a part (the 5-second limit cut the script) is dropped; lines outside a record are ignored | A login banner or a cut-off output must not give wrong facts |
| Folders asked | Only absolute paths without a line break (`askable`); a relative folder, `~` or a Windows path has no facts | The records are lines; the script needs a plain path |
| Repository name | A linked worktree takes the name of its main checkout (the common directory is `<main>/.git`), every other folder the last part of its top | The git line shows the repository name when it differs from the space's name; all worktrees of one repository must agree |
| Book | `GitBook`: `due` (distinct askable folders that are missing or at least 10 s old), `begin` (one refresh per machine), `finish` (a failed call stores "no facts" for the asked folders, so they are tried again after 10 s and not every second; a folder that is not a repository is stored the same way), `retain` (drop what is no longer on screen), `forget_machine` | The rules of the table, with the time given in so they are tested without waiting |
| Worktrees | `list_worktrees` reads `git worktree list --porcelain`. Making a worktree (`git worktree add`) is not built yet: it comes with the "New workspace" pop-up (G6) | Nothing asks for it before |

Checked: the script and parser against real repositories (a main checkout asked from a subfolder, a linked worktree, a detached head, a repository without a commit, a folder that is not a repository, one that does not exist, a folder named `my app $(touch pwned)`, which ran nothing); the live test (`cargo test -p dogr-hc --test live git_facts -- --ignored`) through `machine.exec` for this computer and for an added machine in a second scratch session, plus the answer kind `machine_unknown` for an unknown machine. Not checked: a Windows remote machine (no `sh`; it should fail like any failed call), a remote machine over real ssh, a repository with a very slow disk.

### Dogr's local storage

One new file in the settings folder (`DOGR_CONFIG_DIR` in tests): `workspace.json`, written like `settings.json` (a temporary file, then rename; a file that cannot be read gives the defaults and is saved as `workspace.json.broken` with a note in the settings panel). Version field first. It holds, per machine name:

| Key | Content |
| --- | --- |
| `aliases` | Local names of the machine, spaces and panes |
| `order` | Order of the cards, of the tab groups and worktrees inside a card, the fold switch, the mode |
| `colours` | The colour slot of each space |
| `splits` | The split tree of each tab |
| `bases` | The base branch of worktrees made by Dogr |

Pane keys are the terminal address (`machine/t7`); entries of panes not seen for 7 days are deleted when the file is written, because terminal numbers may repeat after a core restart (not checked), and a stale alias must not stick to a new terminal.

As built in G4 (2026-11-28), where it differs from the table above:

| Point | What was built | Why |
| --- | --- | --- |
| File | `crates/dogr-app/src/store.rs` (plain data, no GPUI, 18 unit tests): `Store::load`, `flush`, the getters and setters, `sync`, `gc`, `forget_machine`, `now_secs` | Tested on its own; the window only calls it |
| Layout | The file is laid out by entity, not by kind as the table lists it: `machines.<key>` holds `alias`, `mode`, `fold`, `space_order` and `spaces.<id>` (`alias`, `colour`, `base`, `tab_order`, `seen`) and `splits.<tab id>` (`tree`, `seen`); `panes.<address>` holds `alias` and `seen`. The machine key is its name, `""` is this computer | One entry per thing is easier to forget when a machine or space goes away than five parallel maps |
| Writing | `flush` writes only when something changed: a temporary file, then rename. `seen` of an entry is refreshed only when it is an hour old, so a refresh of the world does not write the file | The world arrives every second or so |
| Broken file | An unreadable or newer file is copied to `workspace.json.broken`, the store starts empty, and the settings page shows `desktop.settings.workspaceBroken` under the existing settings notice | The same rule as `settings.json` |
| Colours | `sync` gives a new space the least used of six slots (first on a tie), a vanished space frees its slot, the home space `~` gets none, an empty space list changes nothing. The mapping from slot to theme colour belongs to G5 | The same book as the iOS `SpaceColorBook` |
| Machine rename | The details pop-up has a Rename button that opens a page in the same pop window: the name field (filled with the current alias, Enter saves), the iOS hint, `Use "<core name>"` (clears the alias), Cancel and Save. The card, the details title and the terminal bar show the alias; the card's address line adds the core's name in brackets after it. Removing a machine also forgets its entries. The keyboard goes back to the pop window after the page closes, so Esc still works | Assumption A2: the alias is local; the core and the iOS app never see it |
| Not used yet | Space and pane aliases, orders, fold, mode, splits and bases are stored and tested but no screen reads them before G5 to G8 | Their screens come later |

Checked in a real window (scratch session, scratch `DOGR_CONFIG_DIR`): the file appears with the first space's colour slot, the rename page, Save and Enter, Cancel and Esc, `Use "<core name>"`, the alias after a restart of the app (the machine added again under the same name), and removing the machine drops its entry.

As built in G5 (2026-11-28), where it differs from the plan above:

| Point | What was built | Why |
| --- | --- | --- |
| Pure part | `crates/dogr-app/src/workspaces.rs` (no GPUI, unit tests): `build` makes the cards of one machine (order from the store, worktree nesting, tab groups, the needs-you filter), `urgent` makes the flat list (held order), `git_line`, `branch_line`, `row_title` (the iOS row title rule, the live title cleaned the way herdr-app's `AgentTitle` does), `age_text` (`12s`, `4m`, `2h`, `3d`), `Card::most_urgent`, `Card::fold_levels` | Everything that decides what is shown is tested without a window |
| Nesting | A worktree space hangs inside the first first-level space of the same repository (same git common directory) when that main checkout exists on the screen, else it stays first-level. Tabs and worktrees of a card share ONE saved order, `tab_order`, with the keys `tab:<id>` and `worktree:<id>`; the store's unused `worktree_order` was removed in G7. A worktree card's own tab groups follow `tab_order` under the worktree's space id | The saved order of the iOS app is also one list per card |
| Done but not seen | `crates/dogr-app/src/unseen.rs` keeps in memory which agent panes went from working to done or idle while they were not the chosen pane. Such a pane counts as ready (triage level "ready") until it is chosen or works again; a shell never does. The agent dots, the urgency list, the filter and the fold dots all read it | Built with G5 because the urgency list and the filter need it; G9 is therefore only the program pictures |
| Pane age | `Pane.since_ms` (`dogr-hc`) is the core's `status_ms`, else `created_ms`; the row shows its age in the short form | The core records both |
| Git refresh | `DogrApp` runs a timer (every 2 s); for each connected machine it asks the git book which folders are due (10 s life), asks `machine.exec` in the background (`dogr_hc::git::fetch`) and writes the answer back. A folder that is not an absolute path (the home space `~`) is never asked; its rows show `~` | The G3 library is used as designed; failures stay silent |
| Colours | `Palette.space` holds six colours taken from the theme tokens `ansi6, ansi3, ansi4, ansi5, ansi2, ansi1` (herdr-app's order), indexed by the saved colour slot; the letter in the square is the theme background | Every colour comes from the theme (rule 5) |
| Header | Title (cut first when the column is narrow), count (all spaces of the machine), then bell (needs-you filter, tint = blocked colour, in memory only), list/sort icon (tree or urgency, saved), fold icon (tree mode only, saved), `+` (still the old one-click "new terminal workspace" until G6). Icons: `Bell`, `Menu`, `SortDescending`, `Minimize` with tooltips from the iOS keys | The same switches as the iOS header |
| Cards | Square with the first letter, title button (an unchosen card chooses its most urgent pane, a chosen card opens its details), git line, pane rows (status dot, title, branch or `~`, age), a thin line between tab groups, nested worktree cards in a raised box. Folded cards show a row of dots (16) or per-state counts. A right click on a card header opens the details | As specified |
| Pop-ups | Space details (rename, folder with Copy, branch, tabs and panes, id, Remove workspace with a confirm page that closes every pane) and pane details (rename, status, program, folder, branch, workspace, last active, id, Remove pane with a confirm page); both live in the `PopWindow` and use the iOS texts; names are local aliases in `workspace.json` (new text `desktop.names.rename.hint`) | Rename never touches the core; the core keeps its own names |
| Where the code is | `crates/dogr-app/src/ui/spaces_area.rs` is a child module of `ui.rs` (it needs the private fields of `DogrApp`) | `ui.rs` was over 2000 lines |
| Not built here | The close cross on a pane row is gone (closing is in the pane pop-up); program pictures (G9) | As planned |

Checked in a real window (scratch session; fixture: a temporary git repository, a worktree of it on branch `feature-x`, a plain folder, fake agents that are small compiled programs named `pi`, `codex` and `claude`): the worktree nests inside the repository card with its branch line; the tab divider; branch `main`, `feature-x` and `~` on the rows; ages; the header with all three switches fits in the 215 px column (buttons 20 px); clicking an unchosen card chooses its first agent pane and clicking the chosen card opens the details; rename of a workspace (saved in `workspace.json`, shown on the card, the avatar letter and the pop-up; the repository name appears in the git line); the pane pop-up; closing a pane through the confirm page (terminal gone from `hc ls`, the card and the counts updated, an emptied space disappears); fold (agent dots on the folded card, none for a shell only); urgency mode (agents first, newest first, then shells, the space mark and `space · branch` on each row); the needs-you filter with "Nothing needs you". Not checked: the colours of working, needs-you and ready rows (the fake programs report no state; the colours are covered by unit tests of the level rules only), the held order with a real pointer, a remote machine with git facts, Remove workspace with several panes.

As built in G6 (2026-11-28), where it differs from the plan above:

| Part | Built |
| --- | --- |
| Modules | `dogr-hc/src/agents.rs` (the table, the check, the launch wrapper, the per-machine cache), `dogr-hc/src/worktree.rs` (the rules, the script, `add`), `dogr-app/src/menu.rs` (what is offered and the words of a problem, as plain data), `dogr-app/src/ui/new_area.rs` (the two pop-ups). `DogrApp::launch_terminal` starts a terminal in a folder with given labels and tells the caller how it ended; the old one-click `+` is gone |
| Header `+` | `InfoPop::NewSpace`: hint, folder field (Enter also creates), the folders the machine's workspaces use (click fills the field), `New space`. An empty folder is the machine's home. A leading `~` is **not** expanded: the core refuses and its own words are shown under the field ("cannot start ... No such file or directory"), and the page stays open for a correction. The same button closes the page again |
| Card `+` | Only on the selected card of a connected machine. `InfoPop::Menu` with three pages (`Start`, `Create`, `Open`); the same button closes it. Opening it asks for the machine's agents when the answer is older than a minute (a failed check is asked again after ten seconds) |
| Agent probe (A4) | One `machine.exec` of herdr-app's `check` script run by the machine's login shell, so the machine's own `PATH` decides (a Homebrew or `~/.local/bin` program is found, as in herdr-app). The table is herdr-app's `defaults/programs.json` startable agents in its order: 19 programs (claude, codex, pi, opencode, cursor, copilot, amp, gemini, grok, antigravity, crush, dsh-tui, goose, hermes, kimi, kiro, omp, pig, qoder). Names are shown as they are; icons wait for G9. Limit: the status dots only know the agents in `AGENT_NAMES` of `dogr-hc/src/world.rs`; a pane of copilot, amp, gemini, kimi, crush, qoder, pig or goose looks like a shell pane until G9 |
| Starting a program | Terminal and agents start as a new tab group of the workspace: labels `herdr.space` = the workspace's id and a new `herdr.tab`, folder = the workspace's folder. An agent runs through herdr-app's `launch` wrapper (the login shell runs the program and then stays as an interactive shell, so a program that fails on start leaves a shell with its message instead of a closed pane). Seen in the window: the real `codex` on this machine printed its own "Missing optional dependency" error and the shell stayed. The menu closes at once; a failed start goes to the status line |
| Worktree rows | Offered only from a main checkout whose git facts are in the book; otherwise both rows are quiet and a line tells why (`manage.workspaceMenu.worktree.noRepo`, `.isWorktree`). A worktree workspace never offers worktrees |
| New worktree | Branch, base (grey text and a line "Default base" show the main checkout's head), parent folder. The words are checked here first (`ref_ok`, `parent_ok`, the same rules as Collie's `worktree-add.ts`) and again by the script on the machine. The only write is `git worktree add --quiet --no-track -b <branch> -- <folder> [<base>]` in the main checkout, folder `<parent>/<slug>` or `$HOME/.herdr/worktrees/<repository folder>/<slug>` (`slug` = lower case, other characters become `-`). On success a shell opens in it as a **new workspace** (its id made here) and `Store::set_base` keeps the base (what was typed, else the head of the main checkout). Every refusal has its own sentence (`desktop.menu.error.*`; git's own words shown as they are); a worktree that exists after a lost answer is accepted on retry (same path and branch in `git worktree list`); "created but the shell did not start" is told apart, and pressing the button again only starts the shell. Closing a worktree workspace never removes its folder |
| Open worktree | The list is `git worktree list --porcelain` without the main checkout, bare and prunable entries. A row of a worktree that a workspace already has says `Already open` and chooses that workspace; another row fills the path field. The path typed must be one of the list (else `desktop.menu.notWorktree`) |
| Not checked in a window | Right click on the machine card body; a very narrow window; a remote (ssh) machine (the live test and the scripts run the same calls through `machine.exec` on a loop machine) |
| Tests | `agents` 10, `worktree` 10 (real git, a temporary `HOME`), `menu` 5, `session` 1; ignored live test `a_worktree_is_added_on_the_machine_that_owns_the_repository` (scratch core, loop machine) |

### As built in G7

| Part | Built |
| --- | --- |
| Modules | `dogr-app/src/reorder.rs` (the rules as plain data: `Container`, `Carried`, `Over`, `moved`, `after_middle`, `may_land`, `save`), `dogr-app/src/ui/drag_area.rs` (the engine's drag and drop wiring: `Slot`, `reorder_source`, `reorder_target`, the small picture that follows the pointer) |
| What can be carried | A first-level card (press its name), a worktree card inside a card (press its name), a tab group (press any of its pane rows: a tab group has no order inside it, that is the split layout of G8, so the whole group goes). The small picture says the card's title, or the first row's title and `+N` for a group with more rows |
| Where it can land | Only next to a neighbour of the same list: first-level cards among first-level cards (`space_order`), tab groups and worktrees among the children of one card (`tab_order`, keys `tab:<id>` and `worktree:<id>`). A tab group never moves to another card, a worktree never leaves its main checkout, and nothing is moved in herdr-core. A drop in another list does nothing |
| Drop place | The neighbour's upper half means before it, the lower half after it. A 2 px accent line at the top or bottom edge of the neighbour shows it while the drag is on. A move that would change nothing (onto itself, next to where it already is) shows no line |
| Saving | On release the new order is saved at once in `workspace.json` (`Store::set_space_order` / `set_tab_order`). A worktree card's own tab groups are now sorted by the `tab_order` kept under the worktree's space id (before, only first-level cards sorted their children) |
| Only in the whole tree | Dragging is off in the urgency list and while the "needs you" filter is on (the filter hides cards, so a drop place would be a guess) |
| `worktree_order` | Removed from the store (the field, its getter and setter, the cleanup line and the test line): worktrees and tabs share `tab_order` since G5, so it was never read |
| Window check (scratch session, synthetic drags with `agent-desktop drag`) | Card moved to the top of the list; a single-row tab group moved before a two-row group (the line and the picture were seen during the hold); a worktree card moved before the tab groups of its card; the order file was read back (`space_order`, `tab_order`); a drop of a tab row on a card of another list changed nothing (file unchanged); a plain click still chooses a pane |
| Not built | The list does not scroll by itself while something is dragged near its edge (drag to a visible neighbour, or scroll first); no keyboard way to move a card; no animation of the gap |
| Tests | `reorder` 6 (before and after, no-change moves, unknown keys, own-list rule, saved order read back by the store), `workspaces` +1 (a worktree's tabs follow the saved order) |

### As built in G8

| Part | Built |
| --- | --- |
| Modules | `dogr-app/src/split.rs` (the tree rules as plain data, no GPUI: `fit`, `add_pane`, `set_ratio`, `min_size`, `clamp_ratio`, `ratio_at`, `neighbour`), `dogr-app/src/ui/terminal_area.rs` (the terminal column, the split drawing, dividers, the two split buttons; `terminal_column` moved here from `ui.rs`), `Model::selected_tab()` and `store::splits_key` |
| What is shown | The tab group of the selected pane (`Model::selected_tab`). One pane is drawn as before, with no border; two or more are drawn by the split tree, each leaf with a 1 px border |
| Split buttons | Icons `panel-right` and `panel-bottom` with the tooltips `desktop.split.right` and `desktop.split.down`. They are enabled when a tab is shown and its machine is connected. The new pane is a plain shell of the machine (`session::shell_argv`) in the folder of the focused pane when that folder is a real absolute path (`git::askable`), else the machine's home, with the same two labels as the focused pane (`session::labels_in`). It is remembered as a `PendingSplit` (15 seconds) and placed next to the focused leaf as soon as the world shows it; the new pane gets the focus |
| Tree rules | `fit` is run for every tab of every connected machine on each world update and saved only when it changed: gone panes are cut out and their sibling takes the place, a pane the tree does not know joins at the right of the root (ratio = old leaf count / (old count + 1), so it gets an equal share), a tab with one pane has no tree. A ratio is kept between 0.05 and 0.95; a leaf is never smaller than 160 x 80 px (a ratio that would break it is clamped, a window too small for the minimum falls back to 0.5). The divider is 4 px |
| Storage key | `<space id>/<tab id>` (`store::splits_key`), not the tab id alone, because tab ids are only unique inside a space. A divider drag changes the tree in memory while the pointer moves and is written to `workspace.json` when the drag ends |
| Drawing | Nested flex boxes: the two parts of a node get `flex_grow` of ratio x 1000 and 1000 - ratio x 1000, a minimum size from `min_size`, `overflow_hidden`; between them the divider with the resize cursor and an invisible drag ghost. The ratio is computed from the pointer position and the container's bounds, so it follows the pointer exactly |
| Attached panes | Every pane of the shown tab is attached to its terminal at the same time (`ensure_attached`), each sizes itself from its own bounds and tells the core (so a divider drag sends many resizes: zsh redraws its prompt on each, this is its normal reaction to a size change). Every shown pane counts as seen for the "done but not yet looked at" memory |
| Focus | A left press on a leaf chooses that pane (the workspace list and the breadcrumb follow) and the terminal view takes the keyboard. The focused leaf has a border in the theme's accent colour, the others in the theme's border colour |
| Closing | Nothing new: the pane pop-up kills the terminal, the world loses the pane, the tree is fitted again and the neighbour in tab order (next one, else the one before) becomes the selected pane. Closing the last pane of a tab leaves no tree |
| Window check (scratch session) | Two panes side by side; split down and split right gave a 2 x 2 grid and the new pane was focused; a vertical divider stopped at the minimum; a horizontal divider drag was saved (ratio 0.318 in the file); a click chose the right pane; removing the focused pane through the pop-up left a clean layout and moved the selection to the neighbour; a terminal made outside Dogr (`hc run` and `hc label`) joined at the right of the root with ratio 0.8; the worktree card's tab showed its own two-pane layout |
| Not checked in a window | A very narrow window (the minimum sizes are only unit-tested), the disabled buttons (no pane, offline machine), a remote (ssh) machine, restart persistence (covered by the store round-trip tests; the scratch core renumbers its panes on restart) |
| Not built | Moving the focus between panes with the keyboard, rearranging panes by drag, zooming one pane to the full area, a gap animation |
| Tests | `split` 22 (fit, add, ratio limits, minimum sizes, neighbour, storage round trip), `model` +1 (the chosen tab), `store` +1 (the key names the space and the tab) |

### Texts

New keys go into the shared table `app-ios/Herdogr/l10n/strings.csv` of the parent repository under `desktop.*`, each with all twelve languages in the same commit, and are checked with `python3 tools/l10n.py check` and `python3 tools/check-l10n.py` in the parent. Every iOS key that already says the same thing is reused (`manage.workspaceMenu.*`, `manage.folder.*`, `overview.needsYou`, `workspaces.mode.title`, `workspaces.fold`, `manage.newSpace`, `space.details.counts`, `machines.forget`, ...). The three titles are English words in every language.

### Work plan

Each item ends with the checks of `AGENTS.md` (`cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`, `tools/check-english.py --worktree`), a check in a real window in a scratch session (screenshots through `agent-desktop`, scratch `DOGR_CONFIG_DIR`), this page updated, and its own commit.

| Item | Content | Tests |
| --- | --- | --- |
| G1 (done 2026-11-28) | `PopWindow`: spike for options A and B (arrow drawing, one-frame flicker, focus), then the control; settings and add machine moved into it. Result: option B, see "How it is built" | Unit tests of the arrow geometry (six); window check of arrow, Esc, outside click, focus, drop-down inside, narrow window |
| G2 (done 2026-11-28) | Machine area: header, cards, details pop-up, remove through the pop-up, empty state. The rename in the pop-up waits for G4 (the alias store); see "As built in G2" | Agent-dot plan (`agent_dots.rs`, 9 tests) and the arrow rule (`arrow_points_at_click`, 2 tests); window check |
| G3 (done 2026-11-28) | Git through `hc`: `machine_exec`, the script and its parser, the cache and refresh rules. The library only; the refresh thread that fills the book is started by the workspace area (G5), because nothing shows the facts before that | Parser and book unit tests, the script run by plain `sh` on real repositories, ignored live test with a temporary repository and worktree; see "As built in G3" |
| G4 (done 2026-11-28) | Dogr's local storage (`workspace.json`) and the stores on it: aliases, colours, order; the machine rename that uses it; see "As built in G4" | Round trip, broken file, garbage collection of pane keys (18 unit tests); window check of the rename page |
| G5 (done 2026-11-28) | Workspace area: header with `+` and the three switches, cards, pane rows, tab dividers, worktree nesting, git line, details pop-ups, fold, urgency mode with held order, notices | Urgency ranking, fold dots, held order, child ordering as unit tests; window check; see "As built in G5" |
| G6 (done 2026-11-28) | New workspace pop-up, per-card `+` menu (terminal, agents, new worktree, open worktree) with the probe of installed agents; see "As built in G6" | Probe parser and launch wrapper (10 tests), worktree rules and script on real git repositories (10), the pure menu decisions (5); ignored live test of worktree add in a scratch core; window check of every page |
| G7 | Reorder by drag in the workspace area | Move and drop rules as unit tests; window check with synthetic drags. **Done 2026-11-28** |
| G8 | Terminal area: bar without tabs, the two split buttons, the split tree, dividers, several attached terminals, focus, closing | Split tree unit tests (split, close, unknown pane, ratio limits, persistence); window check with two and four panes. **Done 2026-11-28**, see "As built in G8" |
| G9 | Program icons for the pane rows (the pictures that the parent's `tools/agent-icons.ts` draws from Collie's data) (the "done but not yet looked at" memory was built with G5, see "As built in G5") | Icon table test against the agent list; window check |

The order can change if the owner wants something earlier. G1 comes first because every later item needs `PopWindow`, G3 and G4 before G5 because the cards read them.

### Assumptions and open questions (each has a default; the owner can say "confirm" or change one)

| No | Question | Default | Why this default, and the other choice |
| --- | --- | --- | --- |
| A1 | The title at the top left of the machine area: the owner's note said "workspaces", read as "Machines" | `Machines` | The iOS app shows `Machines` there and `Workspaces` over the workspace list. Two lists with the same title would be confusing. The other choice is literally `Workspaces` in both, which is clearer in no way |
| A2 | Renaming a machine: a local alias in Dogr's storage, or `machine.rename` in herdr-core | Local alias | Spaces and panes are renamed locally by the owner's answer 1; machines follow the same rule, the original name stays visible, and herdr-app is not affected. The other choice (`machine.rename`) gives one name in every client, but it changes the machine part of every terminal address and can break scripts that use `machine/t7` |
| A3 | A click outside a pop-up: closes it and is swallowed, or closes it and also acts on what is under the mouse | Closes and is swallowed | It is what the iPad popover does, and it avoids pressing a destructive control by accident. The other choice is faster for people who click through, at the cost of surprises |
| A4 | "Installed agents" in the per-card `+` menu: probe the machine for the programs of herdr-app's table, or show the fixed list | Probe (one `machine.exec` per machine, cached for a minute); done in G6 | The iOS app shows only what is installed. The fixed list is simpler, but offers programs that fail to start. The probe needs the same exec call as git, so it adds no new mechanism |
| A5 | Program icons in this round | Yes, in G9 | The owner said "everything iOS has". They need the pictures drawn by `tools/agent-icons.ts`; if these cannot be shown by GPUI as they are, the fallback is a coloured letter badge, and the real icons wait |
| A6 | Press and drag for manual reorder (instead of iOS's press and hold) | Press and drag; the engine starts a drag after 2 px of movement (a fixed value in gpui-fast), a press that does not move is still a click | A hold timer is awkward with a mouse and a click would have to wait for it. The other choice, a drag handle on each card, takes space and differs from iOS |

## Feature comparison with the iOS app

| Category | Feature | Version 1 |
| --- | --- | --- |
| Brought over directly | Three-column UI, machine cards and space cards (with status dots and local aliases), pane details, creating and closing panes and workspaces, selecting and copying terminal text, font scaling (80% to 140%), colour themes (the same file kind, 868 of them), twelve languages (the same master table), saving and restoring state, logs, loading marks | Built |
| To be rewritten | Push becomes system local notifications (received while the window is open); scanning a QR code becomes pasting a link or dropping in a QR picture; keeping the screen on becomes the system's sleep prevention; the Keychain becomes each system's key store; the feedback mail becomes exporting a log archive; the SSH installation when adding a machine becomes the system `ssh`; one loading mark per area is taken over as the same rule | Built |
| Depends on Collie, later | Chat view, question cards, pictures, queued messages and "guidance", the demo machine (its screens come from a scene recorded with Collie), "Update Collie on the computer" on the machine card | Not built |
| Source of data to be checked | Worktree cards, sorting by priority and urgency, push rules: on iOS the data comes from Collie, and whether the first desktop version can get it directly from `hc` has not been checked | To be checked |
| Not brought over | The five support purchase tiers, rating requests, TestFlight and install-channel logic, the notification extension, app icon and launch page logic, portrait/landscape rotation and the sliding of stations | Dropped |

## Engine: risks of gpui-fast and the verification plan

### Facts from reading the source (2026-11-27, reading code only, nothing compiled)

| Item | Fact | Consequence |
| --- | --- | --- |
| The terminal needs patches that herdr itself added to GPUI | `vendor/gpui-pre/src` of herdr-app has 6 `HERDR:` markers: 4 are terminal-specific (`ShapedLine::with_cell_positions` places glyphs on cell boundaries, unscaled font metrics, and reading the font's OpenType tables to compute the cell size, the last two taking a few lines each in `text_system.rs` and `platform.rs`), and the other 2 concern when a window paints its first frame and when it updates (`window.rs`). The terminal's cell painting, `paint_grid`, uses `with_cell_positions` | The terminal code **cannot be moved as it is** onto another GPUI |
| gpui-fast does not have these patches | Searching the gpui-fast source for `with_cell_positions` finds 0 places; it has `ascent`, `descent`, `advance`, `em_width`, `units_per_em` and its own `em_metrics.rs`, but no interface for reading OpenType tables | Either we rewrite "place glyphs on cells" on our side (position each glyph with `paint_glyph`, which herdr already does), or we send a patch to gpui-fast (Apache-2.0, pull requests accepted), or we copy it and maintain our own |
| macOS does not wake every frame when idle | herdr's patch makes an idle window stop its display link. The macOS part of gpui-fast has `display_link_lifecycle.rs`, which by its name manages this, but whether it is equivalent has not been verified | Idle CPU must be measured |
| herdr's patches to gpui-kit are elsewhere | The copy of gpui-kit that herdr carries (base library 0.7.1; we use 0.11.0) has 130 `HERDR:` markers, concentrated in `shell` (for JS modules) and `base/text` (text view, Markdown); `gpui_base::input`, which the terminal uses, has no patch marker, and that module is still in our 0.11.0 | The terminal's input control should work with the upstream version, but the versions are far apart and whether the interface changed has not been checked |
| Toolchain | The gpui-fast repository is developed with Rust **1.98.1** (its `rust-toolchain.toml`) and states no minimum version; the 1.95.0 pinned in the skeleton was copied from herdr-app, and **whether it can build gpui-fast was not verified**. The default Rust on this machine is 1.94.1 (the newest stable is 1.100.0), 1.95.0 is installed, and there is no 1.98.x | A newer Rust has to be installed before the build verification; the owner decides |

### Verification plan (the results of steps 1 and 2 are below in "Verification results")

| Step | Content | Pass criterion |
| --- | --- | --- |
| 1 | Install a recent enough Rust, and build and open the smallest program (`gpui-kit` with `gpui-fast`, an empty window) on this Mac | The window opens; note the build time and the Rust version used |
| 2 | Move the terminal's cell painting: first draw one screen of fixed fake data (without libghostty), positioning glyph by glyph | English, wide characters (Chinese), bold and italic, underline, cursor and selection are all right; compare side by side with herdr-app on the same screen |
| 3 | Connect libghostty (`ghostty-sys`, needs Zig 0.16.0) and `hc connect`, and run a real shell | Typing, scrolling, selecting and copying, and composing text with an input method (Chinese) work. **Reached:** typing, arrow keys and Ctrl+C all work, and continuous flooding output is smooth; scrolling, mouse, selecting and copying, pasting and Chinese input-method composing are in the "2d Input" rows |
| 4 | Measure idle CPU and the frame rate during continuous output | Idle close to 0; not much worse than herdr-app (the exact numbers are set at verification time) |

The fallback if step 2 does not pass: add a "place glyphs on cells" interface to gpui-fast (preferably sent upstream), or go back to herdr's patched version of `gpui-pre` (`gpui-kit` can already choose that engine).

### Verification results (2026-11-27)

| Step | Result | Data and method |
| --- | --- | --- |
| 1 Empty window | Passed | Rust 1.98.1, `gpui-kit` 0.11.0 with only `gpui-fast`, `component` and `assets`. A debug build with a clean cache took 2 min 09 s (5 min 12 s of CPU in total). The window opened, and the label and button were normal. Idle CPU: sampled every 2 seconds, 0.0% in all 5 samples (debug build, about 86 MB of memory) |
| 2 Terminal cell painting | Passed (without herdr's patches) | One screen of hand-written fake data. `ShapedLine::with_cell_positions` does not exist in `gpui-fast`, but `ShapedLine` dereferences to the public `LineLayout` whose fields are all public, so we rewrote it on our side with an extension trait (`cell_positions.rs`) and did not change the engine. The font tables are read by ourselves with `ttf-parser` (`cell_metrics.rs`), again without patches. Box-drawing and block characters are drawn directly with herdr-app's `sprites.rs` (339 lines, one changed import line) as shapes that fit the cells exactly, with nothing else changed |
| 2 Numeric check | Passed | Pixel statistics on the window screenshot: 80 digits take exactly 640 pixels (80 cells times 8 pixels); each of the 80 cells has strokes, and the centre of the strokes falls inside its own cell (offset 3.5 to 4.0 pixels); 8 Chinese characters each sit in two cells 16 pixels wide, with 1 to 2 pixels left on each side and no stroke leaking outside. Bold, italic (two variable fonts), underline, colour emoji, selection background and block cursor all look right to the eye |
| Idle CPU (cell-painting window) | Passed | The same 5 samples were all 0.0% |
| 3a Terminal state and keys (no window) | Passed | `vt.rs` (libghostty keeps the screen state; all 69 original tests pass), `links.rs` and `win32_keys.rs` were moved from herdr-app, and `keys.rs` (key encoding) was added with 2 new tests: common keys, arrow keys that follow the program's cursor-key mode, and Option as Alt on a Mac. `ghostty-sys` was built on this Mac with Zig 0.16.0 (1 minute) |
| 3b Real shell (no window) | Passed | `crates/dogr-hc/tests/live.rs`: in an isolated herdr-core session it starts a real `/bin/zsh -f`, connects through the framed connection of `hc connect`, and feeds the bytes into the screen state; it types `echo dogr-$((6*7))` and waits until a line of its own with `dogr-42` shows on the screen; then it resizes the terminal to 100×30 and checks that `stty size` prints `30 100`; finally it ends the terminal. 0.32 seconds, passed in 2 runs. Comparing `ps` before and after, the owner's `default` session and the processes of Herdr.app did not change, and the temporary folder was deleted |
| 3c Live terminal in a window (real picture) | Passed | `crates/dogr-app/examples/live.rs` opened on a 1080p screen at scale 1, and the window screenshot was checked item by item: the prompt, the blue and purple of `ls -G`, bold, italic, underline, red, true-colour orange, the Chinese text for "hello, world" (each character takes two cells), the box lines `┌─┐│└┘` (they join up), and the block cursor were all right. The screen was 190×55 cells (the window works out the number of cells from the font and tells the program) |
| 3d Keyboard input | Passed | With `agent-desktop press` (`CGEventPostToPid`, keys sent straight to our process) it typed `echo dogr-keys` plus Enter in the window, and `dogr-keys` appeared on the screen; after typing `sleep 100` it pressed Ctrl+C, `^C` appeared and the prompt came back; two presses of the up arrow brought back the history command `echo dogr-keys`. Only these keys were tested, not the full set of function keys and key combinations |
| 2c Idle CPU and continuous output | Passed (not compared with herdr-app) | `DOGR_STATS=1` prints the frames and bytes read every second. **Release build:** idle CPU was 0.0% in all 5 samples, 0 frames a second, about 104 MB of memory; flooding with `seq 1 3000000` took about 3.5 seconds at about 11 MB/s, the frames reached 64 a second (this screen is 60 Hz, so that is the ceiling), CPU about 85% (a bit over one core), and it returned to 0.0% afterwards. The **debug build** used 135 to 148% CPU for the same flood, so the debug numbers are not a conclusion |
| 2d Scroll wheel (normal screen) | Passed | In a real window `agent-desktop mouse-wheel --headed` scrolled up 10 notches, and the first line went from 247 to 217, that is 3 lines a notch (the macOS wheel rule, the same as herdr-app) |
| 2d Drag selection and copy | Passed | Dragging over the 3 lines 219 to 221: the highlight is right (whole lines to the end of the line, the last line only up to the pointer); after Cmd+C the clipboard is exactly `219\n220\n221` (it was `before`). A double click selects a word (`alpha`), a triple click selects the whole line; Cmd+A selects everything (including the scrollback, 401 lines) |
| 2d Auto-scroll when dragging to the edge | Passed | With 400 lines, dragging from line 40 to above the top edge of the window and holding for 1.5 seconds: the selection extended up to line 306, and copying gave 82 lines (without auto-scroll it would be only about 41 lines) |
| 2d Paste | Passed | Cmd+V pasted three lines at the prompt (zsh bracketed paste, not executed), and the screen returned to the bottom at the same time |
| 2d Selection cleared by typing | Passed | After selecting, pressing the up arrow: the highlight disappeared and the previous command was recalled |
| 2d When a program wants the mouse | Passed | With `printf '\033[?1000h\033[?1006h'; cat -v` turning mouse reporting on: 2 notches of wheel up sent 6 wheel-press reports (`^[[<64;21;7M`, column and row are the cell under the pointer); a click sent a press and a release (`^[[<0;21;7M`, `^[[<0;21;7m`); a plain drag sent only the press and the release and did not select |
| 2d Alternate screen | Passed | In `seq 1 300 \| less`, 4 notches of wheel down moved the first line from 1 to 13 (12 down-arrow presses) |
| 2d Chinese input method | Passed | The system input source was Pinyin. Typing `nihao` showed the underlined preview `ni hao` at the cursor; pressing Space committed it, the two Chinese characters meaning "hello" appeared on the screen, and the cursor sat after the two wide cells; committing clears the selection (re-tested in the window after the code change) |
| Bright block at the end of a line | Not a drawing problem | The screenshot shows a bright block at the end of the first line. Reading the screen state confirmed that the last cell is "a space whose background colour equals the foreground colour", an inverse-video space that zsh itself prints when a wide character wraps; we draw it as it is, so the cursor is not drawn wrongly |
| 2e Side-by-side comparison on the same screen (herdr-app) | Passed, with 3 small differences | The opponent: the release build of herdr-app 0.1.17 (commit `2d1464e`), which I built myself in `/tmp/dogr-herdr-app` (Rust 1.95.0, 3 min 28 s) and ran **in isolation** (its own home folder, settings and herdr-core session; the owner's Herdr.app was not touched, and the process lists before and after were identical). Same conditions: font JetBrains Mono 14, theme atom-one-dark (background `#21252b`), cells 120×37 (herdr's pane reads 120×37 with `hc get t1`; after we resized our window to 980×720 the program read `37 120`). The content is a fixed screen (`tools/compare/screen.py`; the numbers below are from the version before 2f, after which its lines 14 to 18 were replaced by underline cases, see the 2f row. It had 20 lines then: a number ruler, bold, italic, underline, strikethrough, dim and inverse, the 16 colours, background colours, gradients, box lines, blocks, Chinese-Japanese-Korean text, emoji, Braille, ligature symbols, letters). Screenshots of both windows (scale 1) were aligned to the whole pixel using our ruler line as a template: the ruler line of 8960 pixels had **zero difference**. In the 648×364 cell area, 64367 pixels had strokes on either side, and 271 of them (0.42%) differed; 17 of the 20 lines had zero difference (including Chinese-Japanese-Korean text, colours, background colours, gradients, blocks, Braille and ligature symbols) |
| The three differences of 2e (before 2f) | Causes found; the first was fixed in 2f | (1) Underline and strikethrough were 1 pixel lower than herdr's (underline on line 15 against line 14, strikethrough on line 9 against line 8). Cause: we handed the line to the engine to draw (1 pixel thick, position decided by the engine), while herdr works out the position itself from the font's `post` and `OS/2` tables (`terminal.rs` lines 1875 to 1891) and draws double, dotted and dashed lines by itself, whereas we drew all of them as single lines then; (2) a few anti-aliased points of the box-line row differed (24 pixels); (3) the edge of the heart emoji differed by 19 pixels |
| 2f Underline and strikethrough | Passed | Method: as in herdr, the lines are no longer handed to the text engine but drawn as shapes after each row of text (`row_decorations` and `paint_decorations` in `paint.rs`), with position and thickness worked out from the font's `post` (underline) and `OS/2` (strikethrough) numbers, and when the font lacks them or the thickness is 0, a value derived from the text height (`decoration_lines` in `cell_metrics.rs`, numbers taken from `ttf-parser`). All five styles (single, double, wavy, dotted, dashed) are drawn, also on blank cells, box lines, wide characters and cells with a background colour. **Comparison (the same method as 2e):** lines 14 to 18 of the fixed screen were replaced with these cases (five styles, a red underline, a dimmed red underline, underline plus strikethrough, bold-italic underline, five lines on blank cells, wide characters, box lines and blocks, underline on a blue background, strikethrough on a red background): those 5 lines and line 2 of the new screen, 6 lines in all, have a pixel difference of 0 against herdr-app (not even differences below the threshold); in the whole 648×364 pixel area only 43 of the 57984 pixels with strokes still differ (0.07%), all in the arcs of the box-line row (24) and the edge of the heart emoji (19) |
| The two remaining differences of 2f | Cause guessed, not investigated | The anti-aliasing of the edges of the arcs `╭╮╯╰` and of the heart ❤ (font fallback) differs: position and size agree (only the heart was measured: the outer frame of the strokes is the same on both sides, 46 against 44 ink points), only the grey levels of the edge differ, which looks more like a difference between `gpui-fast` and herdr's `gpui-pre` in the rasterising of paths and fallback glyphs than a wrong position or size. Switching the engine to check was not tried |
| 2f Nothing got worse | Passed | 9 unit tests were added (4 for the line position calculation, 5 for merging line segments by cell), and `cargo test` of the whole workspace passes (88 in `dogr-term`); flooding still takes 3.62 seconds, the app's CPU 3.11 seconds, memory 114 MB, up to 64 frames a second, idle 0.0%, the same as before the addition |
| 2e Idle usage comparison | Passed | 2 measurements each, 10 seconds each, window in the foreground and a single terminal running `sleep`. herdr-app: CPU 0.5% and 0.4%, memory about 130 MB; ours: 0.0% both times, memory about 102 MB. **This does not mean ours is leaner:** herdr also has the side bar, tab bar and status bar, which we do not have yet; the difference mainly shows that "the terminal itself has no extra wake-ups" |
| 2e Flooding comparison | Passed | The same program `jot 3000000 1` (3 million lines), cells 120×37 on both sides, 2 runs each. herdr-app: the program took 3.95 and 3.98 seconds, the app process used 5.65 and 5.77 seconds of CPU (the flood plus 2 seconds of finishing), memory 141 MB, 233 and 237 frames drawn; ours: 3.67 and 3.66 seconds, CPU 3.19 and 3.14 seconds, memory 114 MB, 223 frames drawn (up to 64 frames a second). Only the app process is counted; the herdr-core process on either side is not included. Again this does not directly say "we are faster": herdr draws the rest of the UI too |
| 2e Method and reproduction | Repeatable | The scripts are in `dogr-desktop/tools/compare/`: `screen.py` (the fixed screen), `flood.sh` (the flooding program), `herdr_run.py` (runs herdr-app in isolation and measures it), `ours_run.py` (runs our `live` example and measures it), `compare.py` (pixel comparison, needs numpy and Pillow); the intermediate files are all in `/tmp/dogr-compare`. The isolation of herdr-app follows its own `scripts/bench.py` (`HERDR_APP_HOME`, `HC_SESSION`, the four `XDG_*`, with the update, telemetry and feedback addresses pointing at a closed local port), and `update-notes.json` is written beforehand so that the "release notes" window does not cover the terminal. The example gained `--exec <program> [arguments...]`, which runs a fixed program instead of a shell |
| C Three-column skeleton (real window) | Passed | Debug build, window 1536×1050, scale 1: at first the machine column is 220 and the space column 300 (the maximums), and the terminal column holds a real zsh prompt; clicking studio-mac shows its two spaces and the hint "Choose a space or an agent"; after clicking the claude pane that row is highlighted, the space card is outlined, and the top bar shows "studio-mac / herdogr · claude" and the "Demo" hint; clicking This Mac again clears the selection, and clicking a zsh pane brings the terminal back with its scrollback and keyboard focus intact; pasting `echo dogr-$((6*7)); ls -G /` and pressing Enter gave `dogr-42` and a coloured directory listing |
| C Narrowing and the dividers | Passed | At a window width of 1000 all three columns are there; at 500 the machine column collapses (space column 190); at 320 the space column is still there (190 ≤ 60% of 320); pulling back to 1400 restores 220 / 300. Dragging the divider between the space column and the terminal column changes the space column from 300 to 230; dragging the divider between the machine column and the space column changes the machine column from 220 to 160 and the space column to 290. With the space column at its maximum of 300, dragging the machine column's divider further left has no effect (matching the "maximum" rule) |
| C Theme and colour parity | Passed | `cargo test -p dogr-theme`: 5 unit tests plus 3 parity tests (`tests/parity.rs`) that compare, item by item, the colour names and values worked out for the four presets and at least 5 theme files with the expected files generated by herdr-app's own code in the parent repository (`app-ios/CollieKit/Tests/CollieKitTests/Fixtures/Themes/*.tokens.json`), and also compare `dogr.json` with the iOS copy; when the parent repository is absent these three tests are skipped automatically (this time they really ran and were not skipped) |
| C All checks | Passed | `cargo fmt --check`, `cargo clippy --workspace --all-targets` (no warnings), `cargo test --workspace` (`dogr-app` 16, `dogr-hc` 10, `dogr-term` 88, `dogr-theme` 5 plus 3, and 2 real-terminal tests that are not run by default), `tools/check-english.py`, `shellcheck`; after exit there were no leftover processes and no `/tmp/dogr-hc-test-*`, and the process lists of `hc`, herdr-core and Herdr.app matched those from before the start |
| D1 Observer (live test) | Passed | `cargo test -p dogr-hc --test live -- --ignored`, scratch session only: the observer updates spaces and panes as terminals, labels and the layout document change, and they vanish when the terminal is closed; with `--via 'sh -c'` connecting a second scratch session as a "remote machine": it can be listed, a terminal can be opened on it (the address `loop/tN` appears only under that machine), a duplicate name and a repeated add return `NameTaken` and `AlreadyAdded`, an unreachable ssh target returns `Unreachable` with the ssh message, and after `machine.rm` it is gone |
| D2 Real data in the window | Passed | Debug build, the scratch core starts empty, the window opens a first shell by itself, and the space name is the current folder name; the machine card shows "Spaces 1 · Panes 1"; clicking "+" in the space column adds a space and selects it, and the terminal picture is normal; after the × closes the pane the space disappears and the window returns to the first pane, whose picture is still there (it was not attached again). In the terminal `echo $HC_SESSION` gives `test-<process id>` and `hc machine ls` is empty: the `hc` in a terminal opened in the window talks to the scratch session, not the owner's session |
| D3 Add a machine (against a scratch sshd) | Passed | A scratch `sshd` (`127.0.0.1:2299`, its own host key, `AuthorizedKeysFile` in a scratch folder, `SetEnv` pointing `PATH`, `HOME` and `XDG_*` at the scratch folder, remote session name `dogr-sshd`). On the first click of "Add": the panel shows "This needs you in a terminal..." plus the core's own words `cannot reach ssh://ray@127.0.0.1:2299: Host key verification failed.`, and the "Install hc" check box and "Run in terminal" appear. After clicking it the window opens a new space whose terminal shows ssh's "Are you sure you want to continue connecting (yes/no)?" prompt, and typing yes accepts the host key; that time it ended with `Permission denied (publickey)` because I had swapped the authorised key (see the finding below), and pressing Enter closed the terminal and the space vanished. The second add in the panel: the sshd log shows `Accepted publickey`, the machine card `sshbox` is online and shows `ssh://ray@127.0.0.1:2299`; after selecting it, "+" opens a remote space, and in its terminal `echo $HOME` is `/tmp/dogr-sshd-test/home` (the other side's scratch environment, which proves the command really ran on "the other side"); closing the pane with × and "Remove machine" returned to this computer. The Cancel button closes the panel; the colour of the main button (Add) was the toolkit's default black and was changed to follow the theme's accent colour (`palette.rs`; the toolkit's main button reads its own four `button_primary*` colours, not `primary`) |
| D3 Cleanup | Passed | The scratch `sshd` was ended, the remote session `dogr-sshd` was stopped with `hc server stop` (with the same scratch environment variables), `~/.ssh/known_hosts` gained only one line `[127.0.0.1]:2299` and was restored from the backup made before the test (`known_hosts.old` was untouched), the scratch folder was deleted, and the process lists of herdr-core, `hc` and Herdr.app were identical, line by line, to those before the test |
| D All checks | Passed | `cargo fmt --check`, `cargo clippy --workspace --all-targets` (no warnings), `cargo test --workspace` (152 passed, 4 live tests ignored by default), `tools/check-english.py`; `python3 tools/l10n.py check` and `tools/check-l10n.py` of the parent repository pass |
| D3 Finding (written into the safety rules) | Confirmed | `ssh` does not look at `$HOME`; it finds the home folder through the account database: even when the core runs under a scratch `HOME`, the ssh it starts still reads the owner's real `~/.ssh` (keys, `known_hosts`). So a "scratch session" cannot isolate ssh: a test must back up and restore `known_hosts`, use a scratch `sshd`, and give the other side a scratch session name. This was written into the safety rules of the submodule's `AGENTS.md` |
| E Settings page (real window, scratch session, `DOGR_CONFIG_DIR` pointing at a scratch folder) | Passed | Both the gear and `Cmd+,` open it. Theme: typing `dracula` in the drop-down finds 3 items; choosing Dracula turns the whole window and the terminal dark, and `theme` in `settings.json` becomes `Dracula` (this was also the first time the desktop app showed a dark theme). Language: after choosing Simplified Chinese (shown by its own native name) the text of the panel and of the main UI turned Chinese on the spot, and `language` was saved as `zh`. Font size: the two buttons and `Cmd+=` / `Cmd+-` / `Cmd+0` all work (14 to 15 to 16 to 17 and back to 14), and `fontSize` is saved along; at size 14 `stty size` is 53 rows by 125 columns, and after raising it to 20 it is 37 rows by 83 columns, which shows that the number of cells was recalculated and the program in the terminal was told. Session: after choosing "My own" the red warning, the restart hint and "Restart now" appear and `session` is saved as `own`; after switching back to "Scratch session" it is saved as `temporary` |
| E Saving and restarting | Passed | Closing the program and starting it again (same settings folder): theme Dracula, Chinese, font size 20 and the scratch session were all still there. "Restart now": the old process exits, a new process (new process id) starts, the old scratch core folder is deleted and a new one is created; this step was done under `DOGR_SESSION=scratch`, so after the restart it was still a scratch session and the owner's real core was not touched |
| E The owner's own themes and a bad file | Passed | `Mine Teal.json` (atom-one-dark with a changed background) and `broken.json` (a missing field) were put into `themes/`: after "Reload" `Mine Teal` appears in the list and choosing it turns the whole window dark teal; under "Files that cannot be used" the panel lists `broken.json` and the reason (the `themes/xxx.json:` prefix that herdr-app's parser puts in the reason was removed; that was verified only in a unit test, and the window was seen before the prefix was removed). With `settings.json` changed to `{ not json` and the program started: the defaults are used, the bad file is saved as `settings.json.broken`, and a red note appears at the top of the panel |
| E All checks | Passed | `cargo fmt --check`, `cargo clippy --workspace --all-targets` (no warnings), `cargo test --workspace` (`dogr-app` 35, `dogr-hc` 10 + 32, `dogr-term` 88, `dogr-theme` 12 + 3, `dogr-platform` 4, and the real-terminal tests that are not run by default), `tools/check-english.py`; `python3 tools/l10n.py check` and `tools/check-l10n.py` of the parent repository pass; after exit there were no leftover processes and no `/tmp/dogr-hc-test-*`, the process lists of `hc`, herdr-core and Herdr.app matched those from before the start, and the owner's real settings folder `~/Library/Application Support/dev.dogr.desktop` was not created |
| E Finding (a quirk of the tool, not of the program; the cause was not investigated) | Recorded | When `agent-desktop mouse-click --headed` clicks the same button repeatedly, the "first click after a change of position" is lost each time (clicking font size larger: 14, 14, 15, 16, after which two clicks 0.4 seconds apart both worked). It looks more as if the synthetic click comes without a preceding mouse move, so GPUI does not yet think the mouse is over the button; a real person's click always moves first. `agent-desktop press` cannot send `cmd+,` (the current input source is Pinyin and it says "there is no comma without a modifier key"), so it was sent with the system events key code 43 instead |

What was not verified:

| Not verified | Reason or note |
| --- | --- |
| Scope of the side-by-side comparison | Compared only on macOS at scale 1, with the same font and the same theme, on one fixed screen. Output of real agents, a half-scrolled picture, selection highlight, cursor shapes, other font sizes, system fonts and a Retina screen were not compared |
| What was not looked at in the three-column skeleton | A Retina screen; the screens of the 10 languages other than Simplified Chinese (there is only the test that "the keys are complete", and no human has looked at them); dark themes were seen only for Dracula and one dark teal theme made by hand, not one by one; the colours that programs in the terminal draw themselves under other themes (the iOS app adjusts the lightness of program colours on a light background; the desktop app has not done that yet, and the minimum contrast is now 1.0, that is, no adjustment) |
| What D did not verify | Use against the owner's real `default` session (`DOGR_SESSION=default`: it attaches to real terminals and changes their size, and was not tried without the owner's consent); passwords and private key passphrases; `--install` really installing `hc` when the other side lacks it; the machine card in the "needs login" state (the code exists, it was never hit); what a machine looks like while "connecting"; the panel has no `--via` (custom connection command); the layout of the panel in the other 11 languages; Windows and Linux; the speed of switching panes with many panes and very long output; what a space made by Dogr looks like in herdr-app and Collie (only labels are written and not the layout document; Collie's rules read the labels but this was not measured, and herdr-app was not tried); the top bar title is still the process name `dogr-app` |
| What E did not verify | Choosing "My own herdr-core" on the settings page and then really restarting (the tests always carried `DOGR_SESSION=scratch`, so the owner's real core was not touched); the layout of the settings page in the other 10 languages; the theme names in other languages are all the original English names; the location of the settings folder on Windows and Linux (only unit tests, not run on those systems); the settings file being changed by another program at the same time; the scrolling feel of the drop-down with hundreds of themes; whether the settings panel scrolls when the window is very short (the panel is at most 640 pixels high and the code makes it scrollable, but it was not seen in a short window); the drop-down does not stop at the current theme when it opens but starts at the lightest end of the list (one must scroll down to find it); the font size changes only the terminal text |
| Width when a column is collapsed and expanded again | When a column is collapsed and then expanded, its width goes back to the initial value and does not remember the width the owner dragged it to |
| Edges of arcs and fallback glyphs | A grey-level difference of a few dozen pixels against herdr (see 2f); the cause was not investigated; if needed one could draw the same path on both engines and compare |
| Retina screen (scale 2) | During the tests the screen of the window was at scale 1, with cells of 8×18 pixels |
| Shift plus drag (force selection when a program wants the mouse) | The code follows herdr-app's rule (only "mouse reporting on and Shift not pressed" hands the mouse to the program), but `agent-desktop drag` has no modifier-key argument, and holding Shift with system events did not take effect either, so it could not be verified in a window |
| The input method candidate window | The candidate window is a separate system window and cannot be seen in a window screenshot; the position of the candidate window (`bounds_for_range`) exists only as code and no human has confirmed it |
| Input not done | Cmd plus click to open a link (`links.rs` was moved over but not connected), scroll bars, a context menu, middle-click paste, dropping files, pasting pictures, a find bar |
| Inertial scrolling on a trackpad | Tested only with a wheel; the accumulation logic for a trackpad has only the unit tests in `input` |
| A Chinese input method on an English input source, other input methods (Japanese, Korean) | Only Pinyin was tried |
| The flooding comparison used a 60 Hz screen | Both sides' frame counts are capped by the refresh rate of the display (ours up to 64 frames a second), so the question "who draws faster" was not measured; to measure it one needs a high refresh rate screen or the time of each frame |
| Keys used synthetic `CGEventPostToPid` events | The path is not exactly the same as a real keyboard (for example input methods do not go through it), so a passing keyboard test only shows that the line "key to screen" works |
| Left and right Option keys | The keys of `gpui-fast` have only modifiers, a key name and a character, without the "which side of Option" that herdr's patch provides; the settings `Left` and `Right` now behave like `Both` |
| `TERM_PROGRAM` of child processes | The `Core::run` that was moved over still writes `herdr`; whether Dogr should change it to its own name has not been decided (changing it may break the Herdr-specific detection in shells) |
| Running the window again from the `grid` example in the repository | When committing, the screen of the computer was locked (`CGSSessionScreenIsLocked` was true), so neither a window screenshot nor the window list could be obtained. The numbers above come from the same logic run in `/tmp` before the commit; the code in the repository compiles and passes `clippy`, `fmt` and 2 unit tests, and the example window is to be tested after the screen is unlocked |
| Cell height and baseline identical to Ghostty pixel by pixel | I used functions such as `ascender()` of `ttf-parser`, whereas herdr picks by itself in the order hhea, OS/2; for this font they may be the same, but they were not compared |
| Non-macOS branches | The code has a FreeType branch written as in herdr, but it was not run on Linux or Windows |
| Cell size when the user chooses a system font | For now only the fonts we ship can be measured (we can get the file bytes). A system font needs its bytes from the platform, which is not done |
| `gpui-pre-platform` is a required dependency in the `gpui-kit` 0.11.0 package | Even though the default features are turned off, its upstream GPUI platform layer is still compiled (in `Cargo.toml` it is required per target system); whether it ends up in the final program was not checked, but it at least costs build time |

## Reference projects (facts read)

These were obtained on 2026-11-27 by reading source code and documents; nothing was run.

| Project | Fact |
| --- | --- |
| herdr-app (Apache-2.0) | Already a native GPUI desktop app for macOS, Linux and Windows; `src/terminal.rs` is about 5000 lines, `src/vt.rs` about 3000 lines, `src/hc.rs` (the `hc connect` client) about 850 lines, and `src/core_bin.rs` (installing and updating the core) about 550 lines; it is a binary and cannot be used as a dependency library, so files can only be copied with their license notice kept |
| herdr-core (Apache-2.0) | `docs/machines.md`: `hc machine add user@host` uses the system `ssh`, and `hc` can be copied over when it is missing on the remote side; `--via` is a custom connection command (WSL, sandboxes and so on); on Windows a key or an SSH agent is needed, and typing a password interactively is not supported |
| gpui-kit 0.11 (Apache-2.0) | `gpui-fast` is an optional engine; the components include `message`, `bubble`, `markdown`, `questionnaire`, `sidebar`, `dock` and `webview`; the WebView uses WKWebView on macOS, Linux supports only X11, and on Windows the GPUI pop-ups cannot cover web content |
| Local clones | `~/Documents/projects/herdr-app`, `herdr-core` (the owner's fork, a few days older than upstream) and `gpui-kit`; read only, nothing is changed there. herdr-app contains `docs/research/` written by the owner (research on rendering and embedding the web) |

## Repository and build

```text
dogr-desktop/                       # submodule: mithyer/dogr-desktop (private)
  AGENTS.md, CLAUDE.md, README.md   # entirely English
  NOTICE                            # origin and license of copied code, one entry per copied file
  rust-toolchain.toml, Cargo.toml   # one workspace, Rust 1.98.1
  tools/                            # clean-target.sh (cleans build output), test-clean-target.sh (its test), check-english.py and hooks (the English-only check and the post-commit cleanup hook post-commit), compare/ (scripts that compare pixels and resource use with herdr-app)
  crates/dogr-app/                  # the executable `dogr-app`: the three-column UI (`ui.rs`), column width logic (`layout.rs`), machine / space / pane data and selection rules (`model.rs`), the mapping from theme to UI colours (`palette.rs`), texts from the master table (`i18n.rs`; `build.rs` copies `strings.csv`), the live terminal of this computer (`local.rs`), `core_io.rs` (connects a `TerminalView` to an `hc` connection); examples/live.rs is still a single live terminal on its own
  crates/dogr-theme/                # themes: herdr-app's colour code (no UI library dependency), the built-in default theme `dogr`, loading by name or by file; `tests/parity.rs` compares with the results herdr-app works out itself
  vendor/ghostty/                   # submodule: the Ghostty source (shallow clone, pinned to the same commit as herdr-app, MIT); clone this repository with `--recursive`, and building needs Zig 0.16.0
  crates/ghostty-sys/               # bindings to libghostty-vt (copied from herdr-app, built with Zig at build time)
  crates/dogr-term/                 # terminal screen state and drawing (mostly from herdr-app): vt.rs (screen state), links.rs (link detection), keys.rs (key encoding), paint.rs (draws one screen, written by us; the way underline and strikethrough are drawn comes from herdr-app), view.rs (`TerminalView`: mouse, wheel, selection, copy and paste, input method; the behaviour comes from herdr-app and the code is rewritten), input.rs (pure functions for scroll steps, mouse buttons, selection auto-scroll and so on, with unit tests), cell_positions.rs, cell_metrics.rs, sprites.rs, assets (fonts, the default theme JSON), examples/grid.rs (draws one screen of fake data)
  crates/dogr-hc/                   # herdr-core client: hc.rs (the framed `hc connect` connection, copied from herdr-app), scratch.rs (an isolated session for tests, cleaned up on exit, and it also cleans up what a killed process left behind), tests/live.rs (the real shell check, not run by default)
  crates/dogr-remote/               # adding machines, installing hc, the SSH flow
  crates/dogr-platform/             # differences between systems: spawn.rs exists (starts a child process, with no black window on Windows); later the key store, notifications, sleep prevention, opening links
  crates/dogr-kit/                  # reserved for the chat view, nothing may depend on it now
```

- Run the three-column UI (scratch session only): `cargo run -p dogr-app`; optional environment variables are `DOGR_THEME` (a theme name or a file path, default `dogr`), `DOGR_LANG` (the language, for example `zh-Hans`) and `DOGR_STRINGS_CSV` (the path of the master table, read at build time).
- Live terminal checks (scratch session only, the owner's `default` session is not touched): `cargo test -p dogr-hc --test live -- --ignored --nocapture` (no window); `cargo run -p dogr-app --example live` (opens a window). They need `hc` on the PATH and Zig 0.16.0. With the environment variable `DOGR_STATS=1` it prints the frames and the bytes read every second; closing it with "Quit" in the window (Cmd+Q) cleans up the scratch session by itself, and one that was killed is cleaned up at the next start.
- Inputs other than build output (Collie's JS bundle, the pane page, the master table `strings.csv`, the theme files) are generated in the parent repository and read from there at build time; they are not committed to the submodule.
- Files copied from other projects keep their original license header, and `NOTICE` records the source path and the upstream commit.

## Build output and cleanup rules (2026-11-27)

Build output can be recreated at any time (a cold debug build of this workspace takes about 2 minutes), but it is large, and the data disk of this computer is already 89% used (48 GB free). So the rules below were set and written into rule 10 of the submodule's `AGENTS.md`.

### Sizes measured on this machine (2026-11-27)

| Location | Size | Notes |
| --- | --- | --- |
| `target/` of this workspace | 7.1 GB | debug 4.6 GB (of which `deps` 4.0 GB and `incremental` 0.14 GB), `rust-analyzer` 2.0 GB, `ra-jit` 0.6 GB (left by `blaze`, deleted on 2026-11-27) |
| `/tmp/dogr-spike/target` | 7.1 GB | a scratch project used for the verification |
| The owner's other projects | `herdr-app/target` 11 GB, `herdr-dog/core/target` 8.0 GB, `herdr-dog/relay/target` 4.4 GB, `herdr-core/target` 0.7 GB | **Not in the default cleanup scope**; cleaning them needs the owner's consent and `--root` or `--scan` |
| `~/.cargo/registry`, `~/.cargo/git` | 2.0 GB, 0.3 GB | Not managed by the script: since Cargo 1.88 it cleans download caches that have not been used for a long time by itself (official documentation; it was not seen actually cleaning on this machine, so this was not verified) |
| rustup toolchains | 1.94.1 (1.8 GB, default), stable (1.7 GB), 1.95.0 (0.5 GB, installed on 2026-07-13 by the owner), 1.98.1 (0.5 GB, used by this project, installed today), `nightly-2026-10-27` (0.5 GB, installed by me for a `blaze` experiment, deleted) | This project uses only 1.98.1; 1.94.1, stable and 1.95.0 were the owner's and are left alone |

### Rules (rules 8 and 10 of the submodule's `AGENTS.md`)

| Clause | Content | Why |
| --- | --- | --- |
| Only `cargo` | No `blaze`; before a commit run `cargo fmt --check`, `cargo clippy --workspace --all-targets` and `cargo test --workspace` | `blaze` can neither build, run nor test this project (see "blaze investigation") |
| Location of `target/` | Stays in the workspace and is ignored by `.gitignore`; not moved away with `CARGO_TARGET_DIR`, and not shared with a second project | The cleanup script finds its way by "`Cargo.toml` next to `target`"; sharing would let the cleanup of one project hurt another |
| Location of scratch experiments | Always in `/tmp/dogr-<name>/`, never inside the repository and never inside the reference clones | The script finds them by this name and cleans them with a shorter period |
| Extra toolchains | Do not install one "just to try" and leave it; uninstall it with `rustup toolchain uninstall` when done | Each toolchain takes 0.5 to 1.8 GB |
| The only entry point for cleaning | `tools/clean-target.sh`, a dry run by default, and it deletes only with `--apply` | Avoids deleting the wrong folder with a manual `rm -rf` |
| When the automatic cleanup runs | After a commit: `tools/hooks/post-commit` runs `clean-target.sh --apply` in the background, at most once every 12 hours, and it neither slows down nor fails the commit; the result is logged to `clean-target.log` in the git directory (`git rev-parse --git-dir` finds it; in a submodule it is under the parent repository's `.git/modules`; the last 200 lines are kept); a run that happens while a build is in progress does not count, and the next commit tries again. It is enabled by `tools/install-hooks.sh` (which also enables the English-only check) | No timer is used: see "Why there is no timer" below |

### Cleanup rules (`tools/clean-target.sh`)

| Rule | Default | What it does |
| --- | --- | --- |
| Untouched for too long | Workspace 14 days; scratch projects `/tmp/dogr-*` 3 days | The whole `target` is deleted. "Untouched" means that no file inside was changed during that period |
| Too large | A single `target` over 12 GB (`--max-mb 12288`) | Delete in this order until it is small enough: all `incremental` folders, then the `rust-analyzer` folder, then the whole `target` (the last step is taken only when it has not been changed for a day, so what is in use today is never wiped out) |
| A build is running | Any of `cargo`, `rustc` or `clippy-driver` is running | With `--apply` nothing is deleted and it exits quietly (exit code 0, so the hook does not report a failure) |
| Only real cargo directories | All of these hold: the name is `target`, it is not a symbolic link, it contains the `CACHEDIR.TAG` written by cargo itself (whose first line is cargo's fixed signature), and a `Cargo.toml` is next to it | If any one fails it is refused, even if the owner names it with `--root` |
| Scope | Default: this workspace plus `/tmp/dogr-*/`. Others: `--root <workspace folder>`, `--scan <folder>` (looks 4 levels down) | The owner's other projects are touched only when named explicitly |

Usage examples (all under `dogr-desktop/`):

```sh
sh tools/clean-target.sh                       # dry run: only prints what it would do
sh tools/clean-target.sh --apply               # really delete
sh tools/clean-target.sh --scan ~/Documents/projects --stale-days 30   # dry run that also looks at other projects (run --apply only with the owner's consent)
sh tools/test-clean-target.sh                  # tests of the script and the hook
sh tools/install-hooks.sh                      # once after a fresh clone: enables the English-only check and the post-commit cleanup
tail -n 20 "$(git rev-parse --git-dir)/clean-target.log"   # what the hook cleaned most recently
```

### Why there is no timer (tried on 2026-11-27)

| Fact | Content |
| --- | --- |
| What was done | A macOS `launchd` job (every day at 10:30) was written and run once right after installing |
| Result | Failed with exit code 126, and the log said `/bin/sh: .../dogr-desktop/tools/clean-target.sh: Operation not permitted` |
| Cause (confirmed with a temporary job) | macOS 27.0.1 on this machine does not let `/bin/sh` in a background job read `~/Documents` and `~/Desktop`, but `/tmp` and `~/.cache` can be read and written. The repository and `target/` happen to be in `~/Documents` |
| Options | (1) Give `/bin/sh` Full Disk Access (afterwards every background shell script on this computer could read Documents; it has to be clicked in the graphical interface and authenticated); (2) move `target/` to `~/.cache` (against the rule "`target/` stays in the workspace"); (3) drop the timer and use a post-commit hook instead |
| The owner's decision | Option 3. The job was unloaded, the script `clean-target-job.sh` was deleted, and the failed log was deleted |
| Cost of the hook | It does not run at a fixed time of day: cleaning can happen only when the owner commits; with no commit for a long time there is no cleaning, and a clone that never ran `install-hooks.sh` is not cleaned either (then run the script by hand) |

### Verification record (2026-11-27, this machine)

| Check | Result |
| --- | --- |
| `sh tools/test-clean-target.sh` (33 items: a dry run deletes nothing, old is deleted and fresh is kept, three kinds of refusal, the size ladder, used today is not wiped out, the short period of `/tmp/dogr-*`, nothing deleted during a build, `--scan`, wrong arguments; hook, 8 items: cleans the first time, does not clean within the interval, cleans again after the interval, does not clean during a build and does not use up the interval, a cleanup failure does not fail the commit, a run in the background can finish) | All passed (the hook test failed on 1 item the first time it ran, which was a mistake in the test I wrote: the first run had already deleted both folders; it passed after the test was changed) |
| Deliberately breaking the "check `CACHEDIR.TAG`" clause and running the tests again | The matching item failed, which shows that the tests are not decoration (changed back) |
| `shellcheck -s sh tools/*.sh tools/hooks/*` | No warnings |
| The hook running in a real commit (it was triggered for the first time by the commit `build(repo): clean build output from a post-commit hook ...`, at 22:59:40) | The log has one run: the workspace `target` was 12.9 GB, over 12 GB, so `release/incremental` (0K), `debug/incremental` (942 MB) and `rust-analyzer` (2.0 GB) were deleted, freeing 2.9 GB in all (`du`: 13 GB to 10 GB); `/tmp/dogr-spike/target` (7.1 GB) was kept because it was still in use today; the commit was not slowed down and did not fail; the free space on the data disk went from 79 GB to 82 GB. The processes of the owner's `herdr-core` session and `Herdr.app` were the same before and after |
| A dry run on the real folders (default scope) | The workspace at 7.1 GB and `/tmp/dogr-spike` at 7.1 GB were within the periods and within 12 GB, so nothing is deleted; with the limit lowered to 3000 MB the dry run printed the ladder "`incremental` first, then `rust-analyzer`", and both folders keep their whole `target` because they were changed today |
| Not verified | The cleanup script and hook on Windows (they are `sh` now; the `sh` that comes with Git for Windows may run them, but that was not tried, and the differences of `find` and `du` were not checked) |

### Numbers (decided, 2026-11-27; the owner can change them at any time)

| Item | Current default | Notes |
| --- | --- | --- |
| Upper limit of a single `target` | 12 GB | A smaller value saves disk but triggers rebuilds again and again if too small; whether it grows noticeably after libghostty is connected was not measured, so measure again after connecting it and then decide |
| Idle period of the workspace | 14 days | A shorter period saves disk, and a rebuild takes about 2 minutes (longer once libghostty is connected) |
| Period for scratch projects | 3 days | Folders used for verification should be thrown away after use |
| Run interval | After a commit, at most once every 12 hours | In `tools/hooks/post-commit` (`CLEAN_TARGET_HOOK_HOURS` can change it) |
| Whether the owner's other projects are included | Not included | To include them, `--scan <folder>` has to be added to `clean-target.sh` in `tools/hooks/post-commit` (there is no other configuration entry for now, and the rules and this page must be changed together): about 12 GB under `~/Documents/projects` (`herdr-app` 11 GB and `herdr-core` 0.7 GB, which the owner said are read-only reference clones, so only their build output is cleaned and the source is not touched), and about 12 GB under `~/Documents/wiki/herdr-dog` |

## Safety rules when testing (written into the submodule's `AGENTS.md`)

- Do not stop or restart the herdr-core session (`default`) that the owner is using, and do not send keys to it or to Herdr.app; tests use an isolated session, scratch folders and an isolated app home folder.
- The settings page saves its settings to the settings folder (`DOGR_CONFIG_DIR`, by default the place the system prescribes): a test must always point it at a scratch folder so that the owner's real settings are not read or written; also, **without `DOGR_SESSION=scratch` do not choose "My own herdr-core" and then press "Restart now"**, because after the restart it would open the owner's real core; with this variable the session after the restart is still a scratch one (the environment variable is passed on to the new process).
- Do not run herdr-app with no arguments (it opens a second window on the owner's real configuration). Dogr Desktop is safe by default: it opens a scratch core session of its own and cleans it up on exit; only `DOGR_SESSION=default` connects to the owner's real core, and it is not used without the owner's consent.
- `ssh` does not look at `$HOME`, and a scratch session cannot stop it from reading the owner's real `~/.ssh`: testing the addition of an SSH machine needs a scratch `sshd` (a spare port, its own host key, `SetEnv` pointing at a scratch `PATH` / `HOME` / `XDG_*`, a scratch session name), a backup of `known_hosts` and `known_hosts.old` first and a restore after the test, and `hc server stop` with the same scratch variables to stop the other side's session.
- A real coding agent is not started without the owner's consent.

## Next steps

| Step | Content | State |
| --- | --- | --- |
| 1 | Create the private repository, the skeleton, the English `AGENTS.md`, add the submodule, write this page | Done (2026-11-27) |
| 1b | Build output cleanup rules, script, tests, post-commit cleanup hook | Done (a timer was tried and could not be used because of macOS permissions, so a hook was used) |
| 2 | Small verification: move the terminal's cell painting onto `gpui-fast` | Passed (2026-11-27; see "Verification results" for the results and for what was not verified); the example window is to be tested after the screen is unlocked |
| 2b | Move herdr-app's `vt.rs` and `ghostty-sys` (libghostty, needs Zig 0.16.0) in, connect `hc connect`, and run a real shell in an isolated herdr-core session (isolated sessions only, the owner's `default` session in use is not touched) | Done (2026-11-27): the real shell test without a window passed, and the data path in a window passed; the real picture and the keyboard waited for the screen to be unlocked |
| 2c | Measure the frame rate during continuous output and idle CPU | Done (2026-11-27, release build: idle 0.0%, flooding 64 frames a second, CPU about 85%); the comparison with herdr-app is in 2e |
| 2d | Add input: mouse, scrolling, selection and copying, paste, input method composing, command shortcuts | Done (2026-11-27): `TerminalView` (`dogr-term/src/view.rs`) plus the `CoreIo` of `dogr-app`, verified item by item in a real window; the results are in "Verification results" and what was not done is in "What was not verified" |
| 2e | Compare with the release build of herdr-app: pixels of the same screen, idle usage, flooding | Done (2026-11-27): 17 of 20 lines had zero difference, and underline and strikethrough were 1 pixel off; the results are in "Verification results" and the scripts are in `tools/compare/` |
| 2f | Add the underline position and styles (moved over from herdr's algorithm) and compare again | Done (2026-11-27): the 6 new lines have zero difference, and only 43 pixels of grey-level difference remain at the edges of the arcs and the heart; see "Verification results" |
| C | iPad-style three-column UI skeleton (machine column, space column, terminal column, theme switching, texts in twelve languages) | Done (2026-11-27): the skeleton was verified in a real window; the data was sample data and only this computer had a real terminal; see "Skeleton built" and "Verification results" |
| D | Add machines: this computer and SSH, real lists of spaces and panes | Done (2026-11-28): observer, add panel, new space, closing a pane, removing a machine, see "Machines, spaces, panes" and "Verification results"; what was not verified is in "What D did not verify" |
| E | Settings page (theme, language, terminal font size, session choice, settings saved to disk, shortcuts), turning `DOGR_SESSION` into an option in the UI | Done (2026-11-28): see "Settings page" and "Verification results"; what was not verified is in "What E did not verify" |
| F | Renaming and ordering panes and spaces (needs writes to herdr-app's layout document); actions for a machine that "needs login"; splitting a pane further | Replaced by G on 2026-11-28: renaming, ordering and splitting now live in Dogr's own local storage, so herdr-app's layout document is not written. Actions for a machine that "needs login" stay open |
| G | UI restructure after the iOS app: the shared `PopWindow` pop-up, machine area, workspace area, terminal area with split right / split down, git through `hc exec`, Dogr's local storage | Specified (2026-11-28, section "UI restructure, step G"); waiting for the owner's confirmation, no code yet |
| 3 | Small verification: QuickJS runs `core-js` (needed by the chat view; it can run in parallel with version 1 or later) | Not started, waiting for the owner to pick the time |
| 4 | Web embedding verification (`gpui-webview` loads `chat.html`) | Not done for now, at the owner's request |

## blaze investigation (2026-11-27, reading documents plus a trial on this machine; kept as a record, the project has decided not to use it any more)

Conclusion: after switching to the previous release, `blaze check` works, but `blaze build`, `run` and `test` still do not; the newest version (v2) cannot be used at all on this computer.

### Versions

| Version | State | Basis |
| --- | --- | --- |
| `0.20261122.0` (the newest, marked as a release on GitHub, and the official text says "the stable and preview channels both point to it") | Unusable: it needs a toolchain that the project has not published (id `187c11dc...`), and the download was not implemented either | The official documentation; on this machine the error `not there`; `blaze toolchain fetch` was tried on this machine and had no effect; the channel pointers `stable` and `canary` are now both `0.20261122.0`, so "only switching the channel" does not change the version |
| `0.20261027.0` (the previous non-preview version, the old architecture from before the rename) | `blaze check` works, `build`, `run` and `test` do not | Verified on this machine, see below |
| Rescuing the newest version by switching the toolchain from source | Did not succeed: cargo with `nightly-2026-10-27` can build the script that switches the toolchain, but the id produced by the source tree does not match the hard-coded one (the id was hard-coded on 2026-11-17 and `library/` was changed afterwards); going back to that commit, all combinations of 1 to 2 target platforms and several common combinations did not match either, and combinations of 3 or more were not finished | Verified on this machine |

### Results of the old release 0.20261027.0 on this project (verified on this machine)

| Command | Result |
| --- | --- |
| Installation | The official install script with `--version 0.20261027.0` downloads a 123 MB nightly by itself (this connection runs at about 35 KB/s and it took 11.6 minutes); the binary of the previous newest version had been backed up at that time (it was later lost together with `~/.blaze/`) |
| `blaze check` (the empty-window verification project) | Passed, about 65 seconds the first time |
| `blaze check --workspace --all-targets` (the real workspace, with the examples) | Passed, 51 seconds |
| `blaze test -p dogr-term`, `blaze build -p dogr-term --example grid` | Failed: of 16386 functions 16323 were compiled and 63 remained that its code generator does not support yet (`serde_json`, `gpui`, `objc2`, SIMD intrinsics, NEON instructions of `zune_jpeg` and so on); it does not hand them over to `cargo`, so the whole build fails, each taking 250 to 270 seconds |

### A strange problem

- Symptom: on the same empty project `blaze check` passed at first, and after a while everything reported `blaze could not compile the build script of gpui-pre-apple ... a scoped thread panicked` (sometimes `gpui-fast-apple`); changing the directory, removing `target`, removing `rust-toolchain.toml` and restarting the daemon made no difference.
- What was done: moving `~/.cache/ra-jit` (its own cache) away made the check pass again.
- The cause was not found: I can only say that "a dirty cache" is the explanation that fits best; before that I had made the daemon check two projects at the same time, but I did not verify whether that was the cause.

### Not verified

- Whether this old version will add the 63 unsupported items later;
- Whether the newest version can build once its toolchain is complete;
- Whether the same happens on other computers.

What was left on this machine: on 2026-11-27, at the owner's request, `~/.cache/ra-jit` (2.3 GB), `~/Documents/projects/blaze` (a shallow clone of the newest source, 0.4 GB), the workspace's `target/ra-jit` (0.6 GB) and rustup's `nightly-2026-10-27` (0.5 GB) were deleted, about 3.8 GB in all, and `cargo check --workspace --all-targets` still passed afterwards. The owner then asked for `~/.blaze/` and `~/.cargo/bin/blaze` to be deleted, and they were (at that time `~/.blaze/` held only a very small configuration and record file; the old version's own nightly and the backup of the newest binary were already gone before that, and I did not check when they disappeared), so there is no `blaze` on this machine any more. What remains: about 100 more packages in `~/.cargo/registry` (Cargo cleans them by itself).

## Rollback

| What to undo | How |
| --- | --- |
| (`blaze` is no longer used and has been removed from this machine) trying it again later | Run the official install script again, `curl -fsSL https://ix.dev/blaze \| sh`; the backup of the old version no longer exists |
| Turn off the automatic cleanup after commits | `git config --unset core.hooksPath` (this also turns off the English-only check, which is not recommended), or delete `tools/hooks/post-commit` and commit; build output that was already cleaned is rebuilt with `cargo build` |
| Spaces created in the owner's real session with `DOGR_SESSION=default` | Close them with the × on the right of the pane, or `hc kill <address>`; machines that were added are removed with "Remove machine" or `hc machine rm <name>` (the terminals on that machine are not affected) |
| Clear the settings saved by the settings page | Delete the settings folder: on macOS `~/Library/Application Support/dev.dogr.desktop` (it holds only `settings.json`, `settings.json.broken` and the owner's own `themes/`); after deleting it the defaults are back (the `dogr` theme, the system language, 14 points, the scratch session) |
| Clear rustup toolchains that are no longer used | `rustup toolchain uninstall <name>`; 1.94.1, stable and 1.95.0 were the owner's and must not be touched, and 1.98.1 is what this project uses |
| Remove the submodule | In the parent repository run `git submodule deinit -f dogr-desktop`, `git rm -f dogr-desktop`, `rm -rf .git/modules/dogr-desktop`, then commit |
| Delete the private repository | `gh repo delete mithyer/dogr-desktop` (it needs the authorisation to delete a repository, which the owner decides; do not do it on the owner's behalf) |
| Undo the move of this page into this repository (2026-11-28) | Restore `dogr-desktop.md` (the Chinese Wiki.js page) from the Git history of the parent repository `herdogr-v2` (the commit before the one that moved it), put the links back in its `home.md` and `AGENTS.md`, and delete `docs/design.md` here |

## Risks and limits

- Drawing the terminal on `gpui-fast`, connecting a real terminal, ordinary keyboard input, idle CPU and the frame rate of flooding were all verified (see "Verification results"); the mouse, scrolling, selection, copy, paste and composing with a Chinese input method were verified, and so was the settings page; the side-by-side comparison with herdr-app was also done (2e, 2f); but nothing was verified on a Retina screen or on other systems; clicking links, scroll bars, a context menu and other input methods are not done yet.
- `vendor/ghostty` is a nested submodule: cloning this repository without `--recursive` lacks it and `ghostty-sys` will not build; building needs Zig 0.16.0.
- The moved `vt.rs` (about 3000 lines) and `hc.rs` (about 850 lines) have to be aligned with herdr-app upstream by hand; every change of ours is marked `DOGR:`, so look at those first when comparing.
- The cleanup script deletes files: it is guarded by the four checks of "only real cargo directories", a dry run by default, and doing nothing during a build, but what it deletes is the owner's disk, so the numbers are fixed only after the owner confirms them. The script is `sh`, so Windows needs another one.
- The idle test looks at "whether a file was changed", not at "whether it was read": a `target` that is only run and never rebuilt is also deleted after the period, and the cost is only one rebuild.
- The data source of features such as worktree cards and sorting was not checked and may need Collie, in which case they move to the second phase.
- On Windows there is no password login, only keys or an SSH agent (a limit that comes from herdr-core).
- Code copied from herdr-app has to follow upstream by hand for a long time.
- The machine list refreshes by polling every 3 seconds (machines being added or removed raise no event): a machine added somewhere else shows up at most 3 seconds late.
- A newly created space carries only labels and is not written into herdr-app's layout document: its order and name in herdr-app are decided by the label rules and may differ from what the owner arranged by hand in herdr-app.
