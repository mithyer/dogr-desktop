# Moving the desktop onto dogr-shell (milestone M2e handover)

Written 2026-12-08. For whoever does the work in `dogr-desktop/`. The library's own design is
`dogr-shell/docs/design.md` (sections 8, 9 and 14 matter most); this page says what to do on the desktop side and in
what order. Everything here is checked against the code of both repositories on that date.

## 1. Verdict

The herdr-core adapter of the library is complete enough to start moving the desktop onto it. Three limits:

| Question | Answer |
|---|---|
| Can `dogr-hc` use the library now? | Yes, for herdr-core. The library has the connection, the attachment (stream, input, resize, ownership), the services (documents, machines, exec, terminal run/kill/label, file put) and the watch (world plus named documents). 130 tests pass in its workspace. |
| Has the library ever talked to a real core? | **No.** Every library test runs against a scripted fake core (`dogr-shell/tests/common`). There is no `#[ignore]` live test yet. The first step below is to close that gap, before the desktop depends on it. |
| Can a machine be created with a choice of backend (goal 1)? | Not yet. That is M5 and needs the Rex adapter (M3, M4). M2e only moves the existing herdr-core code onto the library and must not change what the person sees. |
| Can `dogr-shell` benchmark backends (goal 2)? | Not yet. The `bench` crate exists as a skeleton; scenarios arrive with M4 and M6. M2e does not need it. |

State at the time of writing:

| Item | Value |
|---|---|
| Library commit | `ac8141e` on `main` of `dogr-shell` |
| Commit the desktop records (`git ls-tree HEAD dogr-shell`) | `c9616df`, so the checked-out library is newer and the desktop shows `M dogr-shell` |
| Pushed? | No. `dogr-shell` is 2 commits ahead of `origin/main`. Pushing is the owner's decision. |
| Library tests | 130 pass (`cargo test --locked --workspace` inside `dogr-shell/`) |
| `hc` on this machine | 0.1.23 (`~/.local/bin/hc`) |

## 2. M2 gate: what is done and what is left

The gate is the list in `dogr-shell/docs/design.md` section 14, row M2.

| Gate item | State | Where it is handled |
|---|---|---|
| Inventory of section 9 complete, signatures are types | Done | Library |
| `NOTICE` in place, no private dependency | Done | Library (only `serde` and `serde_json`) |
| Every queue bounded, 32 MiB burst test (D12), cancellable connect and calls | Done | Library, `tests/herdr_wire.rs` |
| Endpoint context and start policy (design section 8) | **Not implemented** (no `EndpointContext`, no `StartPolicy` in `src/`) | Not needed by the desktop, which reaches the core through the child process `hc connect`. Needed by the benchmark tool for a direct socket (M4). Leave it, and record in section 14 that M2 closes without it. The owner should confirm. |
| A live test on an isolated core passes | **Left** | Step S0 |
| The live tests are split (connection parts move, the rest stay) | **Left** | Step S6 |
| The desktop behaves as before | **Left** | Steps S1 to S5, checked in S6 |
| Moved tests pass | **Left** | Step S6 |
| Saved-file migration of section 9.3 | **Left** | Step S5 |

## 3. Safety rules for this work

These come from `AGENTS.md` and the parent repository; they are repeated because this work touches the connection
that real terminals use.

- Never stop, restart or send keys to the owner's `default` core or Herdr.app. Run every check on an isolated session.
- A run of the app that is not meant to touch the owner's core sets `DOGR_SESSION=scratch` and
  `DOGR_CONFIG_DIR=<scratch folder>`. Never press "Restart now" without those.
- Live tests build their own session (`dogr_hc::scratch::IsolatedSession`: session `test-<pid>`, scratch `XDG_*`,
  `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`). Compare `ps` before and after.
- A direct library test must build its environment from a clean map. An inherited `HC_SOCKET` would send it to a real core.
- No credentials in code, logs or commits. Everything written in this repository is English.

