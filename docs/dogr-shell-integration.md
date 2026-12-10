# Moving the desktop onto dogr-shell (milestone M2e handover)

Written 2026-12-08, revised the same day after the owner's decisions (section 7). For whoever does the work in
`dogr-desktop/`. The library's own design is `dogr-shell/docs/design.md` (sections 8, 9 and 14 matter most); this page
says what to do on the desktop side and in what order. Everything here is checked against the code of both
repositories on that date.

## 1. Verdict

> **Status, 2026-12-08: M2e is done.** The window runs on the library's types with no facade, the gate of section 2 is met, and the results are in `docs/design.md` ("The window runs on the library"). The rest of this page is the plan as it was written; read it as history.

The herdr-core adapter of the library is complete enough to start moving the desktop onto it. Four limits:

| Question | Answer |
|---|---|
| Can the desktop use the library now? | Yes, for herdr-core. The library has the connection, the attachment (stream, input, resize, ownership), the services (documents, machines, exec, terminal run/kill/label, file put) and the watch (world plus named documents). 130 tests pass in its workspace. |
| Has the library ever talked to a real core? | **No.** Every library test runs against a scripted fake core (`dogr-shell/tests/common`). There is no `#[ignore]` live test yet. The first step below closes that gap, before the desktop depends on it. |
| Can a machine be created with a choice of backend (goal 1)? | Not yet. That is M5 and needs the Rex adapter (M3, M4). M2e only moves the existing herdr-core code onto the library and must not change what the person sees. |
| Can `dogr-shell` benchmark backends (goal 2)? | Not yet. The `bench` crate is a skeleton; scenarios arrive with M4 and M6. M2e does not need it. |

State at the time of writing:

| Item | Value |
|---|---|
| Library commit | `ac8141e` on `main` of `dogr-shell`, **pushed** to `origin/main` on 2026-12-08 |
| Library tests | 130 pass (`cargo test --locked --workspace` inside `dogr-shell/`) |
| `hc` on this machine | 0.1.23 (`~/.local/bin/hc`) |

## 2. M2 gate: what is done and what is left

The gate is the list in `dogr-shell/docs/design.md` section 14, row M2.

| Gate item | State | Where it is handled |
|---|---|---|
| Inventory of section 9 complete, signatures are types | Done | Library |
| `NOTICE` in place, no private dependency | Done | Library (only `serde` and `serde_json`) |
| Every queue bounded, 32 MiB burst test (D12), cancellable connect and calls | Done | Library, `tests/herdr_wire.rs` |
| Endpoint context and start policy (design section 8) | **Dropped from M2 by the owner's decision of 2026-12-08.** Not implemented (no `EndpointContext`, no `StartPolicy` in `src/`). | The desktop reaches the core through the child process `hc connect`, so it does not need them. They come back with the benchmark tool at M4, with their own live test. Record this in the library's section 14 and in open question Q4 when M2e closes. |
| A live test on an isolated core passes | **Done** (2026-12-08): 7 tests in `dogr-shell/tests/herdr_live.rs`, all pass against herdr-core 0.1.23. | Step P0 |
| The live tests are split (connection parts move, the rest stay) | **Done** (2026-12-08): the library's own are in `dogr-shell/tests/herdr_live.rs`; `crates/dogr-hc/tests/live.rs` keeps the desktop's (screen state, documents, machines, git, worktrees) | Step P4 |
| The desktop behaves as before | **Done** (2026-12-08): speed equal, CPU lower, key paths driven on the Intel test Mac; the numbers and what was not looked at are in `docs/design.md`, "The window runs on the library" | Steps P1 to P3, checked in P4 |
| Moved tests pass | **Done** (2026-12-08) | Step P4 |
| Saved-file migration of section 9.3 | **Done** (2026-12-08): format 2, `workspace.v1.json` kept | Steps P1 and P2 |

## 3. Safety rules for this work

These come from `AGENTS.md` and the parent repository; they are repeated because this work touches the connection
that real terminals use.

- Never stop, restart or send keys to the owner's `default` core or Herdr.app. Run every check on an isolated session.
  The terminal you run in belongs to the owner's `default` session: do not kill, restart or type into it or its neighbours.
- A run of the app that is not meant to touch the owner's core sets `DOGR_SESSION=scratch` and
  `DOGR_CONFIG_DIR=<scratch folder>`. Never press "Restart now" without those.
