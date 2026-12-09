# Handoff: choosing a backend when a machine is created (milestone M5)

> **Status, 2026-12-09: done, kept as a record.** The owner's decisions A to D (section 5) were made the same day, and the
> work of sections 4 and 6 was built and checked: the results are in `docs/design.md`, "Backend choice when a machine is
> created". Sections 2 and 3 describe the state before the work (no Rex code in the desktop, the library branches not
> pushed, the pin on a diverged branch); that state no longer exists: the library branches are merged into its `main`
> and pushed. Sections 7 to 9 (safety, facts, rollback) still hold. What is still open is in the design page, not here.

Written 2026-12-09 for the next agent. It says what is finished, what is not, where the code is, what the owner still has
to decide, and how to work safely. Read it with `AGENTS.md`, `docs/dogr-shell-integration.md` (how the desktop came to
use the library) and `dogr-shell/docs/design.md` (sections 6 to 8, 11, 12 and 14; decisions D9 to D27).

## 1. The goal

The owner wants two things (design section 1 of the library):

1. In Dogr Desktop, when a person creates a machine, they can choose the **base**: herdr-core (what the app uses today) or
   Rex. The UI above the choice is the same for both.
2. The library's command-line tool, `dgr`, measures the supported bases against each other. **Goal 2 is done** (M4, see
   section 2). Goal 1 is M5 and is the work of this handoff.

M5 gate (library design, section 14): *one machine of each backend works in the same UI.* M5 also needs the client to read
the `Restore` item that Rex sends before live output.

## 2. State on 2026-12-09