## 4. Strategy

Move in small steps, each a commit that leaves the app working and can be reverted alone. The central choice is
whether `dogr-app` keeps using `dogr_hc::Core` or switches to library types directly.

| Option | Advantages | Disadvantages |
|---|---|---|
| **A. `dogr-hc` keeps its public API (`Core`, `Stream`, `World`, `Watch`) and is rebuilt on the library (recommended)** | `dogr-app` (33 files use `dogr_hc`) changes little in the first steps, so a regression points at the new transport and nowhere else. Every step is small. | A thin layer stays until the model moves in S4 and S5. Some conversion code is thrown away later. |
| B. `dogr-app` uses `dogr_shell` types directly from the start | No throw-away layer. | One very large change (UI, store, notifications, floats, groups). A stream bug and a model bug cannot be told apart. Hard to review and to revert. |

The steps below follow option A.

| Step | Content | Behaviour the person sees |
|---|---|---|
| S0 | Prove the library against a real core (a live test in the library). Pin the library as a dependency. | None |
| S1 | `Core` keeps its methods but runs on `herdr::Connection` over `hc connect`. | None |
| S2 | Terminal streams: `Core::attach` runs on `Attachment`. | None (check speed) |
| S3 | Services: exec, machines, documents, terminal run/kill/label, file put through the library traits. | None |
| S4 | World and watch: the library `Watch` and `World` feed the desktop's own `World`. | None |
| S5 | Identity: saved file and keys move from names and address strings to `ScopedMachineId` and `PaneId`. | None; the saved file is migrated once |
| S6 | Tests split, dead code removed, documents updated. | None |

## 5. Steps

### S0. Library live test and the dependency

1. **Live test in the library** (`dogr-shell/tests/herdr_live.rs`, `#[ignore]`). It builds its own isolated session
   exactly as `dogr-hc/src/scratch.rs` does (the library must not depend on the desktop, so write a small helper in
   `tests/common`; take the program path from an environment variable such as `DOGR_SHELL_HC`, with no default that could find a
   real session). It then opens `Connection` over `ChildTransport` running `hc connect`, and checks:
   - the hello, `info()` and the first `Watch` world;
   - `TerminalAdmin::run`, attach, typing a command, seeing its output, resize, detach, `kill`;
   - a document write and read with `compare_set`;
   - a flood of output (a few MiB) in explicit-ack mode, nothing lost and the connection stays usable.
   Stop only what the test started (process id), and check `ps` before and after. A scripted fake can lie about a real
   core in the details this library depends on (the order of frames at attach, `resize` replies, the shape of a
   machine record), so expect to fix library bugs here. Fix them in the library first, with a fixture for each.
2. **Dependency.** Commit the pointer (`chore(repo): update dogr-shell`) after the owner has pushed the library, because
   a clone of the desktop cannot fetch a commit that exists only on this machine. In the desktop `Cargo.toml` add to
   `[workspace.dependencies]`:
   `dogr-shell = { path = "dogr-shell", default-features = false, features = ["herdr"] }`, and
   `dogr-shell.workspace = true` in `crates/dogr-hc/Cargo.toml`. The library has its own `[workspace]`, so Cargo accepts
   it nested in the desktop's workspace without making it a member. Its toolchain (Rust 1.98.1) matches `rust-toolchain.toml`.
3. Run `python3 tools/test-third-party-credits.py` and the credits check; add an entry to `resources/third-party-notices.json`
   if the check asks for one for the new path dependency (it is our own Apache-2.0 crate).
4. Check: `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`; the live test with
   `cargo test --test herdr_live -- --ignored --test-threads=1` inside `dogr-shell/`.

### S1. `Core` on `Connection`

Rewrite the inside of `crates/dogr-hc/src/hc.rs`, keep the signatures that `dogr-app` uses.