- Live tests build their own session (`dogr_hc::scratch::IsolatedSession`: session `test-<pid>`, scratch `XDG_*`,
  `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`). Compare `ps` before and after.
- A direct library test must build its environment from a clean map. An inherited `HC_SOCKET` or `HC_SESSION` would
  send it to a real core (your own shell has `HC_SESSION=default`).
- No credentials in code, logs or commits. Everything written in this repository is English.
- Do not push anything. The owner pushes. Do not start or pair with a real coding agent other than pi.

## 4. Strategy (owner's decision: the desktop uses the library types directly)

The end state has no facade. `dogr-app` holds a `dogr_shell::herdr::Connection`, reads a `dogr_shell::World`, and keys
machines and panes by `ScopedMachineId` and `PaneId`. `dogr_hc::Core`, `Stream`, `Watch` and the generic part of
`world.rs` are deleted. The reasons and costs of this choice:

| Aspect | Consequence |
|---|---|
| No throw-away layer, one model | The saved-file migration (section 9.3 of the library design) happens once, together with the switch. |
| One large change | The UI, store, notifications, floats, groups and the card plans all change together. A stream bug and a model bug are hard to tell apart. The guard rails below exist to make that tractable. |
| Review and revert | The work lives on its own branch and is merged as a whole. Commits inside it should compile; where one cannot, the commit message says so. The last commit of the series must pass the whole checklist of P4. |

Guard rails (do these before the switch):

1. **P0 first**: a live test in the library, so the library has met a real core before the desktop depends on it.
2. **A baseline** from the current `main`: the speed of a flood of output and the memory of the process, measured on a
   scratch session with a build of `main` (use the external build queue, `build.sh --commit <hash>`). Without it the
   speed check of P4 means nothing.
3. **Additive foundation (P1)** compiles beside the old code and is tested on its own: connection set-up, error
   conversion, the facts the desktop derives from a library `Pane`, and the saved-file migration. The switch (P2) is then
   mostly mechanical replacement guided by the compiler and by the existing plain-data tests (`workspaces.rs`,
   `groups.rs`, `notify.rs`, `unseen.rs`, `choice.rs`, `hollow.rs`, `store.rs`), which keep their expectations.
4. The plain-data modules already have unit tests: change their inputs to library types and keep every expectation. A
   changed expectation needs a reason in the commit message.

| Phase | Content | Behaviour the person sees |
|---|---|---|
| P0 | Library live test on an isolated core. The dependency line. | None |
| P1 | Additive foundation inside `dogr-hc` and `dogr-app`. | None |
| P2 | The switch: `dogr-app` moves to the library types, the old `Core`, `Stream`, `Watch` and generic `world.rs` are removed. | None; the saved file is migrated once |
| P3 | The services (exec, machines, documents, terminal run/kill/label, file put) go through the library traits. Done together with P2 where the compiler forces it. | None |
| P4 | Tests split, dead code removed, speed compared with the baseline, documents updated. | None |

## 5. Phases

### P0. Library live test and the dependency

1. **Live test in the library** (`dogr-shell/tests/herdr_live.rs`, `#[ignore]`). It builds its own isolated session
   exactly as `crates/dogr-hc/src/scratch.rs` does (the library must not depend on the desktop, so write a small helper in
   `dogr-shell/tests/common`; take the program path from an environment variable such as `DOGR_SHELL_HC`, with no default that could find a
   real session, and build the environment from a clean map). It opens `Connection` over `ChildTransport` running `hc connect`, and checks:
   - the hello, `info()` and the first `Watch` world;
   - `TerminalAdmin::run`, attach, typing a command, seeing its output, resize, detach, `kill`;
   - a document write and read with `compare_set`;
   - a flood of output (a few MiB) in explicit-ack mode: nothing lost and the connection stays usable.
   Stop only what the test started (by process id), and check `ps` before and after. A scripted fake can be wrong about a real
   core in the details this library depends on (the order of frames at attach, `resize` replies, the shape of a
   machine record), so expect to fix library bugs here. Fix them in the library first, each with a fixture.
2. **Dependency.** In the desktop `Cargo.toml` add to `[workspace.dependencies]`:
   `dogr-shell = { path = "dogr-shell", default-features = false, features = ["herdr"] }`, and
   `dogr-shell.workspace = true` in the crates that use it. The library has its own `[workspace]`; Cargo takes a path
   dependency inside the workspace folder in as a member and then stops with "multiple workspace roots found", so the root
   `Cargo.toml` also needs `exclude = ["dogr-shell"]` (found in P0). Its toolchain (Rust 1.100.1 since 2026-12-10) matches `rust-toolchain.toml`.
