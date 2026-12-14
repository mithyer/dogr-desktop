# Adopting the whole dogr-shell command surface in the desktop

Written 2026-12-10, for whoever does the work in `dogr-desktop/`. Checked against `dogr-desktop` `main` at `4c09154` and
`dogr-shell` `main` at `785b020`. **Status: done the same day (phases 0 to 9, status table in section 7.1); the text below is the plan as it was written, and where the work differs the table says so.** The library's design is
`dogr-shell/docs/design.md` (decisions are quoted as D-numbers); the earlier move onto the library (herdr-core only) is
`docs/dogr-shell-integration.md`, and the backend choice at machine creation is "Backend choice when a machine is created
(M5)" in `docs/design.md`. Rule 11 of `AGENTS.md` applies: when a phase lands, update `docs/design.md` in the same series.

## 1. Goal

The window runs on the library's types since M2e, but it still talks to the two backends through two different paths. The
owner's wish (2026-12-10) is to use the latest `dgrs` surface for **all** operations, and to take the "is a newer core
available" reminder from the library's tested versions (`dogr_shell::tested`).

"The `dgrs` surface" means the library that `dgrs` is built on, **not** the `dgrs` program. The window never starts `dgrs`. (Since 2026-12-11 the app's own program also answers as `dgrs` when it is started through a link of that name, so people and agents in a terminal can use it; see `design.md`, "The `dgrs` command ships inside the app". That does not change how the window talks to a backend.)

| Way to use it | What it is | Verdict |
|---|---|---|
| A. Call the library traits (`Live`, `Terminals`) in process | One object per connection, `Arc<dyn Terminals>`; every command of `dgrs` is a method of it | **Chosen.** One code path for both backends; `dgrs` and the window run the same calls, so a problem seen in the window can be repeated with `dgrs` on the same session |
| B. Start `dgrs` for each operation and read its JSON | One process per call | Rejected. A terminal stream at keyboard speed, a long-lived watch and the pool of connections do not fit one process per call; each call would also pay a start-up and a new connection |

What stays outside the library on purpose (it is not an operation on a backend):

| Desktop part | Why it stays |
|---|---|
| `dogr_hc::link` (starts `hc connect`), `core_bin`, `install`, `update` (`hc update`), `scratch` | Starting, finding, installing and updating herdr-core are process management of this computer. The library never starts a core (D25 for Rex, D51 for the finding of one) |
| `workspace.json` (Dogr's own names, order and splits), themes, notifications, the GPUI views, `dogr-term` drawing | Product state and drawing; no backend owns them |
| The list of Rex servers (`rex_hosts.rs`, format 3) | It is the list of **servers** Dogr connects to. Do not confuse it with the machine list inside one server (`Terminals::machines`, Rex `hosts.list`) |

## 2. What the library gives now

| Piece | What the desktop can rely on |
|---|---|
| `Live` (`src/live.rs`) | `kind`, `route`, `watch(epoch)`, `start(&StartOptions)`, `attach(&Terminal, Size, &AttachOptions)`, `stop`, `close`. Implemented by `HerdrLive` and `RexLive` |
| `Terminals: Live` (`src/commands/mod.rs:81`) | `info`, `supports(CommandName)`, `terminal(text)`, `list`, `get`, `run`, `kill`, `rm`, `label`, `keep`, `send`, `keys`, `interrupt`, `read`, `wait`, `layout`, `machines`, `machine_add`, `machine_rm`, `machine_connect`, `machine_rename`, `exec`, `read_file`, `document`, `document_set`, `edit_file`, `write_file`, `put`, and `execute(&Command)` for a whole request. Object safe (`Box<dyn Terminals>` is what `dgrs` holds) |
| `Terminal` | `Terminal::Herdr(PaneId)` or `Terminal::Rex{session, block}`; one address type for both |
| `StreamItem` (`src/stream.rs:74`) | `Restore` (Rex only, first and at most once), `Output`, `Resize`, `Theme`, `InputFailed`, `Exited`, `Ended`. One item type for both backends |
| `ErrorKind`, `ActionRequired` | `ErrorKind`: `Closed`, `Timeout`, `Unsupported`, `NotFound`, `Conflict`, `Protocol`, `LimitExceeded`, `OutcomeUnknown`, `Transport`, `Cancelled`. `ActionRequired` (what a person must do about a machine failure; `non_exhaustive`, so keep a catch-all arm): `NameTaken`, `AlreadyAdded`, `BackendMissing`, `Incompatible`, `InvalidInput`, `FileExists`, `LoginNeeded`, `AuthFailed`, `HostKey`, `Unreachable`, `Other(text)` |
| `tested` (`src/tested.rs`) | `tested_for(kind)`, `TESTED`, `relation(running, tested)`, `Tested::relation_to(&BackendInfo)`. The highest version each backend was tested with: herdr-core `0.1.23` (generation 1), Rex `1.0.1` (revision 31) |
| `herdr::endpoint`, `rex::local` (D51) | Finding a core by session name and finding the local Rex server's socket, without starting anything |

## 3. Where the desktop stands (verified 2026-12-10)

Two parallel paths, joined only in the window's merged world.

| Concern | herdr-core path today | Rex path today |
|---|---|---|
| Connection | `session.rs` `Backend{connection: herdr::Connection, feed, first, documents, versions}`, built by `dogr_hc::link::connect` | `rex_link.rs` `Linked{live: Arc<RexLive>, watch, facts}` |
| World updates | `dogr_hc::feed::Feed` (world plus documents) | `watch` from `RexLive`, merged by `rex_world.rs` |
| Attach | `ui.rs` (about line 1066): `connection.attach(...)`, then `Through::Core(connection, pane, remote)` | `ui/rex_area.rs:322`: `Through::Rex(restore)` |
| Terminal I/O object | `core_io.rs` `CoreIo` (has `put_file`) | `rex_io.rs` `RexIo` (claims the size, no uploader) |
| Start a terminal | `TerminalAdmin::run` (`ui.rs:1317`, `ui/float_area.rs:561`), labels from `dogr_hc::feed` | `RexIo::start_terminal`, `RexLive::split_block` |
| End a terminal | `connection.kill` (`ui.rs:1357`, `ui/float_area.rs:1242`) | `RexLive::close_block` |
| Layout | A document `compare_set` (`store/layout.rs:188`, trait `Documents`) | `rex_layout.rs`, `ui/rex_edit_area.rs` (`split_block`, `resize_split`, `swap_blocks`) |
| Facts from the machine (git, agents, worktrees, folders) | `dogr_hc::exec` -> `MachineExec`, used by `git.rs`, `agents.rs`, `worktree.rs`, `folder.rs` | None (Rex cannot run a program beside its terminals) |
| Machines | `dogr_hc::machines` -> `MachineAdmin` (`add_machine`, `remove_machine`, `connect_machine`) | `rex_hosts.rs` and the add panel keep the server list; `hosts.put` is not used |
| Pasted files | `core_io::put_file` -> `FileTransfer` (60 s) | Not offered |
| Version | `compat.rs` (`core_min`, `semver`), `update.rs` (`core_recommended`, `parts`, `is_older`), `session.rs` (`CoreVersions`, `plan`, `version_of`) | None |
| Which backend is it | `crate::rex_hosts::is_rex(&machine)` in several places | the same test |

The last row is the one to remove most carefully: the UI decides what to offer from the backend's name in several places.
Collie's rule (parent `AGENTS.md`) is the right one here too: **decide from what the connection can do, never from its
kind.** The library answers that with `Terminals::supports(CommandName)` and `BackendInfo::supports(Capability)`.

## 4. Target shape

```text
                 +-------------------------------------+
   GPUI views -> |  one handle per connection          |
   store, notes  |  Arc<dyn Terminals>  (= Live too)   |
                 +--------+----------------+-----------+
                          |                |
                    HerdrLive          RexLive
                  (hc connect child)  (socket, or ssh forward)
```

| Rule | Meaning |
|---|---|
| One handle | The window holds `Arc<dyn Terminals>` per connection and calls only its methods for anything that reaches a backend. `herdr::Connection` and `RexConnection` are held only by the code that builds the handle, and by the link code that restarts it |
| One terminal address | Panes are `Terminal` values; no `Through`, no `is_rex` branch in the views |
| One I/O object | `CoreIo` and `RexIo` become one `AttachedIo` over `AttachmentHandle`; what differs (a file upload) is a field that is `Some` only when `supports(CommandName::Put)` |
| One first-item rule | The screen state starts from `StreamItem::Restore` when the first item is one, else blank. That is decided from the stream, never from the backend kind |
| Capability-driven UI | A button or a menu entry exists when `supports(...)` says so. A missing feature is explained with the backend's reason, not hidden by a name check |
| Errors | Map `ErrorKind` to the text keys once, in one function; views never print a library error string |

## 5. Operation by operation

| Operation | Today | Target call | herdr-core | Rex | UI rule |
|---|---|---|---|---|---|
| Watch the world | `Feed` / `RexLive` watch | `Live::watch(epoch)` | yes | yes | one watch per connection; epoch rises per restart of the watch |
| Start a terminal | `TerminalAdmin::run`, `start_terminal` | `Live::start(&StartOptions)` | program, folder, labels, keep, size | **its own shell only**: a program, folder, labels or keep give `Unsupported` | Offer "run a program" and "choose a folder" only when the backend can honor them. The nearest capability is `Capability::TerminalAdmin`; confirm in phase 3 what Rex reports for it. If it reports it, the library needs a finer one (section 8). Never decide by kind |
| Attach | `connection.attach` / Rex attach | `Live::attach(&Terminal, Size, &AttachOptions)` | replays output | snapshot first, then changes | see the first-item rule |
| End a terminal | `kill` / `close_block` | `Terminals::kill` | ends the program | closes the block; the session stays, empty (`rm` removes it, and refuses a session that still holds terminals) | One "close" gesture; the backend decides what happens to the empty session |
| Name a terminal (labels) | `terminal.label` | `Terminals::label` | yes | **no** | Dogr's own names stay in `workspace.json` for Rex (they already do) |
| Keep a lost program | `terminal.keep` | `Terminals::keep` | yes | **no** | Hide the option when `supports(Keep)` is false |
| Interrupt | keys | `Terminals::interrupt` | yes | **no** (send the key bytes through the attachment) | |
| Send text / keys, read, wait | not used by the window | `send`, `keys`, `read`, `wait` | yes | yes | Available for features that want them (agent help, scripted checks) |
| Layout edit | document write / Rex calls | `Terminals::layout(&LayoutAction)` for Rex; `document` / `document_set` for herdr-core | `layout` is **not** supported (D29: the layout is a document the client writes) | server-owned layout: `Split`, `Move`, `Swap`, `Resize`, `NewWindow` | One `LayoutEditor` in the app picks by `supports(Layout)` or `supports(DocGet)`; the views call it |
| Documents | `Documents::compare_set` | `Terminals::document`, `document_set` | yes (compare-and-set) | **no** (D34) | A backend with no documents keeps Dogr's layout in `workspace.json` only |
| Run a program beside terminals (git, agents, worktrees, folder check, home folder) | `dogr_hc::exec` | `Terminals::exec` | yes | **no** (D38) | The whole git line, agent check, worktree and folder pages are gated by `supports(Exec)`. A Rex machine shows plain cards, as today |
| Read / write / edit a file on a machine | not used | `read_file`, `write_file`, `edit_file` | yes | **no** (D34, D41, D42) | Not needed by the window yet |
| Put a pasted file beside a terminal | `core_io::put_file` | `Terminals::put` | yes (60 s limit stays the caller's) | **no** (D40) | The paste handler takes the uploader from `supports(Put)` |
| List machines | world machines | `Terminals::machines` | yes | its address book (`hosts.list`, D35) | Same list view |
| Add a machine | `dogr_hc::machines::add_machine` | `Terminals::machine_add(&MachineAdd)` (both backends' fields in one request; each refuses the other's) | needs an ssh target or a via machine (one of the two); answers after the dial, so allow 90 s | needs at least one endpoint; stores the address only | The add panel builds one `MachineAdd`; the field set shown follows `supports(MachineAdd)` and the backend |
| Remove a machine | `remove_machine` | `machine_rm` | yes | yes (not the server's own machine) | |
| Dial again | `connect_machine` | `machine_connect` | yes | **no** (D36); the client dials | Hide "Connect now" when unsupported |
| Rename a machine | A local alias only (`store.set_machine_alias`, `ui.rs:1438`); the backend is not told | `machine_rename` | yes | yes | Keep the alias; offer "rename on the machine" as a separate choice only when the owner wants the name shared |
| Compatibility and versions | `compat::check`, `update`, `session.rs` | `Terminals::info`, `supports`, `tested` | see section 6 | see section 6 | |

## 6. Version handling: use `dogr_shell::tested`

### 6.1 Three version numbers today

| Number | Where | Used for | Replaced by `tested`? |
|---|---|---|---|
| Oldest core the app works with | `crates/dogr-hc/distribution/core-version`, `compat::core_min()` | Refuses a core that is too old (`Mismatch::TooOld`) | No: the library never refuses by version. The gate stays in the desktop (see 6.3) |
| Recommended core | `crates/dogr-hc/distribution/core-recommended` (`0.1.23`), `update::core_recommended()` | The target of the automatic `hc update` at start, and the "update available" text | **Yes, this is what the reminder should read from the library** |
| Highest tested version | `dogr_shell::tested::TESTED` (herdr-core `0.1.23`, Rex `1.0.1`) | Nothing in the desktop yet | It is the new source |

Two duplicate copies of the same version parser also exist: `update.rs` (`parts`, `is_older`) and `compat.rs` (`semver`). The
library's `tested::relation` replaces both comparisons.

### 6.2 The API the desktop calls

```rust
use dogr_shell::tested::{tested_for, Relation};

/// What the version of a connected backend means for a reminder.
enum Reminder {
    /// Nothing to say: same as tested, newer than tested, or no readable version.
    None,
    /// The backend is older than the highest tested version; offer the newer one.
    Older { running: String, tested: &'static str },
}

/// Reads the connection's own report and compares it with the highest tested version.
fn reminder_for(terminals: &dyn Terminals) -> Reminder {
    // `info()` is the backend's own report from the handshake (kind, version, generation or revision, capabilities).
    let info = terminals.info();
    match tested_for(info.kind) {
        Some(tested) if tested.relation_to(&info) == Relation::Older => Reminder::Older {
            running: info.version.clone(),
            tested: tested.version,
        },
        // Same, Newer (untried, not a reason to ask for an update) and Unknown (no number) never remind.
        _ => Reminder::None,
    }
}
```

| Rule | Reason |
|---|---|
| Remind only on `Relation::Older` | `Newer` means "newer than anything tried": it may work, so asking to update would send people backwards. `Unknown` means the version text has no number |
| Compare three numbers only; a prefix (`hc `, `v`) and a suffix (`-rc1`) are ignored | The library's rule; it matches what `update::parts` did for these inputs |
| Never refuse a backend because of the relation | The library's own rule (`src/tested.rs` header, D50). Whether it can be used is decided by the handshake: protocol generation or revision and the method list |
| The text is a localisation key with the two versions as arguments | Rule 5 of `AGENTS.md` |

### 6.3 What to do with the three files (decided: option A, owner, 2026-12-10)

**Decision:** option A. The recommended core version has one source, `dogr_shell::tested::TESTED`; `distribution/core-recommended` is deleted in phase 7. Options B and C stay below as the record of what was weighed.

| Option | What changes | Advantages | Disadvantages |
|---|---|---|---|
| **A. One source: delete `core-recommended`, read `tested_for(Herdr).version`** (recommended) | `update::core_recommended()` returns `tested_for(BackendKind::Herdr)`'s version. `tools/check-core-update.py` moves its edit from the file to `dogr-shell/src/tested.rs` (plus a library commit and a pointer update). `core-version` stays as the oldest accepted | No second number to forget; the reminder and the auto-update agree by construction; Rex and herdr-core are handled by one rule; matches the owner's wish ("the highest tested version") | A new core version now needs a commit in the public library first, so the desktop cannot move its recommendation alone; the update tool's edit target changes |
| B. Keep `core-recommended`, add a test that it equals `tested_for(Herdr).version` | One new test; no tool change | Smallest change; the desktop keeps control of its auto-update target | Two places stay; the reminder for Rex still needs `tested`; the test only catches a mismatch after the fact |
| C. Keep everything and add the reminder from `tested` | New code only | Nothing existing is touched | The reminder and the auto-update can disagree for as long as the files differ; the opposite of what the owner asked |

Two behaviours differ between the old parser and the library's, and each needs one test in the desktop:

| Input | Old (`update::is_older`, `compat::semver`) | `tested::relation` | What to do |
|---|---|---|---|
| A version text with no number | Counts as `0.0.0`, so "older than anything" | `Unknown` | For the **gate** (`TooOld`) keep refusing a core that reports no version at all: treat a missing `version` as too old, in `compat::check`, before calling `relation`. For the **reminder** never remind |
| `0.1.23-rc1` against `0.1.23` | Equal (suffix dropped) | `Same` | No change |

The gate itself (`core-version`, `compat::check`, and its `USES` method list) should move to what the library reports once
the window holds a handle: `terminals.supports(...)` for each method the window calls, and `info().generation` against
`GENERATION`. That is phase 7; until then `compat.rs` keeps its own check and only its `semver` is replaced.

### 6.4 Where the reminder shows

| Place | Content |
|---|---|
| Settings, the herdr-core section (exists: `ui/core_update_area.rs`) | Current version, highest tested version, the existing "Update now" (herdr-core only: `hc update` is Dogr's to run) |
| A machine card or the connection's row | A quiet mark when `Reminder::Older`; the text names both versions |
| Rex | The same reminder text, **no update button**: Dogr never installs or starts Rex (D25). The text says to update the server where it runs |
| Timing | Evaluate once per connection when the handshake finishes (and after an update), not on every frame. `info()` is a read of what the handshake stored |

## 7. Phases

Each phase is a series of small commits that compile and pass the checks of rule 8 of `AGENTS.md`. Nothing here changes what
the person sees except where the table says so.

| Phase | Content | Files (main ones) | Visible change |
|---|---|---|---|
| 0. Baseline | Measure the flood of output and the process memory on a scratch session from the current `main`, so that phase 2 can be compared (the way M2e did, `docs/design.md`, "The window runs on the library") | none | none |
| 1. One handle | Add `backend.rs` in `dogr-app`: `Handle{terminals: Arc<dyn Terminals>}`, built for herdr-core with `HerdrLive::new(connection, id, route, wait)` and for Rex with the existing `RexLive`. Keep the `Connection` for the link only. Check whether `Connection` is a cheap handle (the window already clones it) before `HerdrLive::new` takes ownership | `session.rs`, `rex_link.rs`, new `backend.rs` | none |
| 2. One attach and one I/O object | `Live::attach` everywhere; remove `Through`; merge `CoreIo` and `RexIo` into `AttachedIo`; build the screen from the first stream item | `ui.rs`, `ui/rex_area.rs`, `core_io.rs`, `rex_io.rs`, `pump.rs` | none; compare speed with phase 0 |
| 3. Start and end through the handle | `Live::start` and `Terminals::kill` replace `TerminalAdmin::run`, `connection.kill`, `RexIo::start_terminal`; one place builds `StartOptions` from `session::run_options`; floats use the same call | `ui.rs`, `ui/float_area.rs`, `session.rs`, `rex_io.rs` | A start that Rex cannot honor now fails with a library reason instead of an earlier name check |
| 4. Facts through `exec` | `dogr_hc::{git, agents, worktree, folder}` take `&dyn Terminals` and call `Terminals::exec`; `dogr_hc::exec` shrinks to a thin adapter (see 7.1). Gate the pages by `supports(CommandName::Exec)` | `dogr-hc/src/{exec,git,agents,worktree,folder}.rs`, `ui/spaces_area.rs`, `ui/new_area.rs`, `ui/folder_area.rs` | none on herdr-core; on Rex the same gating, now from one rule |
| 5. Layout and documents | One `LayoutEditor` in the app: herdr-core writes the layout document through `document_set`, Rex goes through `layout(&LayoutAction)`; replace `RexLive::{split_block, resize_split, swap_blocks, move_block}` and `store/layout.rs`'s direct `compare_set` | `store/layout.rs`, `rex_layout.rs`, `ui/rex_edit_area.rs`, `split.rs` | none |
| 6. Machines and files | The add panel builds one `MachineAdd`; remove and connect call the handle; the paste uploader comes from `supports(Put)`. `dogr_hc::machines` keeps only the pure parts (`parse_ssh_config`, `SshHost`) | `add_panel.rs`, `dogr-hc/src/machines.rs`, `core_io.rs` | "Connect now" is hidden where `supports(MachineConnect)` is false (Rex) |
| 7. Versions | Section 6: `tested` for the reminder, option A or B for the files, the gate moves to `supports` plus the generation, `update::is_older` and `compat::semver` removed | `session.rs`, `dogr-hc/src/{update,compat}.rs`, `ui/core_update_area.rs`, `tools/check-core-update.py` | A reminder for an older Rex server; otherwise none |
| 8. Remove the name checks | Replace every `is_rex(...)` in the views with a `supports(...)` or a layout-editor question; keep it only in `workspace.json` migration code | `rex_hosts.rs`, `ui/*.rs`, `model.rs` | none |
| 9. Tests and documents | Move the tests that check a library behavior to the library; keep the desktop's own. Update `docs/design.md`, this page's status, and `dogr-shell/README.md` if the library gained anything | | none |

### 7.1 Progress (kept current; owner's go-ahead of 2026-12-10, nothing is pushed)

| Phase | State | Commit | Notes |
|---|---|---|---|
| 0. Baseline | Done | `024c1c9` (measured on this commit) | The flood numbers are the reference for phase 2 |
| 1. One handle | Done | `9694fba` | `backend.rs`: `Handle = Arc<dyn Terminals>`, one per connection id. `Feed` is **kept** for the core's world and documents: `Live::watch` carries no named documents (section 8, last row). `DogrApp.connection` stays for documents, machines and `exec` until phases 4 to 6 |
| 2. One attach and one I/O object | Done | `77589cf` | `attached_io.rs` replaces `core_io.rs` and the attach half of `rex_io.rs`. Checked live: `forward_cost` CPU is the same as the baseline (poll and forward about 0.76 s, block 1.2 s) and `put_file` passes |
| 3. Start and end through the handle | Done | see the git log (`refactor(app): start and end terminals through the connection's handle`) | The library gained `StartOptions::env` and `Live::start_support()` (D52 of `dogr-shell/docs/design.md`), which closed the last row of section 8 for starts. `session::start_options` is the one place that builds the options; `backend::pane_of` turns the returned `Terminal` into the window's pane. A folder found for convenience (the pane's or the space's) goes through `DogrApp::default_folder`, so a backend without folders starts its shell where it starts it; a program or a folder the person asked for is always sent, so a refusal comes with the backend's words |
| 4. Facts through `exec` | Done | see the git log (`refactor(hc): ask machines through the library handle`) | `dogr_hc::{git, agents, worktree, folder}` take `&dyn Terminals`; `dogr_hc::exec` is **kept as a 90-line adapter** instead of being deleted (decision: one place builds the `ExecJob` and names the answer, instead of five copies): `exec::exec(terminals, machine, argv, cwd, timeout)`, `exec::can_exec(terminals)` (= `supports(CommandName::Exec)`), `ExecResult = ExecOutcome` (text streams, no `stdout_text()`). `DogrApp::exec_handle(machine)` is the one question the views ask: git line, agent check, work tree page, folder check and the quick-tool probe now go through it, so the four `is_rex` checks that stood for "cannot run a program" are gone (`refresh_git`, `ensure_agents`, `can_change_folder`, and the connection checks). The `is_rex` checks that stand for "has no menu / no document" (`open_new_space`, the card's plus, `leaving`) stay for phases 5 and 8. Live: `cargo test -p dogr-hc --test live -- --ignored --test-threads=1` passes (7 tests, the owner's processes unchanged) |
| 5. Layout and documents | Done | see the git log (`refactor(app): arrange terminals and keep documents through the handle`) | `store/layout.rs` `Job::save(&dyn Terminals)` reads and writes the shared layout document with `Terminals::document` / `document_set` (`ui/layout_sync_area.rs` finds the handle of the owner machine; no handle, no write, the outbox stays). `rex_io.rs` became `layout_io.rs` and sends `LayoutAction::{Split, NewWindow, Resize, Swap}` through `Terminals::layout`, so no `RexLive` method and no `Arc<RexLive>` is held by the views any more (`rex_terminal`, `rex_live`, `rex_session_of` are gone; `rex_edit_area` asks `layout_terminal(key)` = `handles.terminal(...)` filtered by `layout_io::can_edit` = `supports(CommandName::Layout)`). **Not done on purpose:** the "one `LayoutEditor` picks by capability" idea. The two editing models differ in kind (herdr-core: the window owns the tree and writes it; Rex: the server owns it and the window predicts it with a `Hold`), so the views still pick the model by `MachineView::is_rex`; that name check is phase 8's, where it becomes `can_edit`. Live: `cargo test -p dogr-app --test rex_live -- --ignored --test-threads=1` passes against the scratch Rex 1.0.1 (split, resize 70 %, swap, three panes, new window, refused swap), and `dogr-hc` live still passes |
| 6. Machines and files | Done | see the git log (`refactor(app): add, forget and dial machines through the handle`) | `dogr_hc::machines::add_machine(&dyn Terminals, &AddRequest)` is a three-line adapter over `Terminals::machine_add` (it keeps `AddRequest::to_shell` and the `AddError` words, which are the pure parts); `remove_machine` and `connect_machine` are deleted and the window calls `Terminals::machine_rm` / `machine_connect` on `handles.of_machine(..)` (`ui.rs` `remove_machine`, `ui/groups_area.rs` `reconnect_machine`). `AddPanel` holds a `Handle` instead of a `Connection`. The paste uploader was already `supports(CommandName::Put)`-gated since phase 2. `self.connection` stays for `set_labels` (herdr-core only; no library call yet). A machine id is passed as the native id text, which the core's list finds by id first. Live: `cargo test -p dogr-hc --test live -- --ignored --test-threads=1` 7 passed (add through `sh -c`, name taken, unreachable target, remove) |
| 7. Versions | Done | see the git log (`refactor(hc): take versions from the library's tested table`) | **One source:** `update::core_recommended()` returns `tested_for(BackendKind::Herdr)`'s version and `distribution/core-recommended` is deleted (option A); `distribution/core-version` stays as the oldest accepted core. `update::is_older` stays as a thin wrapper over `tested::relation`, with one rule of its own: a text with no number counts as the oldest, so a core that cannot say what it is still gets the update (tests `versions_compare_by_their_three_numbers`); `compat::semver` and `update::parts` are gone, so `tested::relation` is the only version parser. **The gate** (`compat::check`) now takes the connection's `BackendInfo` (`connection.info()`), not the raw hello: generation against `GENERATION`, version against `core_min()` (an unreadable version is `TooOld`, test `a_core_with_no_readable_version_is_too_old`), and the abilities `compat::NEEDS` = `TerminalAttach`, `TerminalAdmin`, `Documents`, `AgentStatus` through `info.supports(..)`. Deviation from section 6.3, on purpose: it asks `Capability` and not `Terminals::supports(CommandName)`, because the gate runs before the first world exists and the handle is built from it; `Connection::info()` derives the same abilities from the same methods. The old list also named `terminal.list`, `kill`, `label`, `keep` and `doc.set`; they are no longer listed one by one (generation 1 and the oldest version stand for them), and `Mismatch::Missing` carries the ability names (`Documents`) instead of method names. **The reminder:** `version_note.rs` (`reminder_for(&BackendInfo)`, `notes_for(..)`, plain data) reminds only on `Relation::Older`; the settings page's herdr-core section shows one quiet line for every open Rex server that is older than the tested Rex (`desktop.settings.server.older`, 12 languages, no button: Dogr never installs Rex) from `DogrApp::older_servers` (`ui/rex_area.rs`), read from `Terminals::info()` of the handle, so it costs nothing per frame. **No mark on the machine card:** the server's line in the settings is the connection's row of section 6.4; a card mark would touch the card's drawing for a note that matters once. `tools/check-core-update.py` reads and moves the herdr-core entry of `dogr-shell/src/tested.rs` (`read_recommended`, `with_recommended`, 3 new tests, 24 in all) and its `--apply` now prints the library commit and the new pointer as the follow-up. Live: `cargo test -p dogr-hc --test live --test link_live -- --ignored --test-threads=1` passes (9 tests, the owner's processes unchanged) |
| 8. Remove the name checks | Done | see the git log (`refactor(app): ask the connection what it offers, not its name`) | `MachineView::is_rex` and `DogrApp::is_rex_machine` are gone; no view reads `rex_hosts::is_rex` any more. **Three questions replace the name**, each asked of the open connection through the `Handles` registry (`backend.rs`): (1) `Handles::arranges(&machine_id)` = `supports(CommandName::Layout)`: the backend owns the windows. It replaces the checks in `settle_splits` (draw the server's tree), `split_focused`, `finish_swap`, `rex_divider_moved` (via `DogrApp::backend_arranges(key)`), the card plus (a new window instead of the menu) and `close_space` (a hollow card is kept only where the window owns the layout). (2) `Handles::start_support(&machine_id)` = `Live::start_support().folder`: `open_new_space` starts a terminal at once when the connection applies no folder, and opens the folder page when it does or when no connection is open (the same as before for a core that is not connected). (3) The words: `backend::kind_of(&machine_id) -> BackendKind`, told by the connection's id, for `MachineView::mux_name` and the sentence that says who forgets a machine. It is the one place that still reads `rex_hosts::is_rex`, on purpose: a card is drawn before its connection opens and after it is lost, when no handle exists to ask. **"This computer"** is no longer "a host that is not Rex" but "the host of the window's own core connection" (`identity::connection_id()`), so `MachineView::is_this_computer` and `groups::is_away` need no Rex test. **Kept on purpose:** `rex_hosts::host_of` in `ui/rex_area.rs` (try again, remove and the terminals of a server): these act on the window's own list of Rex servers, a record the window keeps and dials itself (D36), not on a capability of a backend; and the add panel's "herdr-core / Rex server" choice, which is what the person adds. Tests: `backend::tests[a_machine_belongs_to_the_backend_of_its_connection]`, `world_view::tests` (this computer is told by its connection), and two live asserts: `tests/rex_live.rs` (a Rex handle arranges, applies no folder, is Rex) and `tests/put_file.rs` (a herdr-core handle arranges nothing, applies a folder, is herdr-core). Live: `cargo test -p dogr-app --test rex_live -- --ignored --test-threads=1` (2 passed, scratch Rex 1.0.1) and `--test put_file -- --ignored` pass, the owner's processes unchanged. **Not checked:** the window itself (no screenshot was taken; the changed screens are the card plus, the header plus, the split and swap buttons and the forget sentence of a Rex machine, all driven by the same questions the live tests ask of the handle). |
| 9. Tests and documents | Done | see the git log (`docs(repo): record the adoption of the command surface`) | **Tests:** the tests that checked a library behavior had already moved to the library in M2e (`crates/dogr-hc/tests/live.rs` says so in its header); what is left in `dogr-hc` and `dogr-app` checks the desktop's own words, keys, rules and wiring (for example `compat::tests`, `update::tests`, `machines::tests`, `pump::tests`, `backend::tests`), so nothing more moved. **Documents:** `docs/design.md` has a new section "The window asks the library" and its stale lines were corrected; `AGENTS.md` lists `backend.rs`, `attached_io.rs`, `layout_io.rs` and `version_note.rs`; `dogr-shell/README.md` needed no change (it describes `Live` and the layout calls, and the library's own `docs/design.md` D52 records `StartSupport`). **Checks:** `cargo fmt --check`, `cargo clippy --workspace --all-targets` (no warning), `cargo test --workspace` (844 passed), `git diff --check` and `tools/check-english.py --worktree` pass. |

Order matters in two places. Phase 2 must come before 3 (the start call hands back a `Terminal` that phase 2's attach takes).
Phase 4 must not start before phase 1 (the facts need the handle). Phases 5 and 6 are independent of each other.

## 8. Limits to accept, or to ask the library for

| Gap | Cause | Consequence for the desktop | Library request if wanted |
|---|---|---|---|
| A Rex machine has no git facts, agent check, worktrees or folder change | Rex runs programs only inside its terminals (D38) | Cards of a Rex machine stay plain | A Rex-side exec would have to exist in Rex first; do not emulate it with a hidden terminal |
| Rex has no documents | D34 | Dogr's names, order and splits stay in `workspace.json`, keyed by Rex ids | None |
| Rex terminals start as the server's shell only | `Live::start` refuses `argv`, `cwd`, labels and `keep` | "Run a program here" is not offered on Rex | None |
| herdr-core has no layout edit call | D29: the layout is a document | Dogr keeps writing the layout document itself | None |
| One Rex session per started terminal | `Live::stop` ends a whole session | Only terminals that `Live::start` made in a session of their own are stopped by `stop`; use `kill` for a block in a shared session | None |
| ~~No capability says "can start a program or choose a folder"~~ (closed 2026-12-10) | `Live::start_support()` answers which `StartOptions` fields a backend applies (D52), without a call | `session::start_options` leaves out the defaults a backend does not apply; the views can hide an option before the call (phase 8 moves them from the name check to this answer) | None |
| `Live::watch` and the old `Feed` carry documents differently | The desktop's `feed.rs` also carries the documents snapshot | Confirm in phase 1 that the library's watch carries the named documents the window needs; if not, keep `Feed` for them and note it here | Maybe a documents stream on `Live` |

## 9. Checks and safety

All of rule "Safety when testing" in `AGENTS.md` applies. The points that matter most for this work:

- Run every check against an isolated session: `dogr_hc::scratch::IsolatedSession` for herdr-core, a scratch Rex server for
  Rex (`DOGR_SHELL_REX`), the window with `DOGR_SESSION=scratch` and `DOGR_CONFIG_DIR=<scratch>`. Compare `ps` before and after.
- A live test builds its environment from a clean map; an inherited `HC_SOCKET` or `HC_SESSION` would reach the owner's core.
- A test of an SSH machine uses a scratch `sshd` and backs up and restores `~/.ssh/known_hosts` and `known_hosts.old`.
- Never type into a shell with the real `HOME`.

Checklist for each phase:

| Check | Command or action |
|---|---|
| Format, lint, tests | `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace` |
| English only | `python3 tools/check-english.py --worktree` (the hooks run it) |
| Both backends | A herdr-core terminal and a Rex terminal in the same window, attached, typing, resize, close |
| A machine added and removed through the add panel, on both backends | on isolated sessions |
| Speed | The flood of output of phase 0, compared with its numbers |
| Reminder (phase 7) | A scratch core older than the tested one shows the reminder and the update button; a Rex server older than the tested one shows the reminder and no button; a newer one shows nothing |

## 10. Rollback

Each phase is its own commits on one branch, so a phase is reverted with `git revert` of its range. Only one phase
touches a tracked data file: phase 7 removes `distribution/core-recommended` under option A. No phase writes a new saved
format, so reverting restores the previous reading. The
library is a path dependency, so moving back to an earlier library commit is a pointer change in the desktop repository.

## 11. Open decisions for the owner

| Question | Options | Recommendation |
|---|---|---|
| Where the recommended core version lives | A (one source in the library), B (keep the file plus a test), C | **Decided: A** (owner, 2026-12-10), see section 6.3 |
| Should the machine rename also change the name stored by the backend | Yes (both backends support `machine_rename`), or keep Dogr's local alias only | Keep the alias; add the shared name as a separate change after phase 6, because a shared name is seen by every client of that backend |
| Should a Rex server older than the tested one raise a reminder | Yes (no button), or only herdr-core | Yes: it costs nothing and the text tells where to update |
| Does the window keep `Feed` for documents | Depends on the check in phase 1 | Decide at the end of phase 1 |