| Today (`hc.rs`) | Replace with |
|---|---|
| `Launch { program, env }`, `user_core()`, `session(name)` | Keep. They are desktop policy (which `hc`, which session). |
| `Core::connect(&Launch)` spawns `hc connect` through `dogr_platform::spawn::command` | `Connection::open(Box::new(ChildTransport::new(CommandSpec { program, args: ["connect"], env }, spawner, limits.diagnostic_bytes)), OpenOptions { limits, cancel })`. Write one `Spawner` whose `command(program)` returns `dogr_platform::spawn::command(program)`, so the window-app `PATH` and the hidden console window on Windows stay. |
| The hello check (`check(hello)`, `core_min()`, the method list `USES`, `Mismatch`) | Keep in the desktop. Read `connection.hello()` (a `&Value`) and `connection.has_method(..)`. The library only reports facts. |
| `Core::call`, `call_timeout` | `Connection::call(method, params, CallOptions)`; the timeout becomes a field of `CallOptions`. Convert `dogr_shell::Error` into the `anyhow` text and the `RpcError` kind that `error_kind` produces today (table in S3). |
| `Core::closed()` | `Connection::wait_closed(timeout)` or `state()`. The library did not carry `closed()` into its API on purpose (no production caller); a poller thread is enough. |

The connection is synchronous and owns its reader and writer threads. Keep calling it from the background executor as
the desktop does today. Never call it from the UI thread: a call waits for the core's reply.

Done when: the app starts on a scratch session, shows the terminal, and `cargo test -p dogr-hc --test live -- --ignored
--test-threads=1` passes unchanged.

### S2. Terminal streams

This is the hot path; take the most care here.

| Today | Library |
|---|---|
| `Core::attach(terminal, cols, rows, display) -> Attached { channel, stream }` | `connection.attach(&PaneId, Size, &AttachOptions { mode: Control, history_lines, extra_credit, ack: AckMode::Explicit, display }, CallOptions)` returns an `Attachment`. |
| `async_channel::Receiver<Stream>` | `Attachment::recv()` is blocking (`std::sync::mpsc`). Start one forwarder thread per attachment that loops on `recv()` and sends into an `async_channel`, and stops when it sees `Ended`. This is the same pattern as the existing watch forwarder threads. |
| `Stream::Data(bytes)` | `StreamItem::Output(Vec<u8>)` |
| `Stream::Closed(why)` | `StreamItem::Ended(reason)`, plus `attachment.end_note()` for the text. `EndReason::Closed` means the program or terminal is gone, do not reattach. |
| `Stream::Lost` | `StreamItem::Ended(EndReason::Lost)` or `Ended(EndReason::Protocol(_))`. Attaching again may work. |
| Not present | `StreamItem::Resize { cols, rows, cell_px }` (the effective size changed), `Exited { exit_code, signal }`, `InputFailed { ticket, error }`, `Restore` (never sent by herdr-core). `StreamItem` is `#[non_exhaustive]`, so keep a catch-all arm. |
| `Core::credit(channel, n)` after the view has fed `n` bytes | `handle.acknowledge(n)`, called when the terminal parser has processed the bytes, not when the forwarder received them. |
| `VIEWER_CREDIT = 32 << 20` given once at attach | `AttachOptions::extra_credit`. Start with the same value and read `dogr-shell/docs/design.md` section 6.5 and the 32 MiB burst test in `tests/herdr_wire.rs` before changing it. |
| `Core::input`, `automatic_input` | `handle.send(Input::Bytes(..))` and `Input::Paste { text, bracketed_hint }`; `handle.send_automatic(bytes)` for the replies the terminal generates itself. |
| `Core::resize`, `facts`, `focus` | `handle.resize(cols, rows)`, `handle.set_display_facts(&DisplayFacts)`, `handle.set_focus(bool)`. |
| `Core::detach(channel)` | `handle.detach()`, or drop the `Attachment`. |

Rules and traps:

- **Acknowledge at the right place.** In explicit mode the core stops sending when the in-flight budget is used up. The
  pump in `crates/dogr-app/src/ui.rs` (around the `stream.recv().await` loop) must acknowledge after `view.feed`, as it
  gives credit today. Acknowledging in the forwarder thread would hide a slow screen and let the queue grow.
- **A zero size is refused** by `attach` and `resize` (`ActionRequired::InvalidInput`). The desktop attaches with a real
  grid (`self.core_grid(&address)`), but a first paint before the window has a size must never reach the library as 0 by 0.
  Guard it where the grid is computed.
- **An attachment that ended refuses input** with `InputError::Ended(reason)` (even empty input). Treat it as "show the
  problem text", not as a crash.
- **An unreadable reply to a request that changes something is `OutcomeUnknown`**, and the library never repeats such a
  request. Do not add a retry around `terminal.run`, `terminal.put` or `machine.add`. Show the failure and let the person act.
  A known gap (owner decided to leave it, 2026-12-08): `Documents::compare_set` and some reply parsers still return
  `Protocol` for a bad reply even though the write may have been applied. After such an error read the document again
  before writing.
- **Observer mode** (`AttachMode::Observe`) refuses every call that could change the terminal. The desktop does not use it
  now; the benchmark does.

Done when: typing, paste, resize, split resize with other windows attached, a long `seq 1 3000000`, a program that
draws images, and a reconnect after `hc server stop` on the scratch session all behave as before. Measure the speed of
the flood and the memory of the process before and after, using the external build queue to build the commit before the
step (`build.sh --commit <hash>`); record both numbers in `docs/design.md`. Slower than before is a bug to find before moving on.

### S3. Services

The traits are implemented for `herdr::Connection` (`dogr_shell::{Documents, MachineAdmin, MachineExec, TerminalAdmin,
FileTransfer}`). Keep the desktop-only logic where it is and replace only the calls.

| Desktop code | Library call |
|---|---|
| `crates/dogr-hc/src/layout.rs` `Source::read` and `write` (`doc.get`, `doc.set`, name `dogr-workspaces`) | `Documents::get` and `Documents::compare_set`. The merge logic and the outbox in `crates/dogr-app/src/store/layout.rs` stay. |
| `crates/dogr-hc/src/machines.rs` (`machine.add`, `rm`, `connect`) | `MachineAdmin::{list, add, remove, connect}`. Errors are typed: `ActionRequired` (`NameTaken`, `AlreadyAdded`, `BackendMissing`, `Incompatible`, `InvalidInput`, `LoginNeeded`, `AuthFailed`, `HostKey`, `Unreachable`, other). Keep the desktop's own wording of each. |
| `crates/dogr-hc/src/exec.rs` (`machine.exec`) and `git.rs`, `agents.rs`, `worktree.rs`, `programs.rs`, `folder.rs` on top of it | `MachineExec::exec`; `ExecReply::{success, stdout_text, stderr_text}`. The output fields are required and checked now (stdout, stderr, `truncated`, `timed_out`, `ms`). The modules above stay in the desktop. |
| `terminal.run` (`ui.rs` around 1122, `float_area.rs` around 554), `terminal.kill` (`ui.rs` 1157, `float_area.rs` 1239), `terminal.label` | `TerminalAdmin::{run, kill}` with `RunOptions` (start from `RunOptions::shell(target)`). The desktop's choice of labels, environment and window rules stays. |
| `terminal.put` (`crates/dogr-app/src/core_io.rs` `put_file`) | `FileTransfer::put_file`. Which files, the quoting and what is typed afterwards stay. |

Error conversion: `dogr_shell::ErrorKind` is `Closed`, `Timeout`, `Unsupported`, `NotFound`, `Conflict`, `Protocol`,
`LimitExceeded`, `OutcomeUnknown`, `Transport`, `Cancelled`. Map them to what `error_kind` gives the screens today in one
function, and add a test for it.

### S4. World and watch