3. Run `python3 tools/test-third-party-credits.py` and the credits check; add an entry to `resources/third-party-notices.json`
   if the check asks for one for the new path dependency (it is our own Apache-2.0 crate).
4. Check: `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`; the live test with
   `cargo test --test herdr_live -- --ignored --test-threads=1` inside `dogr-shell/`.

### P1. Additive foundation

New code that compiles beside the old, each with tests, not yet used by the screens:

| Piece | Content |
|---|---|
| Connect | In `dogr-hc`: `connect(&Launch) -> Result<Connection>`. It builds `Connection::open(Box::new(ChildTransport::new(CommandSpec { program, args: ["connect"], env }, spawner, limits.diagnostic_bytes)), OpenOptions { limits, cancel })`. One `Spawner` whose `command(program)` returns `dogr_platform::spawn::command(program)`, so the window-app `PATH` and the hidden console window on Windows stay. `Launch { program, env }`, `user_core()`, `session(name)` stay. |
| Hello check | `check(hello)`, `core_min()`, the method list `USES` and `Mismatch` stay in the desktop. They read `connection.hello()` (a `&Value`) and `connection.has_method(..)`. The library only reports facts. |
| Errors | One function from `dogr_shell::Error` (`ErrorKind`: `Closed`, `Timeout`, `Unsupported`, `NotFound`, `Conflict`, `Protocol`, `LimitExceeded`, `OutcomeUnknown`, `Transport`, `Cancelled`) and `ActionRequired` to the texts and kinds the screens show today (`error_kind`, `RpcError`). A test for each. |
| Derived facts | What the desktop adds to a library `Pane`: the agent name and icon (`agent_for_app`, `SHELL_AGENT`, `programs.rs`), the status shown as `AgentStatus`, urgency, the dots. A small module with functions of `&Pane`, tested with the library's fixtures. |
| Identity and saved file | The new key types and the one-time migration of `workspace.json` (phase P2, "Identity", has the rules). The reader of the old format and the writer of the new one are tested here with synthetic files. |
| Baseline | Numbers from the current `main` (guard rail 2), written in `docs/design.md`. |

### P2. The switch

Replace, area by area. The compiler finds the rest.

**Connection and calls**

| Today (`crates/dogr-hc/src/hc.rs` and users) | Replace with |
|---|---|
| `Core::connect(&Launch)` | `dogr_hc::connect(&Launch)` from P1; the app keeps an `Arc<Connection>`. |
| `Core::call`, `call_timeout` | `Connection::call(method, params, CallOptions)`; the timeout is a field of `CallOptions`. Prefer the typed service traits (P3). |
| `Core::closed()` | `Connection::wait_closed(timeout)` or `state()`; a poller thread is enough. The library did not carry `closed()` over on purpose. |
| `Attached.terminal`, `take_seen` | Not carried (no production caller). |

The connection is synchronous and owns its reader and writer threads. Keep calling it from the background executor as the
desktop does today. Never call it from the UI thread: a call waits for the core's reply.

**Terminal streams (the hot path; take the most care)**

| Today | Library |
|---|---|
| `Core::attach(terminal, cols, rows, display) -> Attached { channel, stream }` (`crates/dogr-app/src/ui.rs` around 931, `core_io.rs`, `session.rs`) | `connection.attach(&PaneId, Size, &AttachOptions { mode: Control, history_lines, extra_credit, ack: AckMode::Explicit, display }, CallOptions)` returns an `Attachment`. |
| `async_channel::Receiver<Stream>` | `Attachment::recv()` is blocking (`std::sync::mpsc`). Start one forwarder thread per attachment that loops on `recv()` and sends into an `async_channel`, and stops after `Ended`. Same pattern as the old watch forwarder. |
| `Stream::Data(bytes)` | `StreamItem::Output(Vec<u8>)` |
| `Stream::Closed(why)` | `StreamItem::Ended(reason)` plus `attachment.end_note()` for the text. `EndReason::Closed` means the program or terminal is gone: do not reattach. |
| `Stream::Lost` | `StreamItem::Ended(EndReason::Lost)` or `Ended(EndReason::Protocol(_))`. Attaching again may work. |
| Not present | `StreamItem::Resize { cols, rows, cell_px }`, `Exited { exit_code, signal }`, `InputFailed { ticket, error }`, `Restore` (never sent by herdr-core). `StreamItem` is `#[non_exhaustive]`: keep a catch-all arm. |
| `Core::credit(channel, n)` after the view has fed `n` bytes | `handle.acknowledge(n)`, called when the terminal parser has processed the bytes, not when the forwarder received them. |
| `VIEWER_CREDIT = 32 << 20` given once at attach | `AttachOptions::extra_credit`. Start with the same value; read library design section 6.5 and the 32 MiB burst test in `tests/herdr_wire.rs` before changing it. |
| `Core::input`, `automatic_input` | `handle.send(Input::Bytes(..))`, `Input::Paste { text, bracketed_hint }`, and `handle.send_automatic(bytes)` for the replies the terminal generates itself. |
| `Core::resize`, `facts`, `focus` | `handle.resize(cols, rows)`, `handle.set_display_facts(&DisplayFacts)`, `handle.set_focus(bool)`. |
| `Core::detach(channel)` | `handle.detach()`, or drop the `Attachment`. |