| Area | State |
|---|---|
| Library `dogr-shell` (public repository `mithyer/dogr-shell`) | M1 to M4 done: model, herdr-core adapter and services, Rex adapter (control, world watch, attachments with snapshot restore item, input, resize, size ownership), Rex over SSH (system `ssh`, one forward of the server socket), the `dgr` tool with `info`, `world`, `watch`, `bench run`, `bench compare`. Tests, clippy and fmt pass. |
| First benchmark numbers | `dogr-shell/docs/design.md` section 12.4 (local socket, release build, Apple M3, one run each). Both backends are about 1 ms to first byte on an empty terminal; with history they do different work (Rex's snapshot grows with scrollback and cannot be limited). |
| Desktop side of M5 | **Not started.** The window knows only herdr-core. No Rex code, no `Restore` handling, no backend choice. |
| Snapshot restore spike (M3 gate, desktop test tree) | **Not done.** The restore was proved by a C program against real captures (`dogr-shell/docs/rex-live-research.md` section 3), not by a Rust test in this repository. |

### Repository and branch state (the trap to read first)

| Fact | Detail |
|---|---|
| The desktop pins the library at | `a313cfc` ("feat(live): share the terminal calls of both backends as the Live trait", decision D28), branch `desktop-integration` of `dogr-shell`; it is `ed4acd8` ("Merge branch 'rex-adapter' into desktop-integration", which contains `rex-adapter` up to `962d131`, M4 finished) plus that one commit. Moved on 2026-12-09 (step 1 of M5); the pin before it was `ed4acd8`, and before that `337beb6`. |
| The library work of M4 is on | branch `rex-adapter`, tip `962d131`, which `ed4acd8` contains. A later commit on `rex-adapter` is not in the pin until the next merge (a merge commit, never a rebase). The desktop's `git status` shows `dogr-shell` as modified while the library checkout is on `rex-adapter` and not at the pin. |
| What `origin` (GitHub) has | `main` at `ac8141e` and `rex-adapter` at `9c3a538`. **Neither `a313cfc`, nor `ed4acd8`, nor `337beb6`, nor `cdb42fe`, nor the 11 newest `rex-adapter` commits are on GitHub.** |
| Consequence | A fresh clone, or a `git worktree` of the desktop followed by `git submodule update --init`, **cannot fetch the pinned library commit**. Work in the main checkout, or fetch from it by path: `git -C dogr-shell fetch <main checkout>/dogr-shell rex-adapter desktop-integration`. Pushing is the owner's decision (rule 2); ask before pushing anything, and never force-push. |
| Desktop branch | The M5 work is done on branch `dogr-shell-migration`, in the worktree `~/.herdr/worktrees/dogr-desktop/dogr-shell-migration` (the same one as M2e; this row used to say not to reuse it, which stopped being true when `main` was moved forward from it). `main` of the desktop repository is moved only by a fast-forward from that branch (`git merge --ff-only dogr-shell-migration`), so the two never differ by anything but unmerged steps. |

The first step for M5, merging `rex-adapter` into `desktop-integration` and moving the desktop's pointer, was done on
2026-12-09 at the owner's request: the library's checks and this repository's checks passed, and the desktop's `Cargo.lock`
did not change, because the desktop still turns the `rex` feature off. The owner's rule for later updates: when
`rex-adapter` has new commits, merge them again (a merge commit, never a rebase, so a pinned commit stays valid), then move
the pointer with `chore(repo): update dogr-shell`. Library decision numbers moved with this merge: the Rex snapshot limits
are D27 (the library's D25 is now Rex over SSH).

## 3. Where things are

### Library (read these before designing)

| What | Where |
|---|---|
| One reference of **both backends behind one trait**, including starting a shell and attaching | `dogr-shell/cli/src/live.rs`: trait `Live` (`kind`, `route`, `watch`, `start_shell`, `attach`, `stop_terminal`, `close`), `HerdrLive`, `unix::RexLive` (`open_unix`, `open_ssh`). This is the pattern to follow, or to promote (decision A). |
| Rex connection and world watch | `dogr-shell/src/rex/` (`RexConnection`, `OpenOptions`, `Watch`, `open_over_ssh`, `SshTunnel`, `RemoteSocket`). Mapping of a Rex session, window and block to `World`: `src/rex/mapping.rs`. |
| Terminal stream items | `dogr-shell/src/stream.rs`: `StreamItem::{Restore, Output, Resize, Theme, InputFailed, Exited, Ended}`; `Restore` is a libghostty snapshot (`RestoreFormat::GhosttySnapshot { version }`). Attachments, input, resize, size ownership: `src/attachment.rs`. |
| Capabilities | `BackendInfo` and `Capability` in `src/model/`. The rule is the same as in Collie: **decide what the UI may do from capabilities, never from the backend's name.** |
| What the library says about Rex | `dogr-shell/docs/design.md` sections 6.2 (snapshot and APC), 6.3 (input, UTF-8 only), 6.4 (resize and ownership), 8 (transports), 10 (verified Rex facts); decisions D11, D22 to D27; open questions Q1, Q2, Q6, Q7, Q11 to Q14. |
| Scratch instances for tests | `dogr-shell/cli/src/instance.rs` (`Scratch::start_herdr`, `start_rex`, `shutdown`) and the live tests in `dogr-shell/tests/` and `cli/tests/`. |

### Desktop (what the change touches)

| Concern | File |
|---|---|
| One herdr-core connection and its follow-up: `Backend { connection, feed, first, documents, scratch, versions }` | `crates/dogr-app/src/session.rs` |
| How the window reaches the core (`hc connect`), the core check, the follow-up, adding and removing machines | `crates/dogr-hc/src/link.rs`, `compat.rs`, `feed.rs`, `machines.rs` (`AddRequest`, `add_machine`, `add_command`) |
| One attachment per terminal and the pump that moves its blocking stream into the window | `crates/dogr-app/src/core_io.rs`, `pump.rs` |
| The add-machine page | `crates/dogr-app/src/add_panel.rs` (and `setup.rs`, `ui/setup_area.rs` for the install page) |
| Names of machines and panes in the saved file, `workspace.json` version 2 | `crates/dogr-app/src/identity.rs`, `store.rs`, `store/` |
| The model that merges worlds, groups, cards, urgency | `model.rs`, `world_view.rs`, `groups.rs`, `workspaces.rs` |
| The terminal screen state (libghostty) and its drawing | `crates/dogr-term/src/vt.rs`, `view.rs`, `paint.rs`; keys and mouse bytes: `keys.rs`, `input.rs` |
| The library dependency | `Cargo.toml` line 17: `default-features = false, features = ["herdr"]`; M5 needs `"rex"` too. |

## 4. What M5 has to do

A machine today means "a machine that the local herdr-core knows" (herdr-core keeps the registry, `machine.add`, and
reaches remote machines itself). A Rex machine is different (library Q2, answered 2026-12-08): **a Rex server does not proxy
other servers; the client connects to each one itself.** So a Rex machine is one endpoint (a local socket, or an SSH
target) that the **desktop** must remember and connect to, and the window will hold more than one connection.

| Part | Work |
|---|---|
| A backend choice in the add page | The page offers the base, then the fields that base needs: herdr-core (SSH target, name, session, `via`, today's fields) or Rex (a local server, or an SSH target; the tool never starts a Rex server, D25). |
| A record of Rex machines | `workspace.json` has no place for a machine that the core does not own. Add one (version 3, read version 2 as before) with the backend, the address, the name. The id of a Rex machine is its `host_id` (library Q12), not the endpoint. |
| A second connection kind in the session | One Rex `Watch` per Rex machine beside the herdr-core feed; their worlds are merged by the model. The identity module already names machines as text keys (`local-core\|<id>`); Rex gets its own scope. |
| `Restore` in the terminal | `dogr-term` must restore a snapshot with libghostty's `ghostty_snapshot_decoder_*` (bindings come from the allow-list in `crates/ghostty-sys/build.rs`; `vendor/ghostty/include/ghostty/vt/snapshot.h`), keep the continuation (`RETAIN_CONTINUATION`), then feed the output that follows. A bad snapshot must be refused cleanly (750 damaged ones were in research). This is also the offline restore spike of the M3 gate. |
| Input to Rex | UTF-8 text through `terminal.write` only (D11, Q9: no binary-safe route). Keys, paste and mouse bytes from `keys.rs` and `input.rs` must be checked; a legacy mouse report with a high byte is rejected by Rex. The library reports `Unsupported` and counts rejections; the UI must not pretend it was sent. The `input_integrity` benchmark is M6 and has not been run. |
| Size | Rex needs an explicit claim (`claim_size`, D24); herdr-core's newest viewer leads. `size_note.rs` ("another window sets this terminal's size") must be driven by the backend's capability, not its name. |
| Colours | The Rex server answers colour queries itself from the theme the client sends with `set_theme` (Q13). The client must send its theme, and must not send automatic terminal replies to a Rex program (Q11). |
| Layout, tabs, splits | herdr-core's client owns layout documents; Rex owns its own (library Q1, open). Start read-only for Rex layout and gate editing (`split.rs`, `reorder.rs`, drag) by capability. |
| Notifications, "unseen", agent dots | They read pane facts (`facts.rs`); Rex gives title, directory and program status through the stream (OSC 0/2, 7, 7501) and pull methods (library Q10). Check what `notify.rs` and `agent_dots.rs` need. |

## 5. Decisions the owner must make before coding

Ask with one `ask_user_question` call (the owner's rule: every option with its reason, advantages and disadvantages).

| # | Question | Options |
|---|---|---|
| A | Where does the common terminal-backend trait live? | **1. Promote a small trait from `cli/src/live.rs` into the library** (kind, watch, start a shell, attach, stop, close). *For:* one definition; the benchmark and the desktop run the same calls, which keeps goal 2 honest. *Against:* a public API commitment before the first tag (D20 allows breaking changes before 1.0, so the cost is moderate); herdr-core has many services Rex lacks, so the trait must stay small. **2. A private enum in the desktop** (`Backend::{Herdr, Rex}`). *For:* fastest, no API promise. *Against:* a second copy of what `Live` does; the benchmark and the desktop can drift. Recommended: 1, kept to the six calls above, with herdr-only services behind capabilities. |
| B | How much of a Rex machine does version 1 do? | **1. View, attach, type, resize, start and close a terminal.** *For:* matches the M5 gate and the verified library; small. *Against:* no tab or split editing on Rex yet. **2. Full parity with herdr-core layout editing.** *For:* identical UI. *Against:* needs a layout-ownership decision (Q1) and Rex layout calls that were only read in M1 to M4; large and unverified. Recommended: 1. |
| C | Where are Rex machines stored? | **1. `workspace.json` version 3** (the desktop's own file). *For:* one place, works without Rex's own configuration. *Against:* a format bump (with a v2 reader and a backup, as in M2e). **2. Rex's own host list as the source** (import only, library Q2 note). *For:* nothing new to store. *Against:* not every Rex install has one, and it is not the client's data. Recommended: 1, with the host list as a later import. |
| D | How are the library commits published? | **1. The owner pushes `rex-adapter` and `desktop-integration`** (or merges to `main`). *For:* worktrees and CI can fetch the pin. *Against:* it publishes work in progress of a public repository. **2. Keep it local and work in the main checkout only.** *For:* nothing published. *Against:* no worktree isolation, and any other clone fails to build. |

### Owner's answers, 2026-12-09

| # | Answer | Note for the next step |
|---|---|---|
| A | 1: promote the small trait into the library. | Keep it to the six calls; herdr-only services stay behind capabilities. |
| B | **2: full parity with herdr-core layout editing** (the recommended option was 1). | Q1 (who owns the layout) is still open and the Rex layout calls were only read in M1 to M4. Do the layout work last, behind a capability, after trying the calls on a scratch Rex and answering Q1 with the owner. |
| C | 1: `workspace.json` version 3. | Keep the version 2 reader; back the file up first. |
| D | 1: the owner pushes `rex-adapter` and `desktop-integration`, or merges to `main`. | Never push from here. |

## 6. Suggested order

1. Owner decisions A to D. Merge and move the pointer (section 2). Run the library's checks and this repository's
   (`cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`).
2. If A is 1: add the trait to the library with tests, switch `cli/src/live.rs` to it, keep the benchmark's records
   unchanged (run `dgr bench run echo-latency --backend rex` before and after; the schema must not change).
3. Offline restore spike in `dogr-term` (synthetic snapshot built by a fixture helper; no Rex bytes in the repository, library Q6).
   Cases: alternate screen, Unicode, scrollback, a non-ground parser continuation, a kitty image, a bounded decode, a
   refused damaged input.
4. Desktop: the Rex connection beside the core's, merged world, `workspace.json` v3, the add page, the terminal on `Restore`.
5. Live check in the isolated session with a scratch Rex and with scratch herdr-core in the same window (section 7).
6. Update `docs/design.md` (rule 11), the library's `design.md` status lines, and the library's README if the trait is
   public.

## 7. Safety and how to run things

- **Never touch the owner's running herdr-core (`default` session), Herdr.app or any running Rex.** Every run of the app
  that is not meant to touch them sets `DOGR_SESSION=scratch` and `DOGR_CONFIG_DIR=<scratch folder>`; never press
  "Restart now" without it (rule in `AGENTS.md`, "Safety when testing").
- Library live tests and the benchmark start their own scratch instances. They need two programs:

  ```sh
  export DOGR_SHELL_HC=/Users/ray/.local/bin/hc
  export DOGR_SHELL_REX="/tmp/dogr-rex/app/Rex Server.rex/Contents/MacOS/rex"   # extracted Rex 1.0.1, not installed system wide
  cd dogr-shell
  cargo test --locked --workspace
  cargo test -p dogr-shell-cli --test live_cli --test live_bench -- --ignored --test-threads=1
  cargo test --test rex_live --test herdr_live -- --ignored --test-threads=1
  ```

  `/tmp/dogr-rex` may be gone after a restart: ask the owner where the Rex app is; do not run `rex server install`; a
  test passes `-S` explicitly and sets `REX_AUTOSTART=0` (library Q5).
- Compare `ps` before and after live runs: the owner's processes must be the same. After the M4 runs the count was 16 before
  and 16 after.
- SSH tests use a scratch `sshd` on a spare port and must keep `~/.ssh/known_hosts` and `known_hosts.old` unchanged (checksums
  `f3013dca5d01253cc9a4aa48d1ad7a7a` and `56543376bc3fc1d93b41a7b62f6c3762` on 2026-12-09).
- Build only with `cargo` (rule 8). Output goes to the external build disk through `tools/install-external-target.py`; a
  new clone or worktree needs it run once. A disk that is not mounted makes `cargo` fail, by design.
- Comments and commit messages are English; `tools/install-hooks.sh` once per clone. Commit at sensible points; do not push.

## 8. Facts that save time

| Fact | Source |
|---|---|
| Rex allows one data connection per client and terminal. Attaching again right after a close can be refused with `Conflict` for a moment; the benchmark repeats and counts it (`attach_conflicts`). Seen once in about 100 runs, cause unverified. A desktop that closes and reopens a pane quickly should expect it. | `dogr-shell/docs/design.md` 12.3 rule 8, 12.4 |
| `history_lines` does not apply to Rex: the snapshot carries the server's whole scrollback (about 96 000 rows at most). | library 6.2 |
| `Resize` items reach a herdr-core attachment only if it is an observer that asked for them; the desktop's controlling attachment never gets one. Rex always sends them. | library 6.4, benchmark 12.2 |
| A Rex machine's stable id is `host_id` from `server.status`; `instance_id` changes at every start. | library Q12 |
| Rex keeps title, directory and program status inside the terminal stream; "waiting" is OSC 7501 state `blocked`. | library Q10 |
| Rex over SSH: `rex server status --json` on the far side gives the socket; one `ssh -L` forwards it for control and data; the library never starts a server. | library D25, `src/rex/tunnel.rs` |
| Rex is closed source: no recorded Rex traffic may be committed (library Q6). | library Q6 |
| Not measured at all: SSH latency, flood, reconnect, many panes, memory, slow consumer. They are M6. | library 12.2 |

## 9. Rollback

Nothing in M5 changes the owner's herdr-core, its sessions or `workspace.json` version 2 until the desktop writes version 3:
back the file up first (as M2e did with `workspace.v1.json`), keep the reader of version 2, and to undo, stop the app, put
the backup back as `workspace.json` and run a build from before the merge. The library branches are local; resetting the
pointer in this repository to `337beb6` restores the previous build.