| Desktop (`dogr-hc`) | Library |
|---|---|
| `watch.rs` (`watch(Arc<Core>) -> Watch { updates, refresh }`, tick 3 s, two threads) | `herdr::Watch::start(&connection, WatchConfig { unplaced_label: Some("dogr.float"), documents: vec!["dogr-workspaces"], .. })`, then `wait_newer(Some((epoch, seq)), timeout)` or `next_change()` in a forwarder thread that converts each new `World` and sends it into the existing `async_channel`. `refresh()` is `Watch::refresh()`. A failed read keeps the old value and marks the source stale (`status()`), it is not shown as an empty document. |
| `world.rs` `build_world` (labels `herdr.space`, `herdr.tab`, `where`, `dogr.float`; the layout document `herdr-app`; implicit space `herdr-core`) | The library does this mapping (`src/herdr/mapping.rs`). Delete the generic part. Keep `agent_for_app`, `SHELL_AGENT`, `AgentStatus` handling and anything about names, icons and urgency. |
| Floating windows (`Floating { pane, owner }` from `dogr.float`) | `Machine.unplaced` holds the panes with the `unplaced_label`. The owner rule stays in the desktop (the label value). |

Field mapping from the library model to the desktop's `World`:

| Library | Desktop today | Note |
|---|---|---|
| `Machine.id: ScopedMachineId` | the machine's display name (empty for this computer) | Moved in S5. In S4 keep the name as the key: `Machine.name`. |
| `Machine.origin: Host \| Proxied` | `address.contains('/')` (`core_io::is_remote`) | Use `origin` when the model is converted. |
| `Machine.link: LinkState`, `link_detail` | `Connection` enum, `MachineInfo` | `Connected`, `Connecting`, `NeedsLogin`, `Unreachable`, `Other(String)`. |
| `Pane.id: PaneId`; `PaneId.0.native` | `Pane.address` (`t7`, `box/t7`) | **The native id is the same text as today's address**, so panes keep their keys. |
| `Pane.program` | `status.app`, input of `agent_for_app` | Agent name and icon stay in the desktop. |
| `Pane.activity.state` (`Idle`, `Working`, `Blocked`, `Done`, `Unknown`), `failed`, `since` | `status: AgentStatus`, `failed`, `since_ms` | |
| `Pane.foreground`, `cwd`, `title`, `name`, `size` | `command`, `cwd`, `title`, `name`, `cols`, `rows` | |
| `Workspace`, `Tab` with `id`, `name`, `label`, `implicit`, `folder`, `layout` | `Space`, `Tab` | The implicit workspace and tab are flagged, not recognised by id text. |

The first world is ready when `Watch::start` returns. The library numbers worlds with `(epoch, seq)`; the desktop must not
assume `seq` is dense. A lost event stream ends the watch with an error and the screens must show the machine as offline,
as they do when the channel closes today.

### S5. Identity and the saved file

This is `dogr-shell/docs/design.md` section 9.3. Today the desktop keys machines by display name and panes by their full
address, in `crates/dogr-app/src/store.rs` (`Data.machines: BTreeMap<String, MachineData>`, `Data.panes: BTreeMap<String,
PaneData>`, `MachineData.spaces`, `splits`), in `store/layout.rs` and in the groups, notification, unseen and choice
memory (`groups.rs`, `notify.rs`, `unseen.rs`, `choice.rs`). It decides "remote" by `/` in an address and removes a machine's panes by a name prefix.