Rules and traps:

- **Acknowledge at the right place.** In explicit mode the core stops sending when the in-flight budget is used up. The
  pump in `crates/dogr-app/src/ui.rs` (the `stream.recv().await` loop) must acknowledge after `view.feed`, as it gives
  credit today. Acknowledging in the forwarder thread would hide a slow screen and let the queue grow.
- **A zero size is refused** by `attach` and `resize` (`ActionRequired::InvalidInput`). The desktop attaches with a real
  grid (`self.core_grid(&address)`), but a first paint before the window has a size must never reach the library as 0 by 0.
- **An attachment that ended refuses input** with `InputError::Ended(reason)` (even empty input). Show the problem text,
  do not crash.
- **An unreadable reply to a request that changes something is `OutcomeUnknown`**, and the library never repeats such a
  request. Do not add a retry around `terminal.run`, `terminal.put` or `machine.add`. Show the failure and let the person act.
  A known gap (the owner decided to leave it, 2026-12-08): `Documents::compare_set` and some reply parsers still return
  `Protocol` for a bad reply even though the write may have been applied. After such an error read the document again
  before writing.
- **Observer mode** (`AttachMode::Observe`) refuses every call that could change the terminal. The desktop does not use it
  now; the benchmark does.

**World and watch**

| Today (`dogr-hc`) | Library |
|---|---|
| `watch.rs` (`watch(Arc<Core>) -> Watch { updates, refresh }`, tick 3 s, two threads) | `herdr::Watch::start(&connection, WatchConfig { unplaced_label: Some("dogr.float"), documents: vec!["dogr-workspaces"], .. })`, then `wait_newer(Some((epoch, seq)), timeout)` or `next_change()` in a forwarder thread that sends each new `World` into an `async_channel`. `refresh()` is `Watch::refresh()`. A failed read keeps the old value and marks the source stale (`status()`); it is never shown as an empty document. |
| `world.rs` `build_world` (labels `herdr.space`, `herdr.tab`, `where`, `dogr.float`; the layout document `herdr-app`; implicit space `herdr-core`) | The library does this mapping (`src/herdr/mapping.rs`). Delete the generic part. Keep what is desktop policy (agent names, icons, urgency). |
| Floating windows (`Floating { pane, owner }` from `dogr.float`) | `Machine.unplaced` holds the panes with the `unplaced_label`. The owner rule (the label value) stays in the desktop. |
| Own document `dogr-workspaces` read with `layout::Source` | `WatchConfig::documents` for reading; `Documents::compare_set` for writing. The merge logic and the outbox in `crates/dogr-app/src/store/layout.rs` stay. |

Where the desktop types go:

| Library | Desktop today | Note |
|---|---|---|
| `Machine.id: ScopedMachineId` | the machine's display name (empty for this computer) | Key of everything per machine. |
| `Machine.origin: Host \| Proxied` | `address.contains('/')` (`core_io::is_remote`) | Use `origin`. |
| `Machine.link: LinkState`, `link_detail` | `Connection` enum, `MachineInfo` | `Connected`, `Connecting`, `NeedsLogin`, `Unreachable`, `Other(String)`. |
| `Pane.id: PaneId`; `PaneId.0.native` | `Pane.address` (`t7`, `box/t7`) | **The native id is the same text as today's address**, so pane entries migrate without guessing. |
| `Pane.program` | `status.app`, input of `agent_for_app` | Agent name and icon stay in the desktop. |
| `Pane.activity.state` (`Idle`, `Working`, `Blocked`, `Done`, `Unknown`), `failed`, `since` | `status: AgentStatus`, `failed`, `since_ms` | |
| `Pane.foreground`, `cwd`, `title`, `name`, `size` | `command`, `cwd`, `title`, `name`, `cols`, `rows` | |
| `Workspace`, `Tab` with `id`, `name`, `label`, `implicit`, `folder`, `layout` | `Space`, `Tab` | The implicit workspace and tab are flagged, not recognised by id text. |

