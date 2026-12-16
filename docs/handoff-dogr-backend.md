# Handoff: dogr-backend as a backend of the window (milestone M9)

> **Status, 2026-12-16: step 1 is built on the desktop side (commits `cd9cfa3` to `6ef3055`): a dogr-backend is a saved record like a Rex server, found as a local build,
> connected, shown as cards and offered on the add page.** Checked live against a scratch dogr-backend on `mb17` and then in the real window (see "dogr-backend as a backend" in
> `docs/design.md`). **Step 2 (the history view) has a first version (commits `91eb80c` and `47ceceb`, same day):** a terminal whose connection can page its history scrolls back
> through the backend (`dogr-term/src/history.rs`, `dogr-app/src/history_io.rs`), checked live in the real window on `mb17`. Find and copy through the backend
> (`history_search`, `history_copy`) were built and checked live the same day. Not built: a cache of pages (nothing shows the reads to be slow) and step 3 (a smaller live scrollback; measured on 2026-12-16 at about 3 MB saved for an idle terminal, and the owner decided not to do it); the limits are listed in `docs/design.md`. The page below is the starting point it was built from; the
> library side (`dogr-shell`, decision D58) and the backend side (paged history, text search, fetch limits) were already there. Turn this banner into "done, kept as a record"
> as `docs/handoff-backend-choice.md` did when the whole job is finished.

Written 2026-12-16 for the next agent. It says what exists, where the code is, what has to change, which questions belong to
the owner, and how to work safely. Read it with `AGENTS.md`, `docs/dogr-shell-adoption.md` (the rule: ask a connection what
it can do, never what it is called), the section "dogr-backend as a backend" of `docs/design.md` (the history view's design and
the outcome of the proposals to the backend) and `dogr-shell/docs/design.md` (decision D58, question Q20).

## 1. The goal

`dogr-backend` (command `dgrn`, the repository `mithyer/dogr-backend`, submodule `dogr-backend/`) is a fork of herdr-core 0.1.23.
It speaks herdr-core's wire, shares no file or variable with an installed herdr-core, and keeps every terminal's printed text on
disk. The point for the window is that it need not keep the scrollback itself: today each terminal holds up to 10,000 lines or
10 MB in libghostty.

| Step | Goal | Gate |
|---|---|---|
| 1 | The window can use a dogr-backend as its core instead of herdr-core: connect, show the world, type, resize, split, add machines. Nothing new on screen. | A scratch dogr-backend works in a real window the way a scratch herdr-core does today. |
| 2 | The history view: scrolling up, the scroll bar, copy and the find page read the backend's stored history. | The memory of a terminal with a large history stays flat while scrolling (measured). |
| 3 | The live screen drops its own big scrollback on such a terminal; size ownership follows the backend's explicit claim. | Owner's decision, see section 5. |

Step 1 is the work of this handoff; steps 2 and 3 are listed so that step 1 does not close a door.

## 2. State on 2026-12-16