| Today | After |
|---|---|
| Machine key = display name | `ScopedMachineId` (connection id plus the machine's id, which is the persistent core id when the core gives one, else the name). |
| Pane key = address text | `PaneId` (machine plus native id). The native id text is today's address, so pane entries migrate without guessing. |
| `is_remote(address)` | `Machine.origin == Origin::Proxied` |
| Remove a machine's panes by name prefix | Remove the panes whose `PaneId` belongs to that `ScopedMachineId`. |

Migration rules:

1. Bump `store::VERSION`. A file written by a newer version is already refused (`store.rs`, "written by a newer version").
2. On the first load after the bump, read the old file as a distinct type, resolve each machine name to its `ScopedMachineId`
   through the current world, and write the new shape. Keep a copy of the old file next to it once (rollback).
3. **A name that no longer resolves is kept, not guessed**: keep the old entry under a marker that says "unresolved", so
   a machine that is offline at the first start is not lost, and resolve it later when it appears.
4. Test: an old file with an own computer, a remote machine, a renamed machine and an offline machine.

### S6. Tests, clean-up, documents

- Tests (about 40 in `dogr-hc`, section 9.2 of the library design): framing, world projection, watch, event and
  machine-error tests are already covered by library fixtures. Delete the copies in `dogr-hc` together with the code
  they test. Tests of exec, git, worktree, agent detection, finding the core binary, install, update, SSH-config parsing,
  the document merge and the outbox stay.
- `crates/dogr-hc/tests/live.rs` and `crates/dogr-app/tests/put_file.rs` use the desktop's terminal screen type and Dogr's
  own document, so split them: the parts that only test the connection live in the library (S0), the rest stay.
- Remove the dead code of `hc.rs` (framing, `Core` internals), `watch.rs` and the generic part of `world.rs`; keep the
  `DOGR:` marks and the `NOTICE` entry only for code that remains.
- Update `docs/design.md` (rule 11): the section "Shared terminal backend library" still says "Only the library scaffold is
  checked in" and that the library is not a build dependency; correct it and record the speed and memory numbers of S2.
  In the library's `docs/design.md` section 14 mark M2e done and note that M2 closed without the endpoint context and the start policy, if the owner agrees.
- Run `tools/check-english.py --worktree`, `cargo fmt --check`, `cargo clippy --workspace --all-targets`,
  `cargo test --workspace` and the ignored live tests.

## 6. What not to do in M2e

- Do not add Rex, a backend picker or any UI. The person must see the same app.
- Do not make the library depend on anything in the desktop, and do not put desktop code or captured terminal
  history into the public `dogr-shell` repository.
- Do not add retries around changing requests (`OutcomeUnknown`), and do not call the library on the UI thread.
- Do not change the numbers of the library limits (`Limits::default()`) to make a test pass; find the cause.
- Do not touch the owner's core or Herdr.app.

## 7. Decisions the owner still has to make

| Decision | Recommendation | Why |
|---|---|---|
| Push the two unpushed library commits so the desktop can pin them | Yes, before S0 step 2 | A pointer to a commit that exists only on one disk breaks every other clone. |
| Close M2 without the endpoint context and start policy | Yes | The desktop does not use a direct socket, and implementing them now means code that nothing exercises. The benchmark tool needs them at M4; do it there with its own live test. |
| Option A (facade) or B (direct use) of section 4 | A | Smaller steps, a regression is easy to place, and each step can be reverted alone. |
| Keep the library refusing a zero-size attach, and `OutcomeUnknown` for unreadable replies to changing requests | Keep (already decided on 2026-12-08) | See the library's `docs/design.md` section 9.1, "Strict reading of replies". |

## 8. After M2e

| Milestone | What it unlocks |
|---|---|
| M3, M4: Rex adapter, locally and over SSH | A second backend behind the same traits and the same `World`. The probe scenarios of the benchmark run on both (goal 2). |
| M5: backend choice when a machine is created | The desktop reads `Restore` and the machine's capabilities, and the add-machine page offers a base (goal 1). The UI above the library does not change; only the add page, the machine record and the capability checks (`Backend::info`) do. |
| M6: remaining benchmark scenarios | Flood, reconnect, world latency, scale, transport. |

## 9. Rollback

Every step is one commit. To go back, revert the steps from the last to the first (`git revert`); the dependency line and
the gitlink can stay. The saved-file migration (S5) keeps the old file once next to the new one; to roll back, restore it
and run a build from before S5. Nothing in this work changes the owner's core, its sessions or its configuration.