The first world is ready when `Watch::start` returns. The library numbers worlds with `(epoch, seq)`; the desktop must not
assume `seq` is dense. A lost event stream ends the watch with an error and the screens must show the machine as offline,
as they do when the channel closes today.

**Identity and the saved file** (library design section 9.3)

Today the desktop keys machines by display name and panes by their full address, in `crates/dogr-app/src/store.rs`
(`Data.machines: BTreeMap<String, MachineData>`, `Data.panes: BTreeMap<String, PaneData>`, `MachineData.spaces`,
`splits`), in `store/layout.rs` and in the groups, notification, unseen and choice memory (`groups.rs`, `notify.rs`,
`unseen.rs`, `choice.rs`). It decides "remote" by `/` in an address and removes a machine's panes by a name prefix.

| Today | After |
|---|---|
| Machine key = display name | `ScopedMachineId` (connection id plus the machine's id, which is the persistent core id when the core gives one, else the name). |
| Pane key = address text | `PaneId` (machine plus native id). The native id text is today's address. |
| `is_remote(address)` | `Machine.origin == Origin::Proxied` |
| Remove a machine's panes by name prefix | Remove the panes whose `PaneId` belongs to that `ScopedMachineId`. |

Migration rules:

1. Bump `store::VERSION`. A file written by a newer version is already refused (`store.rs`, "written by a newer version").
2. On the first load after the bump, read the old file as a distinct type, resolve each machine name to its `ScopedMachineId`
   through the current world, and write the new shape. Keep a copy of the old file next to it once (rollback).
3. **A name that no longer resolves is kept, not guessed**: keep the old entry under a marker that says "unresolved", so a
   machine that is offline at the first start is not lost, and resolve it later when it appears.
4. Test: an old file with this computer, a remote machine, a renamed machine and an offline machine.

### P3. Services

The traits are implemented for `herdr::Connection` (`dogr_shell::{Documents, MachineAdmin, MachineExec, TerminalAdmin,
FileTransfer}`). Keep the desktop-only logic where it is and replace the calls. Targets are `ScopedMachineId` and
`PaneId`, not name strings.

| Desktop code | Library call |
|---|---|
| `crates/dogr-hc/src/layout.rs` `Source::read` and `write` (`doc.get`, `doc.set`, name `dogr-workspaces`) | `Documents::get` and `Documents::compare_set`. |
| `crates/dogr-hc/src/machines.rs` (`machine.add`, `rm`, `connect`) | `MachineAdmin::{list, add, remove, connect}`. Errors are typed: `ActionRequired` (`NameTaken`, `AlreadyAdded`, `BackendMissing`, `Incompatible`, `InvalidInput`, `LoginNeeded`, `AuthFailed`, `HostKey`, `Unreachable`, other). Keep the desktop's own wording of each. |
| `crates/dogr-hc/src/exec.rs` (`machine.exec`) and `git.rs`, `agents.rs`, `worktree.rs`, `programs.rs`, `folder.rs` on top of it | `MachineExec::exec`; `ExecReply::{success, stdout_text, stderr_text}`. The output fields are required and checked (stdout, stderr, `truncated`, `timed_out`, `ms`). The modules above stay in the desktop. |
| `terminal.run` (`ui.rs` around 1122, `float_area.rs` around 554), `terminal.kill` (`ui.rs` 1157, `float_area.rs` 1239), `terminal.label` | `TerminalAdmin::{run, kill}` with `RunOptions` (start from `RunOptions::shell(target)`). The desktop's choice of labels, environment and window rules stays. |
| `terminal.put` (`crates/dogr-app/src/core_io.rs` `put_file`) | `FileTransfer::put_file`. Which files, the quoting and what is typed afterwards stay. |

### P4. Close-out

- Tests (about 40 in `dogr-hc`, section 9.2 of the library design): framing, world projection, watch, event and
  machine-error tests are already covered by library fixtures. Delete the copies in `dogr-hc` together with the code
  they test. Tests of exec, git, worktree, agent detection, finding the core binary, install, update, SSH-config parsing,
  the document merge and the outbox stay.
- `crates/dogr-hc/tests/live.rs` and `crates/dogr-app/tests/put_file.rs` use the desktop's terminal screen type and Dogr's
  own document, so split them: the parts that only test the connection live in the library (P0), the rest stay.
- Remove the dead code of `hc.rs` (framing, `Core` internals), `watch.rs` and the generic part of `world.rs`; keep the
  `DOGR:` marks and the `NOTICE` entry only for code that remains.
- **Compare with the baseline**: the flood speed and process memory against the numbers of P1. Slower or larger than
  before is a bug to find before the branch is offered for merge. Also check by hand on a scratch session: typing, paste,
  resize with another window attached, a long `seq 1 3000000`, a program that draws images, closing a pane, a floating
  window, a remote machine through a scratch `sshd` (see `AGENTS.md`), a reconnect after `hc server stop` on the scratch
  session, and the saved-file migration with a copy of a real `workspace.json` in a scratch settings folder.
- Update `docs/design.md` (rule 11): the section "Shared terminal backend library" must say the desktop now uses the
  library; record the baseline and the final numbers. In the library's `docs/design.md` section 14 mark M2e done and
  note that M2 closed without the endpoint context and the start policy (also Q4).
- Run `tools/check-english.py --worktree`, `cargo fmt --check`, `cargo clippy --workspace --all-targets`,
  `cargo test --workspace` and the ignored live tests.

## 6. What not to do in M2e

- Do not add Rex, a backend picker or any UI. The person must see the same app.
- Do not make the library depend on anything in the desktop, and do not put desktop code or captured terminal
  history into the public `dogr-shell` repository.
- Do not add retries around changing requests (`OutcomeUnknown`), and do not call the library on the UI thread.
- Do not change the numbers of the library limits (`Limits::default()`) to make a test pass; find the cause.
- Do not touch the owner's core or Herdr.app, and do not push.

## 7. Decisions (owner, 2026-12-08)

| Decision | Result | Consequence |
|---|---|---|
| Push the two unpushed library commits | Done: `origin/main` is `ac8141e`. | The desktop can pin and fetch it. |
| Close M2 without the endpoint context and start policy | Yes | Section 2. Q4 moves to M4. |
| Facade (A) or direct use of library types (B) | **B**, direct use | Section 4. The guard rails there are part of the decision. |
| Zero-size attach refused by the library; `OutcomeUnknown` for unreadable replies to changing requests; the remaining `Protocol` replies of `compare_set` and exec left as they are | Keep | See the library design section 9.1, "Strict reading of replies". |

## 8. Working in the worktree

The work is done in a separate git worktree of this repository, on its own branch started from `main`
(`~/.herdr/worktrees/dogr-desktop/dogr-shell-migration`, branch `dogr-shell-migration`).

- Builds and releases follow `AGENTS.md` rules 10, 12 and 13: the external build queue (`build.sh`), never
  `CARGO_TARGET_DIR`. The queue builds the branch of the worktree it is run from.
- `dogr-shell/` inside the worktree is a nested submodule checkout of its own, separate from the owner's checkout in the
  main worktree. Library changes are committed there, on a branch (for example `desktop-integration`), following the
  library's own `AGENTS.md`. Do not push; the owner pushes the library branch, and only then is the pointer in this repository
  committed (`chore(repo): update dogr-shell`), because a pointer to a commit that exists on one disk breaks every other clone.
- Commit your own work at sensible points with English messages (`type(scope): summary`); the hooks run
  `tools/check-english.py`. Never bypass them.

## 9. After M2e

| Milestone | What it unlocks |
|---|---|
| M3, M4: Rex adapter, locally and over SSH | A second backend behind the same traits and the same `World`. The probe scenarios of the benchmark run on both (goal 2). The endpoint context and the start policy return here. |
| M5: backend choice when a machine is created | The desktop reads `Restore` and the machine's capabilities, and the add-machine page offers a base (goal 1). The UI above the library does not change; only the add page, the machine record and the capability checks (`Backend::info`) do. |
| M6: remaining benchmark scenarios | Flood, reconnect, world latency, scale, transport. |

## 10. Rollback

The work is one branch. To go back, do not merge it, or revert the merge. The saved-file migration (phase P2) keeps the
old file once next to the new one; to roll back after a merge, restore it and run a build from before the merge. Nothing
in this work changes the owner's core, its sessions or its configuration.
