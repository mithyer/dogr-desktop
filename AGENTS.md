# AGENTS.md

## Project summary

Dogr Desktop is the open-source (Apache-2.0) desktop sibling of the Dogr iOS app. It is a native GPUI app targeting
macOS, Windows, and Linux for terminals and coding agents that run on this computer or on machines reached over SSH.
The repository (`mithyer/dogr-desktop`) is also referenced as a submodule of `herdogr-v2` (path `dogr-desktop/`); the
iOS app, Collie (the web UI and bridge for terminal agents) and the Chinese wiki live there. The design, the decisions
and the verification records of the desktop app are in `docs/design.md` in this repository (moved here from the parent
repository on 2026-11-28); read it first. The parent repository's `home.md` gives the overview of the whole Dogr project.

The app does not run terminals itself. A local [herdr-core](https://github.com/herdrdev/herdr-core) (`hc`) runs them
and keeps the connections to other machines (the system `ssh` binary, as in
[herdr-app](https://github.com/herdrdev/herdr-app)). The app talks to the core through `hc connect`.

## Local environment notes

Facts about one person's computers (which disk builds go to, which host live checks run on, how to reach it, where
reference clones are kept) do not belong in this public repository. They are kept in a file outside the repository,
and the environment variable `DOGR_LOCAL_NOTES` holds that file's path.

- **At the start of a session** run `echo "$DOGR_LOCAL_NOTES"`. If it is set and the file exists, read the file before a
  build, a release or a live check, and follow it together with this file. Where the two seem to disagree, the rules
  in this file win unless the notes say they are the owner's decision for that machine.
- **If the variable is not set**, or the file is missing, there are no local notes: everything in this file works without
  them, and live checks run in an isolated scratch session on the machine you are on.
- **Never write such facts back into this repository** (host names, addresses, user names, disk paths, the state of one
  person's configuration). Put them in the local notes. Secrets stay out of both files (rule 4).

## Scope

Decisions of 2026-11-27 (owner):

| Area | Version 1 | Later |
|---|---|---|
| Platform | macOS (Apple Silicon first) | Linux, Windows; keep code portable from the start |
| Machines | this computer and SSH machines (hc over system `ssh`, hc installed there on request) | machines reached only through Collie: Tailscale, own domain, LAN, tailcat, iroh |
| Terminal | native: libghostty screen state, drawn on GPUI | none |
| Chat view | **reserved, not built**: no WebView, no Collie code, no web dependency | Collie pages in a WebView (the iOS `pane-web` bundle), checked lazily when the user opens the chat view; a machine without Collie stays a plain terminal machine |
| Layout | the iPad layout: machines, spaces, terminal in three columns (machines starts at 150 px and spaces at 190 px; the dividers drag up to 300 and 420 px, each side column can be folded away and shown again with square corner buttons at the bottom of the dividers), the side columns shrink and drop out when the window is narrow | herdr-app style tabs and splits |
| Notifications | local system notifications while the app runs | relay push (`push.dogr.dev`) when the window is closed |
| Left out on purpose | in-app purchases, rating requests, TestFlight and install-channel logic, notification extension, app icon and launch page logic, QR camera (paste a link instead) | |

Every other feature of the iOS app is wanted on the desktop; when one is not clear, ask the owner before dropping it.

## Layout (planned)

```text
Cargo.toml, rust-toolchain.toml, LICENSE  # one workspace (Apache-2.0); Rust 1.100.1; Zig 0.17.1 builds libghostty (ghostty-sys); tools/install-zig.sh puts it in tools/zig/ and .cargo/config.toml points ZIG there
vendor/ghostty/                   # git submodule (ghostty-org/ghostty, shallow, tag vt-1.1.0 = libghostty-vt 1.1.0; herdr-app is still on an older commit, so vt.rs is ported by hand); clone with --recursive
docs/design.md                    # design, decisions, verification results, cleanup rules, rollback and risks (English; keep it current, see rule 11)
tools/                            # clean-target.sh (+ test): cleanup of build output, run by the post-commit hook, see rule 10; install-external-target.py (+ test): moves a clone's cargo target folder (and its nested dogr-shell workspace) to the external build disk and turns on the shared sccache cache, see rule 10; install-zig.sh: the project-local Zig 0.17.1 (SHA-256 checked, `tools/zig/` is git-ignored); build-external-macos.py (+ test): the owner's external build queue, see rule 10; release-macos.py: the local macOS release ("rl", see rule 12) with package-macos.sh (the bundle step) and test-release-macos.py; desktop-publish.py (+ test): unified multi-platform GitHub Actions and local release publisher (`--open`), with macos-notarized.py, windows_package.py, linux_package.py (+ tests), and third_party_credits.py; macos-preview.py (+ test): ad-hoc Apple Silicon preview packages, see docs/direct-release.md; pi-render-cost.mjs: manual measurement of what one render of the pi agent costs with a long transcript (docs/design.md, "Lag with a long transcript"); check-core-update.py (+ test-check-core-update.py): reads a new herdr-core release against what the app uses and moves the recommended version only when nothing is wrong (docs/design.md, "Checking a new herdr-core release")
crates/dogr-app/                  # the binary: window, three-column screen (machines, spaces, terminal), the way to herdr-core through the library (session.rs: one connection and its watch, backend.rs: one `Handle` (the library's `Terminals`) per connection, the registry that finds it by the id every machine and pane carries, the three questions the screens ask of it instead of a backend's name (`arranges`, `start_support`, `kind_of`) and the address of a pane on its backend, attached_io.rs: one attachment per terminal with its attach options for either backend, layout_io.rs: the layout calls of a backend that arranges its own windows, pump.rs: the attachment's blocking stream moved into the window's async world with a rest between bursts, identity.rs: the text keys of a machine and a pane in the saved file, world_view.rs: small reading helpers over the library's world, version_note.rs: the reminder that a connected backend is older than the version the library was tested with, as plain data), settings page with the interface scale and the terminal text size, and the remembered window size (settings.rs, settings_panel.rs; the size is noted in ui/chrome_area.rs), the theme drop-down with its colour strips and Light/Dark boxes (theme_picker.rs), the pop-up control every panel opens in and the hint bubble that takes no click (pop_window.rs) (a dialog can hold a footer that stays under its scrolling page), the foot of the settings page: the Discord and Telegram groups with their QR codes and the open-source address (community.rs: the addresses and sizes as plain data; ui/community_area.rs: the drawing), the colours, delay and cut-text test of the hover hints (hover_tip.rs) and their wiring for buttons and for cut text (ui/hover_area.rs), the install page that stands in for the terminal while no herdr-core can be used (setup.rs: the plain data, ui/setup_area.rs: the page, its installer and the file chooser), the "Update now" of the settings' herdr-core section: ui/core_update_area.rs, the reminder about the questions macOS asks for a dogr-backend run from its Mac app (access_toast.rs: what shows, as plain data; ui/access_area.rs: the look every few seconds through the library's `folder_access` and the card with its two buttons), the plan of the agent dots on a machine card (agent_dots.rs; the rows are as long as the card is wide, the idle dots of a row are stacked, and a commander and the agents it directs stand side by side, joined by a line) and the status dot with its blinking working form, its dimmed idle form and its square shape for a commander (status_dot.rs); the note "another window sets this terminal's size" as plain data (size_note.rs: when a difference between the core's size and this window's grid has lasted long enough to show); the search panel (goto.rs: what its "Go to" page lists (machines, workspaces, tabs, panes, agents and the quick commands) and how a typed text ranks it, as plain data; ui/search_area.rs: the panel, its pages, its keys and the jump); the commands page of that panel (commands.rs: which commands exist and work now, their shortcuts and how typed words rank them, as plain data; ui/commands_area.rs: the list and the running of a command); the find page of that panel (find.rs: the line that counts the matches, as plain data; ui/find_area.rs: what the page shows of the search, its words kept per pane and its steps); local notifications: the rules and the memory of each agent pane as plain data (notify.rs) and the once-a-second look that posts them (ui/notify_area.rs); machine groups as plain data (groups.rs: groups, listings, machine pictures, merged lists) with their windows and the merged list's drawing (ui/groups_area.rs); the memory of finished-but-unseen agents (unseen.rs: the marks; seen_share.rs and ui/seen_area.rs: the `dogr-seen` document of each machine, in which the windows of one core record what they showed, so that looking at an agent in one window clears its ready dot in the others); the pane chosen when the window was closed, kept in `workspace.json` and brought back at the next start (choice.rs: when to keep and when to wait; model.rs `Model::restore`; ui/choice_area.rs: the wiring, which also keeps the pane chosen last in each card, `Store::set_last_pane`, so that a card's click goes back to it); cards kept without a terminal after their last terminal closed: the rules as plain data (hollow.rs) and the wiring that puts an empty space back into every world (ui/hollow_area.rs); the cards, urgency list and git lines of the workspace column as plain data (workspaces.rs) and their drawing and pop-ups (ui/spaces_area.rs); the line that joins a card's title to the chosen pane or worktree inside it (ui/tree_area.rs, and which lines a card with a commander has instead (card_lines.rs)); what the header plus and the card plus offer, as plain data (menu.rs), and their two pop-ups (ui/new_area.rs); moving cards and tab groups by hand: the rules (reorder.rs) and the drag wiring (ui/drag_area.rs); the split layout rules, swapping two panes included (split.rs), and the terminal column that draws them with the two split buttons, each pane's top line with the buttons that show while the pointer is on it: swap, float, split right, split down, close, and the sets of a floating window, and the right-click menu of a pane with the same buttons (ui/terminal_area.rs); the big preview of a clicked terminal picture (ui/preview_area.rs; it also opens the small pictures beside an agent's `read` lines, whose files come from read_source.rs: this computer's disk, or the pane's machine through `machine.exec`; wired per frame by `set_read_context` in ui/terminal_area.rs); changing a workspace's folder: what the page offers and accepts as plain data (folder.rs), the page and the person's folder laid over every world (ui/folder_area.rs; kept in workspace.json, never written to the core's layout document); the top edge of the window: the see-through title bar, the 28 px strip with the window buttons' room, the app icon, "Dogr" and the settings gear, and the window drag (ui/chrome_area.rs); floating terminals: a pane lifted into a window over the pane area, or a quick-command terminal started from the bar (ui/float_area.rs; the quick commands list in quick.rs, its edit dialog in quick_panel.rs, the built-in lazygit and yazi with their installed-check and install scripts in tools.rs); the pictures of the programs (icons.rs, assets/program-icons: herdr-app's SVG files, drawn as mask or image, squared when served); Dogr's own names, order and splits in `workspace.json` (store.rs); the look for a newer Dogr in a small update file at a fixed address, as plain data and one `curl` call (app_update.rs: the file's rules, the version order, the states; ui/app_update_area.rs: the timer and the wiring; the settings' "Updates" section, the dot on the gear and the reminder in the window's bottom right corner show the answer; the install of a newer Dogr: download with `curl`, size and SHA-256 against the file, unpack next to the installed app, the checks of its signature (same identifier and version, Developer ID team, notarized by Gatekeeper), then the swap at "Restart now" with the old app kept as `.Dogr-previous.app` (app_install.rs, with sha256.rs for the checksum; update_toast.rs: what the reminder says and which buttons it has, as plain data)); the `dgrs` command line of the library, carried by this program: the program answers as `dgrs` when started under that name, and the links that make it findable (dgrs_tool.rs: the terminal folder `<settings folder>/bin/dgrs` whose `PATH` every terminal of this computer starts with, the person's link `~/.local/bin/dgrs` that a settings button makes; the settings rows are in settings_panel.rs); the conversation panel over a pane, which shows the questions and final answers of its agent like a terminal (today pi on this computer): the session files as plain data (conversation.rs), which session the agent of a pane is in, asked of the core and as plain rules (session_ask.rs), a turn's Markdown as terminal text (turn_text.rs), the panel (conversation_panel.rs), the jump of the pane's own screen to a clicked question or answer (turn_jump.rs), and its floating button in the corner of the pane's screen, its place and its dragged edge (ui/conversation_area.rs); texts from strings.csv
crates/ghostty-sys/               # generated bindings to libghostty-vt (build.rs runs Zig on vendor/ghostty; from herdr-app)
crates/dogr-theme/                # themes: herdr-app's colour code (from herdr-app), the named colours, and the catalog of the shipped themes (embedded by build.rs, no GPUI)
crates/dogr-term/                 # terminal screen state (vt.rs, links.rs) and its drawing, kitty graphics pictures included (images.rs, and pictures.rs: pictures of 24 KB and up kept on disk, once per content, with a blank stand-in) the pane scroll bar (scrollbar.rs), the find shortcut and the highlight of the matches, and the Cmd-held underline and click on links and paths (input.rs, view.rs, paint.rs, links.rs; `links::opens_here` lets a pane of another machine open addresses only), what Cmd+V does with files, folders and pictures on the clipboard (paste.rs: full paths, a picture saved to a file, the rules for sending a file to another machine) the small pictures beside the `read` line of an agent that has read a picture file, found on the visible screen only (read_pictures.rs: the line search, the place, the state of each line and the decoding; the files come from a `PictureSource` the app gives the view) the wait after a resize (settle.rs: the old arrangement stays on show under a waiting mark until the program has redrawn) and the backlog of output that has arrived but is not on the screen yet (backlog.rs: fed a slice at a time within a time budget per turn, so a flood of output does not stop the window) (from herdr-app, see NOTICE)
crates/dogr-hc/                   # what the window needs of herdr-core beside the library's connection: how the window reaches the core (link.rs: starts `hc connect` and opens a `dogr_shell::herdr::Connection`), the core check (compat.rs: wire generation, oldest version, abilities, read from the connection's `BackendInfo`), the carrier of the library's watch to the screen (feed.rs), pane facts (facts.rs), adding and removing machines (machines.rs), and what runs on a machine through `machine.exec`: git facts (git.rs), the check for installed coding agents and their launch (agents.rs), `git worktree add` (worktree.rs), the folder check (folder.rs), reading one file of a machine through `machine.exec` (read_file.rs: a fixed `sh` script, limit 6 MiB), the program table with names and match names (programs.rs), and the herdr-core version the app recommends with the automatic update through `hc update` (update.rs; the recommended version is the herdr-core entry of the library's `tested::TESTED`), and finding herdr-core on this computer (core_bin.rs: the places to look, the `--version` check, the program every launch runs) and installing it with the official script (install.rs). The framing, the terminal streams, the watch and the world model live in the `dogr-shell` library, not here
crates/dogr-remote/               # adding machines, installing hc, the SSH flow (system `ssh`)
crates/dogr-platform/             # one small module per OS difference (settings folder, process start, the PATH of a window app, whether the mouse button is held, whether a process id is still running (process.rs), the minute of the day on the wall clock (clock.rs), showing a file in the system's file manager (reveal.rs); later secrets, keep awake, links)
crates/dogr-kit/                  # RESERVED for the chat view (Collie data layer in QuickJS); nothing may depend on it yet
dogr-shell/                       # Public Rust library submodule for terminal backends (own Cargo workspace; the desktop builds it with the `herdr` and `rex` features and no default features); the window runs on its types directly (`World`, `Machine`, `Workspace`, `Tab`, `Pane`, `Connection`, `Attachment`), with no facade
dogr-backend/                     # Git submodule (mithyer/dogr-backend, Apache-2.0): `dgrn`, a renamed fork of herdr-core, the new backend of `dogr-shell` (the library and its tool speak to it since 2026-12-16, D58 of its design; the desktop offers it as a saved core on the add page since 2026-12-16, see `docs/design.md`, "dogr-backend as a backend"); it has its own Cargo workspace, no crate of this repository depends on it, so `.gitmodules` marks it `update = none`: `git submodule update --init --recursive` (the build queue and the GitHub workflows) skips it and its nested `vendor/ghostty`, and `git submodule update --init --checkout --recursive dogr-backend` fetches it on purpose; remove the `update = none` line when a crate starts depending on it. Its own `AGENTS.md` is its rulebook
resources/                        # reviewed snapshots of the shared string table, themes, and macOS icon; parity fixtures live in crates/dogr-theme/tests/fixtures/
NOTICE                            # attribution for code copied from herdr-app and others
```

The desktop build reads its checked-in `resources/` snapshots, without needing the parent repository. When shared iOS
texts, themes, fixtures or the icon change, review and update the desktop snapshots too; they do not sync themselves.
Texts that only the desktop uses (`desktop.*`) are written in `resources/strings.csv` alone (owner's decision of 2026-12-04):
the parent repository is not changed for them.
The reserved Collie JS core and pane page are not built or committed here.

`dogr-shell/` is the public, Apache-2.0-licensed `mithyer/dogr-shell` repository. Develop and commit library changes
inside it, following its own `AGENTS.md`, then update the Git pointer here when needed. It has its own Cargo build
and is not a member of this workspace. The desktop depends on it as a path dependency (the `herdr` and `rex` features, see `Cargo.toml`) and uses its types
directly. Keep personal or unreviewed fixtures out of the public repository (see "Local environment notes").

## Rules

1. **Everything in this repository is English**: code, comments, commit messages, docs, including the design
   page `docs/design.md`. Chinese wiki pages of the parent repository may mention this project, but nothing written here is
   Chinese. Only string literals that are
   test data (real CJK or emoji text for wide-character tests) may contain other scripts.
   **Enforcement:** run `tools/install-hooks.sh` once per clone; the `pre-commit` and `commit-msg` hooks call
   `tools/check-english.py`, which rejects CJK text in added comments, in added document lines and in commit
   messages (`--worktree` checks before committing, `--all` audits every tracked file; tests:
   `python3 tools/test-check-english.py`). The `pre-commit` hook also runs `tools/check-dgrm-pin.py`, which refuses an
   oldest version of `dgrm` (`DGRM_OLDEST`) that is not published. Never bypass the hooks with `--no-verify`.
2. **Commit format:** `<type>(<scope>): <English summary>`, for example `feat(term): draw the cursor`. Types: `feat`,
   `fix`, `refactor`, `test`, `docs`, `chore`, `build`. Scopes: `app`, `term`, `theme`, `hc`, `remote`, `platform`, `kit`,
   `repo`. Commit at sensible points when a unit of work is finished and verified; do not push unless asked.
3. **Comment what matters.** Every type, field and function gets a comment; public API uses the standard
   documentation style with every parameter and the return value described. Comment key logic that is hard to
   understand or risky to change. When something has tests, add one line such as `// TEST:hc_frames[split_header]`
   so a later change knows which tests to revisit.
4. **Never write secrets** (tokens, pairing codes, passwords, keys, SSH output with credentials) into code, docs,
   logs or commit messages. Use placeholders.
5. **UI:** GPUI through `gpui-kit` with its `gpui-fast` feature. Write against the re-exports of `gpui-kit`, never against
   the engine crate by name, so the engine can still be switched. Every colour comes from the theme (herdr-app theme
   files, the same as the iOS app), never from a literal; every user-visible text is a localisation key, never a literal.
6. **Platform differences:** gate per OS only where the OS really behaves differently. A one-line `cfg!` next to the
   quirk, with a comment saying why, is fine; anything bigger goes behind one small module per concern in
   `dogr-platform`, never `#[cfg]` spread through shared code. Give a quirk a test on its own platform and keep the
   other platforms' behaviour unchanged. Windows and Linux changes are checked on those systems, not only by
   cross-compiling.
7. **Copied code:** a file copied from herdr-app, herdr-core or another project keeps its license header and gets an
   entry in `NOTICE` (source path and upstream commit). Do not copy from a project whose license is not Apache-2.0 or
   similar without asking. A copied file keeps upstream's own comment density (rule 3 applies to what we write or
   change): mark every change with a `DOGR:` comment, keep the rest as it is so a later diff against upstream stays
   small, and add `#[rustfmt::skip]` to the module when upstream does not use rustfmt (clippy lints that fire only in
   copied code are allowed on the module in `lib.rs`, with a comment).
8. **Build with `cargo` only; `blaze` is not used in this project** (owner's decision of 2026-11-27: its newest
   release cannot find its own toolchain, and the last stable one only type-checks). The toolchain is pinned in
   `rust-toolchain.toml`. Before a commit run `cargo fmt --check`, `cargo clippy --workspace --all-targets` and
   `cargo test --workspace`.
9. **The chat view is reserved.** Do not add a WebView, Collie code or any web dependency until the owner starts the
   chat view. Keep the places it will plug into (a per-pane "terminal or chat" choice, a per-machine "has Collie"
   flag) as plain data that can be added later. The conversation panel (`docs/design.md`, "Conversation panel") is not the
   chat view: it is native, only reads the agent's session file and sends nothing. Keep it that way.
10. **Build output is disposable and is cleaned after commits** (a GPUI workspace builds to many GB and the disk is
    tight). Rules:
    - `target/` is git-ignored; never commit it and never point a second project at it. **External target (2026-12-08):**
      a clone should not build into its own folder. `python3 tools/install-external-target.py` (run once per clone;
      `--status` shows, `--remove` undoes) reads the build root of `.dogr-local.json` and writes the ignored
      `.cargo/local.toml` (included by the tracked `.cargo/config.toml`): the clone's `target-dir` becomes
      `<root>/targets/<clone name>-<6 hex of its path>` (the nested `dogr-shell/` library workspace and the optional `dogr-backend/`
      checkout each get their own folder beside it: the library through its own ignored `.cargo/config.toml`, the backend through an
      ignored `.cargo/local.toml` that its tracked config includes, written only when its commit has that include) and `rustc-wrapper` becomes `sccache`, whose shared cache
      is `<root>/sccache` (30 GB), so identical crates are compiled once for all clones. Plain `cargo` then needs no
      flags and leaves no `target/` in the clone; a root on an unmounted disk makes cargo fail, never fall back. Never
      set `CARGO_TARGET_DIR` or `--target-dir` by hand for real work, and never let two clones share one target folder
      (cargo then reports a stale binary of the other clone as fresh, verified 2026-12-08). Without the installer
      the old behaviour (`target/` in the workspace) is unchanged.
    - **A fresh clone on another machine must run `python3 tools/install-external-target.py` once** (needs
      `.dogr-local.json`, copied from `.dogr-local.example.json`, with the machine's `build.root`). The generated files
      are git-ignored and are not part of a clone, so until the installer has run, all three cargo workspaces (the desktop,
      `dogr-shell/` and `dogr-backend/`) build into their own `target/` folders inside the clone, which is what fills the
      internal disk. Check with `python3 tools/install-external-target.py --status` (it lists all three and names an old
      in-tree `target/` that is still there; delete such a folder by hand once nothing is building). Run the installer
      again after a submodule checkout that changes `dogr-backend/.cargo/config.toml`, because the backend file is written
      only when its commit has the `include` line.
    - **Configured build worktree (2026-12-03):** the shared, ignored `.dogr-local.json` in the primary worktree
      selects the build root; `.dogr-local.example.json` is the tracked template. The root may be on an external
      disk or a local one (which one a given machine uses is a local note, see "Local environment notes"). `build.sh [branch]` queues a debug build of the
      caller's branch by default, `--release` selects release, and `--commit <hash>` selects an ancestor of that
      branch. It snapshots the full commit; `--status`, `--wait <job-id>`, `--cancel <job-id>`, and `--resume` manage
      jobs. A single detached build worktree reuses its own `target/` and Zig cache. Apps use separate stable paths
      per branch and profile, plus a full-commit subfolder only for explicit pins; a repeat replaces that app, while
      each job keeps its own log. These ad hoc bundles are not public releases. Use rule 12 for releases. The tracked
      sources are `tools/build-external-macos.py`, `tools/dogr_config.py` and `tools/package-macos.sh`; their installed
      copies and launcher live outside the build worktree so older commits can still be built. New revisions use their
      own checked-in `resources/`; old revisions use the installed `build-inputs/` snapshot, with the previous `app-ios`
      link as a fallback for installations not yet updated. The queue initializes build submodules but not the public
      release submodule; if that release checkout was populated separately, it refuses a switch that would strand its
      files. Never deinitialize it automatically: linked worktrees share Git configuration. Git data remains in the
      original checkout. An unmounted `/Volumes` path must fail, not fall back.
    - The queue does not intercept direct `cargo` or Git commands in other worktrees. Direct `cargo` commands still
      use their own worktree's target. To test uncommitted code externally, arrange a safe, explicit copy without
      losing anyone's changes, and never run it concurrently with the queue. An interrupted build can leave a lock;
      inspect the process and child builds before any manual recovery. Preserved bundles and logs are not automatically
      cleaned. See `docs/design.md`, "External build worktree" for status, recovery, installation and cleanup.
    - Throw-away experiments (spikes, reproductions, comparisons) live in `/tmp/dogr-<name>/`, never inside the
      repository and never in the reference clones; the cleanup finds them by that name.
    - Do not install extra toolchains "for a try" and leave them: this project uses the one in
      `rust-toolchain.toml`; remove any other with `rustup toolchain uninstall <name>` when the try is over.
    - `tools/clean-target.sh` is the one way to clean: a dry run by default, `--apply` to delete. It removes a
      target idle for 14 days (scratch under `/tmp/dogr-*`: 3 days), and a target over 12 GB is trimmed in this
      order until it fits: `incremental` folders, `rust-analyzer`, the whole target (only when it has not changed
      for a day). It does nothing while cargo, rustc or clippy-driver runs, and refuses anything that is not a
      cargo `target` (named `target`, not a symlink, with cargo's `CACHEDIR.TAG` and a `Cargo.toml` beside it).
      Other projects' targets are only touched when named with `--root` or `--scan`. External targets
      (`<root>/targets/<name>`, found through this clone's `.cargo/local.toml` or `--external DIR`) are accepted when
      they are not a symlink and hold both cargo's `CACHEDIR.TAG` and the installer's `.dogr-external-target` marker;
      they use the same idle rule and their own limit of 30 GB (`--external-max-mb`), and the folders of clones that
      no longer exist age out by the idle rule. The `sccache` cache is not cleaned by this script (it keeps itself
      under its own size limit).
    - It runs by itself: `tools/hooks/post-commit` (enabled by `tools/install-hooks.sh`, the same one that enables the
      English-only check) starts `clean-target.sh --apply` in the background after a commit, at most once every 12
      hours, never delays or fails the commit, and logs to `clean-target.log` in the git directory (`git rev-parse
      --git-dir`; in a submodule that is under the parent's `.git/modules`). A run that found cargo busy does
      not count. There is deliberately no timer: a macOS launchd job has no permission to read `~/Documents`
      (tested 2026-11-27, "Operation not permitted") and would need Full Disk Access for `/bin/sh`. A clone that has
      not run the hook installer, or that nobody commits to, is not cleaned: run the script by hand then.
    - Change the numbers in `tools/clean-target.sh`, its help text, this rule and `docs/design.md` together, and run
      `sh tools/test-clean-target.sh` and `shellcheck -s sh tools/*.sh tools/hooks/*`.
11. **Keep `docs/design.md` current.** When a decision, a behaviour, a command, a test count or a limit changes, update the
    matching section of `docs/design.md` and its dates in the same series of commits. Record verified facts separately from
    assumptions, and keep a rollback or cleanup note for anything that touches the owner's machine. The iOS behaviour
    that the desktop app mirrors is documented in the parent repository's `herdogr-app.md` (Chinese); ask the owner before
    dropping an iOS feature.
12. **Local releases and installations use `tools/release-macos.py`, never a manual install.** When the owner asks for a local release or a package
    ("rl", "make a release"), commit your own work first (the script refuses uncommitted changes and `--allow-dirty`),
    then run the script from anywhere. It builds the script worktree's branch through the configured build queue. An
    optional `--commit <hash>` selects an ancestor of that branch; otherwise its captured HEAD is used. It checks the
    complete commit and release profile in the bundle, makes a private copy, writes a zip in `out/release/` and replaces
    `/Applications/Dogr.app` with rollback if verification fails. It returns at once with the log path
    (`out/release/release-<time>-<commit>.log`) and starts a detached worker that shows macOS notifications when it
    starts, fails or is ready. **Once it reports a successful start, tell the owner it started and give the log path, then
    return: do not wait for it or poll the log.** For an explicit status or troubleshooting request use `--running`,
    `--wait` or `--stop`; stopping cancels only that release's queue job. The version is in `crates/dogr-app/Cargo.toml` (the owner decides when it changes) and the settings
    page shows it with the commit. Never install over `/Applications/Dogr.app` by another way. Tests:
    `python3 tools/test-release-macos.py`; `shellcheck -s sh tools/*.sh tools/hooks/*` covers the bundle script.
    Public releases on GitHub are rule 13; neither path replaces the installed application by itself.
13. **Public desktop releases use `tools/desktop-publish.py`.** GitHub builds are the default via `--open`, which targets
    the open-source `mithyer/dogr-desktop` repository and orphan `release-feeds` branch without needing a local
    `.dogr-local.json`, implies `--github`, and defaults `--architecture` to all five supported targets: `macos-arm64`,
    `macos-x86_64`, `windows-x86_64`, `linux-x86_64`, and `linux-arm64`. When the owner explicitly asks for a local macOS
    build and publication, follow the signed and notarized local procedure in `docs/direct-release.md` ("Local macOS
    release"). Never replace its checks with a manual upload.
    The Windows target is `windows-x86_64` (`windows-2022`, unsigned portable ZIP via `tools/windows_package.py`) and the
    Linux targets are `linux-x86_64` (`ubuntu-22.04`) and `linux-arm64` (`ubuntu-22.04-arm`, portable `.tar.gz` via
    `tools/linux_package.py`). Windows and Linux releases currently act as previews (written to `download/<target>.json`
    on `release-feeds`, prerelease when published standalone); `publish.prerelease` governs the macOS targets (a unified
    release is marked `latest` only when `publish.latest` is true, and the tool accepts that only together with
    `prerelease: false` and a signed macOS target in the selection). Omit `--publish` to run a dry-run
    build that saves seven-day workflow artifacts only. Keep the registered workflow filename
    `.github/workflows/macos-publish.yml`.
    When the owner asks to publish to GitHub without specifying a local build, run this from the worktree whose branch
    is to be published:

    ```text
    python3 tools/desktop-publish.py package --open --publish
    ```

    Pass `--architecture macos-arm64,macos-x86_64` (or any comma-separated subset of the five targets) when only specific
    platforms are requested.

    - **What it does.** It builds nothing locally and sends no credentials. It dispatches
      `.github/workflows/macos-publish.yml` in `mithyer/dogr-desktop`: one `macos-26` job per macOS architecture builds a
      thin package, signs it with the Developer ID certificate, notarizes it and verifies it; `windows-2022` tests, builds,
      and packages `windows-x86_64`; `ubuntu-22.04` and `ubuntu-22.04-arm` run `cargo test --locked --workspace`, build
      `dogr-app` with its embedded `DOGR-BUILD` stamp, and stage portable `.tar.gz` packages. Only after every selected
      target passes local verification and offline `check-credits` does the `publish` job (`ubuntu-24.04`) create **one
      unified draft GitHub Release** for `--tag` (marking the exact verified source commit SHA), upload all selected
      packages and `SHA256SUMS`, download and byte-verify every uploaded asset, publish that release, and write
      `update/<target>.json` (for stable macOS targets) and `download/<target>.json` (for Windows/Linux targets) to the
      orphan `release-feeds` branch (creating the orphan branch automatically if missing). `--tag <tag>` (for example
      `v0.3.0`, requires `--publish`) sets the tag; otherwise one is generated from version, commit, and run.
    - **Publish workflow: stable vs preview (owner's decision of 2026-12-22).** Whenever the owner asks to publish to
      GitHub, there are two channels: **stable** and **preview**. If the owner says only "publish" without specifying
      which channel, ask first rather than guessing. Every publish still runs **Rule 14** (submodule release-order
      check) and `python3 tools/macos-preview.py check-credits` before pushing or dispatching. Unless specific targets
      are named, default to all five targets (`--open`); note that a **stable** release must include signed macOS
      targets (unsigned-only selections are forced to preview by `release_is_preview`).

      Determine the current cycle state by comparing `V` (`crates/dogr-app/Cargo.toml`) against `max_stable` (the
      highest version across all selected targets' stable feeds on `release-feeds`: `update/macos-arm64.json`,
      `update/macos-x86_64.json`, `download/windows-x86_64.json`, `download/linux-x86_64.json`,
      `download/linux-arm64.json`):
      - **Currently stable (`V <= max_stable`):**
        1. **Publish stable:** ask the owner for the new version number (normally `+0.0.1`), bump `Cargo.toml`,
           `Cargo.lock` (`cargo update -p dogr-app --offline`), and only the two affected fingerprints in
           `resources/third-party-notices.json` (`cargo_lock_sha256` and `workspace_manifests_sha256`), verify with
           `python3 tools/macos-preview.py check-credits`, commit `chore(repo): bump version to <new>`, push `main`,
           and dispatch the stable release (`prerelease: false`, `latest: true`, `--tag v<new>`).
        2. **Publish preview:** ask the owner for the new version number (normally `+0.0.1`), bump and commit the same
           way, push `main`, and dispatch a preview (`prerelease: true`, `latest: false`); CI automatically assigns
           `preview.1` in `preview/<target>.json`.
      - **Currently in preview (`V > max_stable`):**
        1. **Publish stable:** keep the current `V` (no version bump). When the working tree is clean and checks pass,
           push `main` directly (reporting the pushed commit range) and dispatch the stable release
           (`prerelease: false`, `latest: true`, `--tag v<V>`).
        2. **Publish preview:** keep the current `V` (no version bump). When the working tree is clean and checks pass,
           push `main` directly (reporting the pushed commit range) and dispatch a preview (`prerelease: true`,
           `latest: false`); CI automatically increments `preview_build + 1` in `preview/<target>.json`.
    - **Before running.** (1) Commit: the script refuses a checkout with uncommitted changes, and builds the checked-out
      branch and commit (`--ref` and `--commit` select others). (2) The commit must be on GitHub: the script refuses when
      `origin/<branch>` does not point at it. Under an explicit publish request above, pushing a clean `main` is
      authorized once checks (and any version prompt) pass; never force-push. (3) The workflow must exist on the
      default branch (`main`). (4) Read the stable feed versions before deciding the state above:

      ```text
      for f in download/windows-x86_64.json download/linux-x86_64.json download/linux-arm64.json update/macos-arm64.json update/macos-x86_64.json; do
        echo "$f: $(gh api "repos/mithyer/dogr-desktop/contents/$f?ref=release-feeds" --jq .content | base64 -d | python3 -c 'import json,sys;print(json.load(sys.stdin)["version"])')"
      done
      ```

      **Preview releases** (`prerelease: true`, or unsigned-only selections such as `--architecture windows-x86_64`)
      never touch `update/<target>.json` or `download/<target>.json`. They write `preview/<target>.json` on
      `release-feeds`, keeping `version` as the plain `X.Y.Z` base version from `Cargo.toml` (so existing updaters,
      Windows `VersionInfoVersion`, and macOS `Info.plist` stay valid) while recording an auto-incrementing
      `preview_build` and `display_version` (`<version>-preview.<N>`) per `(target, version)` (resetting to `1` when
      `version` moves up; refusing a `version` lower than the preview feed's current base version). Multiple previews
      can therefore ship at the same `Cargo.toml` version without blocking or colliding with the stable release of
      that version.
    - **Preview or stable** is decided by `publish.prerelease` in `.dogr-local.json` when present (or `true` when omitted
      in pure `--open` mode without a config; pass `--config` to select stable `prerelease: false` for one run without
      changing shared defaults). A stable macOS release updates `update/<target>.json` on `release-feeds` (which the
      in-app updater reads from `mithyer/dogr-desktop` `release-feeds`, `docs/design.md`, "Looking for a newer Dogr").
      **`latest` is not automatic:** the unified release is marked latest only when `publish.latest` is `true`, and the
      tool refuses `latest: true` together with `prerelease: true`. The shared configuration stays `prerelease: true`,
      `latest: false`, so a preview can never become a stable release by accident. For a stable release make a one-off
      file and pass it with `--config` (the shared file is not changed; the windows and linux files in the same
      release are unsigned portable archives and are published as part of that stable release):

      ```text
      python3 -c "import json;d=json.load(open('.dogr-local.json'));d['publish'].update(prerelease=False,latest=True);json.dump({'publish':d['publish']},open('/tmp/dogr-stable.json','w'))"
      python3 tools/desktop-publish.py package --open --publish --config /tmp/dogr-stable.json --tag v<version>
      ```
    - **After a stable release starts (post-release watcher hook, 2026-12-22).** Do not wait or poll inside the
      conversation. Instead, when `DOGR_LOCAL_NOTES` configures a post-release watcher script for this machine, prepare
      the 12-language What's New entry for the dispatched version (summarizing commits since the previous stable tag)
      into a staged JSON file and launch that detached watcher immediately with the new GitHub run id and staged notes
      file. Once the run succeeds and the public release and all five stable feeds are verified, the watcher updates
      the site's What's New data, runs its site tests, creates a local commit (never pushing the site repository),
      deploys the site, verifies live endpoints, and notifies the owner. Report the GitHub Actions run URL together with
      the watcher's log/status command, then return. If no watcher is configured on this machine, remind the owner of
      the manual `dogr.dev` follow-ups printed by `tools/desktop-publish.py` (`stable_follow_ups`).
    - **After a preview release starts** it prints `GitHub build started: <run URL>`. Tell the owner and give the URL,
      then return: do not start a site watcher and do not wait for or poll the run (the same as rule 12). For an
      explicit status request use `gh run view <id> -R mithyer/dogr-desktop`. If the script says "dispatch was not
      confirmed", look at the Actions list before trying again, as a run may exist.
    - **Credentials.** macOS signing and notarization use Actions secrets (`DOGR_SIGN_P12_BASE64`, `DOGR_SIGN_P12_PASSWORD`,
      `ASC_NOTARY_P8_BASE64`, `ASC_NOTARY_KEY_ID`, `ASC_NOTARY_ISSUER_ID`). On open-source `mithyer/dogr-desktop`, `publish`
      uses the workflow's scoped `secrets.GITHUB_TOKEN` (`contents: write`, granted only to the `publish` job after all builds
      pass; optional `DOGR_PUBLISH_TOKEN` is used only when targeting a separate override repository). Local signed macOS
      releases use the login keychain and temporary API key removed afterward (`docs/direct-release.md`). Never print,
      commit, or paste credentials (rule 4).
    - **When part of it fails.** A failed build or check for any selected target stops all publication. If a release became
      public but writing `release-feeds` failed, complete the feeds with `python3 tools/desktop-publish.py feed --tag <tag> ...`
      (same arguments as publish; writes only feed metadata).
    - **Local public macOS release.** When the owner explicitly asks for it, build both macOS architectures from the
      same clean commit in the external build worktree under its lock, package, sign, notarize and verify them with
      `tools/desktop-publish.py`, and publish with that tool as described in `docs/direct-release.md`. Use the owner's
      chosen stable or preview channel, and do not change the shared configuration to select it. A local release never
      installs over `/Applications/Dogr.app`. An explicitly authorized ad-hoc Apple Silicon preview follows
      `.github/workflows/macos-arm64-preview.yml` and `docs/direct-release.md`. Intel execution was verified on Intel
      macOS hardware on 2026-12-11 (`docs/design.md`), while signed release Gatekeeper verification on Intel stays tracked
      in `docs/direct-release.md`.
    - **Notices.** Public packages include the offline `Third-Party-Notices.html` beside and inside the app (and `LICENSE`
      in Linux `.tar.gz` archives); `tools/third_party_credits.py` checks the reviewed inventory in
      `resources/third-party-notices.json` against locked dependencies across all five targets (`aarch64-apple-darwin`,
      `x86_64-apple-darwin`, `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`), native build
      inputs and bundled licenses. Do not bypass `check-credits`: review and update the notices when those inputs change.
      The owner accepted the unresolved Apple SDK-derived binding question for previews; this is not legal clearance (see
      `docs/direct-release.md`).
    - Tests: `python3 tools/test-desktop-publish.py`, `python3 tools/test-macos-notarized.py`,
      `python3 tools/test-macos-preview.py`, `python3 tools/test-third-party-credits.py`,
      `python3 tools/test-windows-package.py`, `python3 tools/test-linux-package.py`.
14. **Release the submodules first, in a fixed order (owner's decision of 2026-12-19).** A desktop release (rule 12 or 13) ships
    whatever `dogr-shell/` and `dogr-backend/` point to, and the app recommends the dogr-backend version that
    `dogr-shell/src/tested.rs` (`TESTED`) names. So before any desktop release, compare the `main` of `dogr-shell/` and the `master` of
    `dogr-backend/` with the last release of each (`git log <last tag>..HEAD`), tell the owner what has moved, and when something has,
    go in this order, one step at a time, each after the previous one is public:
    1. **dogr-backend** (only when it moved and the change is meant to ship): follow its own `AGENTS.md` (CHANGELOG section, then
       `just release-prepare <version>` and `just release-publish <version>`) and wait until the GitHub release of that tag exists with
       its files. Its tests that start a core must run with the build on the internal disk (`CARGO_TARGET_DIR=/tmp/dogr-bk-target`),
       because on a build kept on a separate volume macOS asks a question nobody sees and every such test fails (`docs/design.md`,
       "Why dogr-backend's own integration tests failed on this Mac").
    2. **dogr-shell, the recommended backend**: only after step 1, point `TESTED` in `dogr-shell/src/tested.rs` (and the
       `relation_to` tests in the same file) at the new dogr-backend release. Never name a version that has no published release: the
       app would offer an update that cannot be installed.
    3. **dogr-shell, the release**: bump its version by 0.0.1 (both `Cargo.toml` files and its `Cargo.lock`) unless the owner names
       another number, run its gates (`cargo fmt --all --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`,
       `cargo test --locked --workspace`), commit, and push `main`. A tag only when the owner asks.
    4. **dogr-desktop**: only now move the gitlinks, let `Cargo.lock` follow the new dogr-shell version, renew the fingerprints in
       `resources/third-party-notices.json` (what the check allows is in `docs/direct-release.md`; never change a hash just to
       pass), commit, and run rule 12 or 13.
    A step with nothing new is skipped (only dogr-shell moved: start at step 3). Pushing any of these repositories, tagging, and
    publishing are the owner's decisions (rule 2): ask once for the whole sequence, and stop and report when a step fails instead of
    continuing with the later ones.

## Safety when testing

- Never stop, restart or send keys to a herdr-core session or an app of the owner that is already running (the
  `default` session, Herdr.app). Use an isolated core session with scratch `XDG_*` directories and an isolated app
  home (`HC_SESSION`, `HERDR_APP_HOME`), and stop what you started.
- **Where live checks run is a local note** (see "Local environment notes"). Anything that needs a running herdr-core,
  a Rex server, an SSH machine or the app's window (the `#[ignore]` live tests, `cargo run -p dogr-app`, a look at the
  settings page or a reminder) may be assigned to a particular host by the local notes; the owner may keep that host
  off the machine you are editing on. When the notes name one, run those checks there, cross-build instead of
  compiling on it when the notes say so, apply every isolation rule of this section on that host too (scratch session,
  scratch `HOME` and `XDG_*`, `DOGR_SESSION=scratch`, `DOGR_CONFIG_DIR`), and stop and remove what you started (compare
  `ps` before and after). If that host cannot be reached, say so and report the check as not done; do not fall back to
  the owner's own computer without asking. Without local notes, run live checks on your own machine in an isolated
  scratch session as described here. Offline checks (`cargo fmt`, `clippy`, `cargo test --workspace`) run anywhere.
  Report where a check ran (the host's name or "offline").
- **Look at the window and drive it yourself; do not ask the owner to watch a screen.** When the local notes name a
  check host, read them for how its window is seen and clicked (screenshots and input delivered over SSH by
  `agent-desktop`). The window is drawn by GPUI and has no accessibility tree, so work by screenshot and coordinates:
  crop a whole-display picture to the window's rectangle so that a picture pixel is a window point, click with a real
  (headed) pointer, press keys one at a time, and take a new picture after every action because a delivered click is
  not a verified one. Use a release build for window checks. Only what a screenshot cannot show (system dialogs,
  the real keyboard feel, hardware details) is handed to the owner.
- Never run a bare herdr-app binary (no arguments) with the real home: it opens a second window on the owner's real
  setup. Dogr Desktop (`cargo run -p dogr-app`) connects to the owner's own core by default (since 2026-11-29: the
  session `default`, or the session name saved in the settings), which attaches to and resizes real terminals. A run
  that is not meant to touch it must set `DOGR_SESSION=scratch` (its own scratch core session, `IsolatedSession`,
  removed on exit), or scratch `HOME` and `XDG_*` folders, which move the core's sockets and state so that even the
  `default` session is a scratch one. `DOGR_SESSION=default` (or a session name) selects that session of the own core.
  Never run the app without one of these unless the owner asked for it.
- The settings page saves to `settings.json` in the settings folder (`DOGR_CONFIG_DIR`, else the OS's own place:
  `~/Library/Application Support/dev.dogr.desktop` on macOS). A test must set `DOGR_CONFIG_DIR` to a scratch folder so
  the owner's real settings are never read or written (a fresh folder means the owner's real core, see above), and
  must never press "Restart now" without `DOGR_SESSION=scratch` (or scratch `HOME`/`XDG_*`) set. The restart passes the
  environment on, so with those variables it stays on a scratch session.
- `ssh` ignores `$HOME` (it reads the account's real `~/.ssh` through the password database), so a scratch core still
  uses the owner's `known_hosts` and keys. A test that adds an ssh machine must use a scratch `sshd` on a spare port
  (own host key, `AuthorizedKeysFile` in a scratch folder, `SetEnv` for `PATH`, `HOME` and `XDG_*`, and a scratch
  `--session`), back up `~/.ssh/known_hosts` and `known_hosts.old` first and restore them after, and stop the remote
  session (`hc server stop` with the same scratch variables).
- Never type into a shell that runs with the real `HOME`: the keys recall and run commands from the real history.
  Give test shells a scratch `HOME` with an empty `.zshrc`.
- Do not start or pair with a real coding agent without the owner's permission. Use scripted fixtures or pi in an
  isolated session, as the parent repository describes.

- Live checks that start a core are `#[ignore]` tests that build their own isolated session
  (`crates/dogr-hc/tests/live.rs`: `HC_SESSION=test-<pid>`, scratch `XDG_*`, `HOME` and `ZDOTDIR` under
  `/tmp/dogr-hc-test-<pid>`, removed on exit). Run them with
  `cargo test -p dogr-hc --test live -- --ignored --test-threads=1` (one thread: all tests of a process share one
  session name), and compare `ps` before and after: the owner's processes must be the same.
  `tools/check-core-update.py --live` does all of this for a new herdr-core release.
## Reference projects (local clones, read only)

The `herdr-app`, `herdr-core` and `gpui-kit` projects are used as references. Where the owner keeps clones of them is a
local note (see "Local environment notes"). Those clones may be behind upstream; do not change them from here.