| Area | State |
|---|---|
| Library `dogr-shell` | Built (D58): `BackendKind::DogrBackend`, `EndpointNames::DOGR_BACKEND`, `herdr::Connection::open_as(.., kind)`, the `TerminalHistory` service and the four commands on `Terminals`, the capabilities `PagedHistory` and `HistorySearch` (read from the hello reply), the tested build `0.1.23-d1` (generation 1), the tool `dgrs shell history-info`, `history`, `history-copy`, `history-search` with the source `--dogr-backend[=SESSION]`. Checked live against a scratch dogr-backend (Q20 lists what was not reached). |
| Library, not yet there | `HistoryFetch` has no `max_bytes` and no `plain` (the backend has them since `f1e9560`); there is no capability for the feature `history_fetch_options`; no code in `dogr-shell/src/herdr/` sends a claim frame (only Rex attachments implement `claim_size`). |
| Backend `dogr-backend` | `master` is `8d6e214`, which `origin/master` also has (2026-12-16): paged history (`terminal.history.metrics`, `fetch`, `copy`, `search`, the `history` event), `fetch` with `max_bytes` and `plain` (feature `history_fetch_options`), crash recovery, disk limits (`history_disk_mb` 64, `history_disk_total_mb` 1024). Not on `master`: the branch `feat/explicit-size-claim` (`4107758`, an opt-in claim frame so that focus and clicks stop taking the terminal's size). **No GitHub release exists** (`gh release list -R mithyer/dogr-backend` answers nothing on 2026-12-16), although `CHANGELOG.md` has the notes of `0.1.23-d1`; so `distribution/install.sh` and `dgrn update` have nothing to download. |
| This repository | Only gitlinks moved. `crates/dogr-hc/src/link.rs`, `compat.rs`, `update.rs`, `scratch.rs`, `core_bin.rs`, `crates/dogr-app/src/session.rs`, `backend.rs`, `setup.rs`, `settings.rs` still know herdr-core only. The window was never run against a dogr-backend. |
| Checked offline with the new library | `cargo check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace` green (2026-12-16). |

### Repository state (read before cloning anything)

| Fact | Detail |
|---|---|
| Library pin | `dogr-shell` is at `b7f5972`, which is **not on GitHub**: the checkout is 7 commits ahead of `origin/main`. A fresh clone cannot fetch the pin. Pushing is the owner's decision (rule 2): ask first, never force-push. |
| Backend pin | The gitlink of `dogr-backend` followed `master` of `mithyer/dogr-backend`; after 2026-12-16 it is `8d6e214`, a commit that is on GitHub. |
| Version of a source build | A dogr-backend built from source reports `0.1.23`, without `-d1` (`just release-prepare` writes the stamp when a release is cut). `dogr_shell::tested` counts that as **older** than the tested `0.1.23-d1`. Until a release exists the window must not treat "older" as an error for this kind (section 4, P2). |

## 3. Where things are

### Library and backend

| What | Where |
|---|---|
| The kind, its folder and variables | `dogr-shell/src/model/capability.rs` (`BackendKind::DogrBackend`, `speaks_herdr()`), `dogr-shell/src/herdr/endpoint.rs` (`EndpointNames::DOGR_BACKEND`: folder `dogr-backend`, `DGRN_SOCKET`, `DGRN_SESSION`) |
| Opening a connection as a kind | `dogr-shell/src/herdr/connection.rs`: `Connection::open` (always labels it herdr-core) and `Connection::open_as(transport, options, kind)` |
| The tested build | `dogr-shell/src/tested.rs` (`TESTED`, entry `0.1.23-d1`, generation 1) |
| The history service | `dogr-shell/src/history.rs` (types, `HISTORY_PAGE_MAX_ROWS` 512, `BUILDING_RETRY` 250 ms, `HISTORY_TIMEOUT` 30 s), `dogr-shell/src/herdr/history.rs` (the wire), the four calls on `commands::Terminals` (`history_info`, `history`, `history_copy`, `history_search`) answered by `HerdrLive` in `dogr-shell/src/herdr/terminals.rs`; a call without its capability ends with `Unsupported` before anything is sent |
| Trying the calls by hand | `dgrs shell history-info <terminal> --dogr-backend=<session>` and the three others (only read; `--redact` is refused for them) |
| The backend's own contract with this app | `dogr-backend/docs/dogr-backend/rollout.md` section 8 (a table per area: what the backend guarantees, what the frontend must do); the calls: `api.md`; sizing: `runtime.md` section 6.2; storage and limits: `storage.md` |
| Starting a scratch backend | `dogr-backend/crates/dogr-backend/tests/common/mod.rs` shows its own isolated recipe (own `DGRN_SESSION`, `XDG_*`, `HOME`); `dogr-shell`'s live tests do the same from the library side |
| The CLI of the backend | `dgrn connect [--session NAME]` speaks the protocol on stdin and stdout (what the window runs); `dgrn --version` prints `dgrn <version>`; `dgrn update` reads this repository's GitHub releases |

### Desktop (what the work touches)

| Concern | File |
|---|---|
| How the window reaches the core: `CONNECTION = "local-core"`, `Launch` (program, environment), `command_spec` (`connect`), `connect_with` (opens with `Connection::open`) | `crates/dogr-hc/src/link.rs` |
| Finding the program: `core_bin::start`, `find`, `program`, the process-wide `KNOWN`; a candidate counts only when `--version` answers `hc ...` | `crates/dogr-hc/src/core_bin.rs` |
| The core check (`check(&BackendInfo)`, `GENERATION`, `NEEDS`, `core_min()`, all with `BackendKind::Herdr`) and `hc update` (`core_recommended()` is `tested_for(BackendKind::Herdr)`) | `crates/dogr-hc/src/compat.rs`, `update.rs` |
| The scratch session (`hc server start`, `HC_SESSION`, `XDG_*` under `/tmp/dogr-hc-test-<pid>`) | `crates/dogr-hc/src/scratch.rs` |
| Installing the core with the official script | `crates/dogr-hc/src/install.rs`; the page: `crates/dogr-app/src/setup.rs`, `ui/setup_area.rs` |
| One start: `start_user(name)` and `start_scratch`, then `connect` (check, `plan`, `hc update`, `reconnect`), the shell's argument list and the terminal environment | `crates/dogr-app/src/session.rs` |
| The handle of a connection, `kind_of(machine)` (Rex, else Herdr), `terminal_of(kind, world, pane)` (Herdr and Rex arms, `_ => None`) | `crates/dogr-app/src/backend.rs` |
| The name on a machine card, the reminder that a backend is older than tested | `crates/dogr-app/src/world_view.rs` (`mux_name`), `version_note.rs` |
| The session choice and the saved program (`core`, `session`, `sessionName`), `DOGR_SESSION` | `crates/dogr-app/src/settings.rs`, `settings_panel.rs`, `main.rs` (`session_in_use`) |
| One attachment per terminal; `HISTORY_LINES = 2000` | `crates/dogr-app/src/attached_io.rs`, `pump.rs` |
| Local scrollback limits (`SCROLLBACK_MAX_LINES` 10,000, `SCROLLBACK_MAX_BYTES` 10,000,000) and the `f32` scroll bar maths | `crates/dogr-term/src/vt.rs:830-832`, `scrollbar.rs` |
| The find page | `crates/dogr-app/src/find.rs`, `ui/find_area.rs` |
| Rex as the example of a second kind of connection | `rex_hosts.rs`, `rex_link.rs`, `rex_world.rs`, `ui/rex_area.rs`; `docs/handoff-backend-choice.md` |

## 4. What step 1 has to do

A dogr-backend is the same kind of thing as herdr-core: one local core that owns the layout, reaches other machines itself
(`machine.add`, `machine.exec`) and is spoken to through `<program> connect`. So it is **not** a second Rex-style endpoint list;
it takes the place of `hc` as the window's core. The work is mostly "stop assuming `hc`".

| # | Part | Work |
|---|---|---|
| P1 | Launch and connection | A launch for `dgrn`: program `dgrn` (or `dogr-backend`; `install.sh` puts `dgrn` beside it only when no other `dgrn` exists), argument `connect`, environment `DGRN_SESSION` (never `HC_SESSION`); open it with `Connection::open_as(.., BackendKind::DogrBackend)`. Give it its own connection id, `dgrn-<record id>` (section 5a): the id is part of every saved machine key, so `local-core` must not change and the cores must not share keys (their pane ids are unrelated). `core_bin` needs the same search for `dgrn` (the answer to `--version` starts with `dgrn`, not `hc`) and a second remembered program (`KNOWN` is one process-wide value today). |
| P2 | Check and versions | `compat::check`, `core_min()` and `core_recommended()` take the kind and read `tested_for(kind)`; the wire generation is 1 for both. `session::plan` must **not** run `hc update` for this kind: `dgrn update` reads GitHub releases, none exists, and a source build counts as older than `0.1.23-d1`. Until a release exists a dogr-backend that is "older" is shown by the reminder in `version_note.rs` and nothing else. Add a row for `DogrBackend` to the tests there. |
| P3 | Choosing | **Superseded by section 5a (decision A): the choice is made in the add page and kept as a record, there is no settings control.** The text below is what was planned before that. One saved setting for the core program, default herdr-core (an older `settings.json` must read unchanged: serde default). A control next to the session radio on the settings page with the same "takes effect after a restart" behaviour, `DOGR_SESSION` as today, and a text key in `resources/strings.csv` for every word (`desktop.*`, written there alone, owner's decision of 2026-12-04). The install page (`setup.rs`) offers "choose the program" for dogr-backend and shows no install button until a release exists. |
| P4 | The two switches that fall back silently | `backend::kind_of` must return `DogrBackend` for the new connection id, and `terminal_of` must give `DogrBackend` the herdr arm (use `kind.speaks_herdr()`): today its `_ => None` means **no call on any terminal** (typing, resize, close) with no error. Check `ui.rs:2838` (`== BackendKind::Rex`), `world_view.rs:94` (add the name `dogr-backend` to the card's capsule), `crates/dogr-app/tests/put_file.rs:52`. |
| P5 | Scratch sessions and terminals' environment | `IsolatedSession` is `hc`-only (`HC_SESSION`, `hc server start/stop`); a dogr-backend needs the same with `DGRN_SESSION`, `dgrn server start` / `dgrn server stop` and the `XDG_*` folders, so that every test and check in this repository can run against it without touching the owner's core. Check `session::terminal_env` and `shell_argv`: terminals of a dogr-backend carry `DGRN_TERMINAL_ID` and the `dgrs` folder on `PATH` (`dgrs_tool.rs`) as they do now. |
| P6 | Machines | `dogr-hc/src/machines.rs` (`machine.add`, `machine.exec`) is the same wire. A far machine needs a dogr-backend **there** too: the history capability is evaluated against the target machine, and the install on request (`dogr-remote`) fetches `hc`. Teaching it `install.sh` of dogr-backend waits for a release. Until then adding a far machine to a dogr-backend works only if the person installed it. |
| P7 | Tests | Unit tests next to each change (rule 3: a `// TEST:` line); a headless live test like `crates/dogr-hc/tests/link_live.rs` against a scratch dogr-backend (connect, world, a shell, typing, resize), `#[ignore]` as the others; then a look in a real window on the live-check host named in the local notes. |

What step 1 leaves alone: `attached_io.rs` keeps `history: 2000` and the local `Vt` keeps its limits, so a dogr-backend terminal
looks and costs exactly like a herdr-core one. That is deliberate: step 1 is only correct when nothing visible changes.

### Step 2, in short (design is in `docs/design.md`, "How the desktop should use the history")

| Part | Work |
|---|---|
| Library first | `HistoryFetch` gets `max_bytes` and `plain`; a capability for `history_fetch_options`; the client sends them only when the hello says so. Both are `dogr-shell` changes, with fixtures, before the desktop uses them. |
| Attach | `history: 0` when `PagedHistory` is negotiated (the backend contract, section 8). |
| View | A "history" mode in `dogr-term` that holds stable pages against a byte budget (`approx_bytes()`, `is_stable()`), debounced and cancelled fetches, blank placeholders, the scroll bar in `f64` over `u64` rows, `history_copy` for selections that leave the page, links over fetched rows. |
| Find | `find.rs` asks `history_search` in windows (`next_before`, `limit 0` to count) and jumps with an `around` fetch. |
| Counts | `history_metrics` again when the width changes (`Building` after 250 ms), about every 500 ms while the mode is open for a terminal of another machine; the `history` event for terminals of this computer. |

## 5. Decisions the owner must make

**Decided by the owner on 2026-12-16** (answers to one `ask_user_question` call; the table below keeps the options as they were asked):

| # | Decision | What it means for the work |
|---|---|---|
| A | **Both cores at once, and the core is chosen every time a machine is created, as Rex is** (owner's words, 2026-12-16: "each time a machine is created the core can be chosen; one computer can be connected through several cores at once, like Rex"). Of the two shapes offered (two fixed local cores, or saved records) the owner chose **saved records like Rex**. | A dogr-backend is a record in `workspace.json` with its own connection `dgrn-<id>`; `herdr-core` (`local-core`) stays as it is. See section 5a. |
| B | **Option 2: the desktop starts against local builds** of dogr-backend (`scripts/install-local.sh` of the backend). | P2 (version rules) and P6 (installing on a far machine) stay open until a release exists; nothing in step 1 may need a download. |
| C | **Postponed.** Decide it after step 1, from a measured memory budget. | Step 1 changes no `dogr-term` limit. |
| D | Library push: `dogr-shell` is no longer ahead of GitHub (checked 2026-12-16, `b7f5972` is on `origin/main`). The **backend** checkout is 2 commits ahead (`9c350fc`, `bdbb2dc`: the Rust 1.100.1 move) and this repository 3 commits ahead; the gitlink of `dogr-backend` points at the unpushed `bdbb2dc`, so a fresh clone cannot fetch it until the owner pushes the backend. | Ask before pushing (rule 2); never force-push. |

### 5a. The shape chosen for decision A: a dogr-backend is a saved record, like a Rex server (code facts of 2026-12-16)

**What the owner asked for.** At every machine creation the person picks the core; the same computer can be reached through
several cores at once (a herdr-core card, a dogr-backend card and a Rex card of one computer), exactly as Rex already works.

**Why a record and not "a second fixed core".** The window has ONE herdr-core connection (`local-core`) that is unpacked into
`app.connection`, `app.feed`, `app.core_world`, `app.documents`, `app.core_versions` and `app.scratch` (`ui.rs` about 780-810,
about 35 uses in ten files). Everything else that is connected is a Rex record: `RexHost { id, name, endpoint, host_id }` in
`workspace.json` (format 3), connection `rex-<id>`, one link thread per record (`rex_link.rs`), merged behind the core's machines
(`with_rex` in `ui/rex_area.rs`, `rex_world.rs`), its handle in `backend::Handles`. A dogr-backend record follows that path, so
**the six single-core fields above stay about herdr-core and need no refactor**; this was the main reason to prefer it.

| Part | Plan (names are proposals; check the code before copying) |
|---|---|
| The record | `DgrnHost { id, name, session }` in a new module `dgrn_hosts.rs` beside `rex_hosts.rs`: `CONNECTION_PREFIX = "dgrn-"`, `is_dgrn(&ScopedMachineId)`, `host_of`, `connection_of`, `new_id`, `clean_name`, a validated session name (`dogr_shell::herdr::endpoint`'s rule, empty means `default`). Saved in `workspace.json` next to `rex_hosts` with a serde default; the format number rises only while the file holds one, as it does for Rex (`store.rs` line 27 and 33), so an older Dogr still reads a file without records. |
| The connection | A child `dgrn connect` with `DGRN_SESSION=<session>` (`dogr-hc` `Launch` for the dogr-backend: program `dgrn`, never `HC_SESSION`), opened with `Connection::open_as(.., BackendKind::DogrBackend)` (P1). `core_bin` finds `dgrn` and keeps its own remembered program (`KNOWN` is one process-wide value today). |
| The world | `dogr_hc::feed::Feed::start` gets the connection id as a parameter (it is `crate::link::connection_id()` at `crates/dogr-hc/src/feed.rs:77` today); the herdr-wire watch is the same for both cores. A link thread per record like `rex_link.rs` (attempts, retry on return, `LinkEvent`), slots like `rex_world::Slot`, merged behind the core's machines. |
| The silent fallbacks (P4) | `backend::kind_of` answers `DogrBackend` for `dgrn-` ids; `terminal_of` gives it the herdr arm (`kind.speaks_herdr()`); `arranges` and `start_support` go through `Handles`, so they work once the handle is registered under `dgrn-<id>`. The card's capsule (`world_view.rs:94 mux_name`) gets the name `dogr-backend`; `ui.rs:2838` (`== BackendKind::Rex`) and `crates/dogr-app/tests/put_file.rs:52` are checked. |
| "This computer" | `world_view.rs:85` compares with `local-core` only; a dogr-backend record on this computer is also this computer, so the rule becomes "origin is Host and the connection is a local core (`local-core`, or a record of a session on this computer)". Two cards of one computer are told apart by the capsule and the record's name. |
| The add page | The first row (herdr-core / Rex) gets a third choice, "dogr-backend": a name and a session name (default `default`); the page checks that `dgrn` can be found and that the session answers before it keeps the record (the same care as the Rex check). The settings control of P3 is **not needed any more**: no record, no dogr-backend in the window. The install page offers "choose the program" for `dgrn` and no install button until a release exists. |
| What stays on herdr-core in step 1 | **Plan of 2026-12-16, outdated since the same day:** the areas listed here (`ui/groups_area.rs`, `ui/seen_area.rs`, `ui/layout_sync_area.rs`, `ui/new_area.rs`, `ui/float_area.rs`, `ui/terminal_area.rs`) now use the handle and the documents of the machine's own core (`handles.of_machine`, `all_documents`); only `ui/core_update_area.rs` (`hc update`) and the scratch session's shell stay herdr-core's. The audit table is in `docs/design.md`, "What works for a dogr-backend core". |

**Questions E to H, answered by the owner on 2026-12-16 ("follow the recommendations"): all four recommendations stand** (E: a record reaches a dogr-backend on this computer only, in step 1; F: the add page asks the core first and a far machine is added through the chosen core; G: a new record defaults to `default`, tests use a scratch session; H: no record is made by itself). The table keeps the questions as they were asked:

| # | Question | Recommendation and why |
|---|---|---|
| E | Does a record reach only a dogr-backend **on this computer** (a session), with far machines added into it through `machine.add` (P6), or also a **far dogr-backend directly** (like the Rex record's ssh endpoint, here `ssh host dgrn connect`)? | Local session only in step 1: a far direct record needs `dgrn` installed there and the backend has no release yet. A far machine is added to a record's core through `machine.add`, and only works when the person installed `dgrn` there. |
| F | When a far machine is created over ssh, which core takes it? | The add page asks the core first (herdr-core, a dogr-backend record, or Rex); the same far machine can be added through two cores and appears as two cards, as the owner asked. |
| G | Session name default and checks: a new record defaults to `default`; tests set `DGRN_SESSION` to a scratch name. Is that right? | Yes, with the rule that a test never attaches to the owner's running dogr-backend (P5's scratch rig). |
| H | Does the app make a first dogr-backend record by itself when it finds `dgrn` installed? | No: nothing new appears until the person adds a record, so a person who never installed it sees no change and no error. |

**Progress, 2026-12-16:** step (1) is done: `IsolatedSession::new_dogr_backend()` (`crates/dogr-hc/src/scratch.rs`; the program comes from `DOGR_DGRN_BIN`, which must be the absolute path of a LOCAL BUILD, there is no default; folder `/tmp/dogr-dgrn-test-<pid>`, variable `DGRN_SESSION`, an empty `DGRN_SOCKET`) and `link::connect_as(launch, options, kind)` (`crates/dogr-hc/src/link.rs`) exist, with a live test `crates/dogr-hc/tests/dgrn_live.rs` (run: `DOGR_DGRN_BIN=<build>/debug/dogr-backend cargo test -p dogr-hc --test dgrn_live -- --ignored --nocapture --test-threads=1`; both tests pass, `ps` before and after the same, no folder left). Do NOT run the backend's `scripts/install-local.sh` for this work: it installs into `~/.local/bin` and restarts the core. A debug build of the backend is in `<build root>/targets/dogr-desktop-ccfa4e-dogr-backend/debug/dogr-backend` (its target folder is set by `tools/install-external-target.py`).

**Order of work (replaces the list in section 6 until the owner objects):** (1) P5, a scratch dogr-backend that tests start and
stop; (2) `dogr-hc`: `Feed::start` takes the connection id, a launch for `dgrn`, `core_bin` finds it; no visible change, all
existing tests green; (3) `dgrn_hosts.rs` and the saved format, with tests; (4) the link thread, the merge, P4 and the capsule;
(5) the add page choice (new `desktop.*` rows in `resources/strings.csv` only); (6) a headless live test against a scratch
dogr-backend (P7), then a look in a real window on the live-check host of the local notes.

The options as they were asked:

| # | Question | Options |
|---|---|---|
| A | How does the window choose between herdr-core and dogr-backend? | **1. A window-wide setting, one core at a time (recommended).** *For:* the smallest change (the window has one core and a list of Rex servers); no two "this computer" cards; the choice is as easy to undo as the session radio. *Against:* the two cores do not know each other's machines and terminals, so a person who switches sees another world and must add remote machines again. **2. Both at once, as two connections** (like Rex). *For:* both worlds are visible, a move can be done in steps. *Against:* two cards for this computer, double notifications and agent dots, and a model change that merges two cores' worlds. **3. dogr-backend replaces herdr-core for everyone.** *For:* one code path. *Against:* no way back for a person who has terminals in herdr-core, and the backend has no release yet. |
| B | In what order: release first, or desktop first? | **1. The backend maintainer publishes a release first** (`0.1.23-d1` or the next one, with the fetch limits). *For:* the install page, `dgrn update` and the version check can be built against something real. *Against:* the release waits for nothing the desktop has found yet. **2. The desktop starts against local builds** (`scripts/install-local.sh` of the backend). *For:* no waiting; problems found in step 1 go into the release. *Against:* P2 and P6 cannot be finished, and a person cannot install it from the app. |
| C | What does the live `Vt` keep on a dogr-backend terminal? | **1. Nothing beyond the screen** (lower both limits in `dogr-term` for that terminal). *For:* the 10 MB a terminal is gone. *Against:* even a short scroll needs a call. **2. A small scrollback** (a few screens). *For:* a short scroll is instant. *Against:* some memory, and rows of two sources must be joined without a seam. Also needs the memory budget of the history pages (8 MB a terminal and 64 MB in all are guesses until a real agent session is measured). |
| D | Who pushes the library? | The owner: `dogr-shell` is 7 commits ahead of GitHub (section 2). Nothing here pushes. |

Decision A also fixes the connection id of P1; ask before writing a saved key.

## 6. Suggested order

1. Owner's decisions A to D. Run the checks of both workspaces first so that a later failure is yours
   (`cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`; the library with `--locked` and
   `-D warnings`, see its `AGENTS.md`).
2. P5 first: a scratch dogr-backend that tests can start and stop. Everything after it is checked against it.
3. P1, P4, P2: the connection, the two silent fallbacks, the version rules, each with unit tests.
4. A headless live test (P7), then P3 (the setting and the page).
5. A look in a real window with `DOGR_SESSION`, `DOGR_CONFIG_DIR` and the dogr-backend's session set to scratch values, on the
   live-check host of the local notes.
6. Update `docs/design.md` (rule 11): the section "dogr-backend as a backend", the table of next steps, and this page's banner.
7. Step 2 only after the owner has seen step 1.

## 7. Safety and how to run things

- **Never touch the owner's running herdr-core (`default` session), Herdr.app, or a dogr-backend the owner runs.** A run of
  the app that is not meant to touch them sets `DOGR_SESSION=scratch` (or scratch `HOME` and `XDG_*`) and
  `DOGR_CONFIG_DIR=<scratch folder>`; never press "Restart now" without it (`AGENTS.md`, "Safety when testing"). A dogr-backend
  and a herdr-core never see each other's socket (different folders and variables), but the app can still be pointed at the
  owner's dogr-backend by mistake: give the scratch run its own `DGRN_SESSION` and `XDG_*`.
- Live checks run where the local notes say (`echo "$DOGR_LOCAL_NOTES"`); cross-build when the notes say so, and compare `ps`
  before and after: the owner's processes must be the same. Without notes, run them in a scratch session on your own machine.
- `ssh` ignores `$HOME`: a test that adds an ssh machine needs a scratch `sshd` and a backup of `~/.ssh/known_hosts` and
  `known_hosts.old`, as `AGENTS.md` describes.
- Do not write host names, addresses or user names into this repository (the local notes are the place).
- Build with `cargo` only (rule 8); output goes to the external build disk through `tools/install-external-target.py`. The
  backend checkout is a third cargo workspace and has its own target folder (`dogr-backend/.cargo/local.toml`).
- Comments and commit messages are English; `tools/install-hooks.sh` once per clone. Commit at sensible points; do not push.
- Changes to `dogr-shell` go in that repository with its own commits (its `AGENTS.md`), then move the pointer here with
  `chore(repo): update dogr-shell`. A change meant for dogr-backend goes to its repository, on a branch, and the maintainer
  merges it.

## 8. Facts that save time

| Fact | Source |
|---|---|
| The hello reply does not say which backend answered; the caller names the kind when it opens the connection, and the version check is the only thing a wrong label can mislead. | library D58, `Connection::open_as` |
| Capabilities are read from the hello's methods and features per connection, and the backend's contract says they are evaluated against the **target** machine (as `size_control` is today). Which answer a machine whose own backend is older or is herdr-core gives was not tried live: try it before step 2. | library D58, backend `rollout.md` section 8 |
| `terminal.history.fetch` pages are at most 512 rows; the page's own cost is `approx_bytes()`; only `is_stable()` pages may be kept. | library `history.rs` |
| The history events (`history: true` on a subscription) were verified live only for a terminal of the core itself; for another machine's terminal the viewer polls `history_metrics`. | Q20 |
| A source build says `0.1.23`; a released build says `0.1.23-d1`. | section 2 |
| `terminal.attach` has `history` (default 0, the screen only); the scrollback of the window is its own libghostty. | backend `api.md`, `vt.rs` |
| Not reached in the live check: the state `Building` (needs millions of lines), `Gap`, `Disabled`, a terminal of another machine, the disk limits, the history events. Try them on a scratch backend with a large history before step 2 relies on them. | Q20 |

## 9. Rollback

Step 1 changes nothing for a person who keeps the default (herdr-core): the new setting defaults to it, `local-core` and its
saved keys are untouched, and a dogr-backend world gets its own connection id and its own saved keys. To go back after trying
dogr-backend: quit the app, set the core program back to herdr-core (or remove the new key from `settings.json`), and start a
build from before the change. The keys of the dogr-backend world stay in `workspace.json` unused; they are harmless and may be
removed with the machine. The owner's herdr-core, its sessions and its settings are never touched.
