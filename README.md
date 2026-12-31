# Dogr Desktop

**An open-source ADE (agentic development environment) for the terminals and coding agents on your computer and on the machines you reach over SSH.** A native app with three columns (machines, workspaces, the terminal) that stays fast when the output gets heavy, built on [`dogr-shell`](https://github.com/mithyer/dogr-shell) so it runs on [herdr-core](https://github.com/herdrdev/herdr-core), [dogr-backend](https://github.com/mithyer/dogr-backend) (`dgrn`) or [Rex](https://www.superlogical.com/rex/docs/reference/api), chosen for each machine.

[Website](https://dogr.dev/desktop) · [Dogr for iPhone and iPad](https://apps.apple.com/app/id6835292499) · [dogr-shell](https://github.com/mithyer/dogr-shell) · [dogr-pi-commander](https://github.com/mithyer/dogr-pi-commander) · [Design notes](docs/design.md) · [License](LICENSE) (Apache-2.0)

![Dogr Desktop on a Mac: machines with a square Commander status dot joined to its agents on the left, workspaces with the Commander box, dashed lines to directed Pi agents and a nested Git worktree in the middle, and Dogr Commander next to a Pi agent on the right](https://dogr.dev/img/desktop-overview.png)

*A real screenshot of the Mac app, taken in a scratch session with made-up projects and scripted terminal output.*

## What it is

Dogr Desktop is the desktop sibling of the Dogr iOS app. It is a native [GPUI](https://github.com/longbridge/gpui-kit) app. The terminal is drawn from libghostty's screen state, with kitty graphics pictures, so a long session full of pictures stays light. It runs on macOS (Apple Silicon and Intel), Windows (`x86_64`) and Linux (`x86_64` and `arm64`).

| Feature | What you get |
|---|---|
| Commander | Give a workspace a Commander ([`dgrm`](https://github.com/mithyer/dogr-pi-commander)), a read-only `pi` that delegates work to other `pi` agents (including inside nested Git worktrees) without writing code itself. Dogr guides setup on macOS and Linux (asking before installing anything) and launches an installed one on SSH machines. The card highlights it in its own box with a square status dot, dashed lines to its agents, joined dots on the machine card, and Commander-only notifications by default. |
| Agent status | Every workspace has status dots: working, waiting for you, ready or idle (with a square dot for a Commander). One list puts the agents that need you first, and local notifications tell you when one finishes or gets stuck. On herdr-core and dogr-backend, a "ready" mark you have seen in one window clears in the others. |
| Session panel | Read your questions and `pi`'s final answers beside the terminal on this computer or an SSH machine, drag its edge to resize, load older turns of long sessions on demand, and click any turn to jump to that spot in the pane. |
| Clipboard panel | Keep reusable texts with attached pictures and files on the machine they belong to in a movable, resizable floating panel (`Cmd+Shift+V` on macOS, `Ctrl+Shift+B` on Windows and Linux). Changes save automatically, and you can paste text, images or local folder paths into any pane. |
| Machines | This computer and the machines you reach over SSH sit side by side, each on its own backend (`dogr-backend`, `herdr-core` or `Rex`). Adding a remote SSH machine starts a background local core silently without adding "This computer" first; Dogr can also install backends on request and manage them in Settings → Components. |
| Git worktrees | Start a branch in its own folder or open an existing one from the same window. Worktree cards (including Commander worktrees) nest under their home workspace, and empty worktree cards whose folder and branch were removed outside Dogr clean up automatically. |
| Panes | Split right or down, swap two panes, float one above the rest, search full scrollback (on `dogr-backend`) or live full-screen programs with regular expressions (`Cmd+F` / `Ctrl+F`), copy over OSC 52, and open links and paths with Cmd-click. Quick commands open `lazygit` or `yazi` in a floating terminal. |
| Pictures | Pictures a program draws show in the terminal, with a large preview on a click. A small picture appears beside the `read <image>` line of a coding agent that has read an image, and a larger one when you point at the line. Paste files, folders and screenshots with Cmd+V. |
| Stays alive | Closing the window does not stop your terminals. The backend keeps them running, and Dogr comes back to the pane you used last. |
| Look | Herdr theme files (light or dark, with custom user themes reloaded when the list opens), a scalable interface, 12 languages. |
| `dgrs` in every terminal | The `dgrs` command line of `dogr-shell` is on the `PATH` of every terminal Dogr opens on this computer, so a script or an agent can start, read and drive terminals of the same backend. |
| Updates | Mac, Windows, and Linux notify you in the window's corner and Settings → Updates when a newer version is out (with an optional "Check for preview updates" toggle), download the release archive (`.zip` on macOS/Windows, `.tar.gz` on Linux), check its size, SHA-256 and package identity (Developer ID and Apple notarization on macOS; PE32+/ELF64 headers, `DOGR-BUILD` stamp and `build-info.json` on Windows and Linux), and swap the update in place on restart. |

## Built on dogr-shell

Dogr Desktop does not run terminals and does not speak to a backend itself. Everything that touches a backend goes through [**dogr-shell**](https://github.com/mithyer/dogr-shell), a separate Apache-2.0 Rust library that is included here as the `dogr-shell/` submodule.

**dogr-shell is the backend adapter for ADEs.** It gives you one model of machines, workspaces, tabs and panes, and one set of terminal commands, over whichever terminal backend sits underneath. Change the backend and what stands above it stays the same. It depends on no UI toolkit and is not itself an ADE, a user interface or a terminal emulator: it is the layer an ADE stands on. It ships with a command-line tool, `dgrs`, which can start, type into, read and wait for terminals on any supported backend (`--json` for scripts and agents), run the same benchmark scenarios on each backend, and start isolated scratch backends for tests.

| Backend | How Dogr Desktop reaches it | What is different |
|---|---|---|
| [dogr-backend](https://github.com/mithyer/dogr-backend) (`dgrn`) | Dogr's renamed fork of herdr-core, by session name on this computer (macOS, Linux, Windows) and over the system `ssh` for remote machines. | Shares herdr-core's wire generation and workspace layout, and adds paged scrollback history, regular expression history search, agent session lookup and macOS folder-access reminders. |
| [herdr-core](https://github.com/herdrdev/herdr-core) (`hc`) | The core of this computer, by session name. Its other machines are reached by the core itself, over the system `ssh`. | The window edits the layout and keeps it in a core document shared by every window. Adds Git worktrees, the Git lines on workspace cards, Commander support, and starting a coding agent in a folder you choose. |
| [Rex](https://www.superlogical.com/rex/docs/reference/api) | A Rex server on this computer (macOS and Linux) or over SSH (every system, Windows included, through a loopback port). | The server owns the layout of its windows, so splits, swaps and new windows are requests to the server. A terminal is restored from a snapshot when you attach. A new terminal starts the server's own shell. |

You choose the backend for each machine when you add it. If you want to bring your own backend, `dogr-shell` is built for that: implement its traits, and say what the backend cannot do.

## Dogr for iPhone and iPad

[Dogr for iOS](https://apps.apple.com/app/id6835292499) is the phone side of the same project: see which agent needs you, answer with a tap, and read what it did, from anywhere. It talks to Herdr and herdr-core on your computer through [Collie](https://github.com/AltanS/collie). The one-command setup for the computer side is [mithyer/dogr](https://github.com/mithyer/dogr). The iOS app is a separate app and codebase; it is not part of this repository. More at [dogr.dev](https://dogr.dev).

## Getting it

| Platform | State | Where |
|---|---|---|
| macOS (Apple Silicon and Intel, macOS 12 or later) | Signed by the developer and checked by Apple; updates itself | [dogr.dev/desktop](https://dogr.dev/desktop) |
| Windows (`x86_64`) | Preview (unsigned): per-user Inno Setup installer (downloads the Microsoft Visual C++ x64 Redistributable when missing) and portable ZIP; updates itself in place via verified ZIPs | [dogr.dev/desktop](https://dogr.dev/desktop) |
| Linux (`x86_64` and `arm64`) | Preview (unsigned): portable `.tar.gz` packages built by CI with `./dogr/install.sh`; updates itself in place via verified `.tar.gz` archives | [dogr.dev/desktop](https://dogr.dev/desktop) (see also [`docs/direct-release.md`](docs/direct-release.md)) |

## Building from source

Clone recursively so `vendor/ghostty` and `dogr-shell` are present:

```sh
git clone --recursive https://github.com/mithyer/dogr-desktop.git
cd dogr-desktop
```

1. Install the Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml).
2. Install the pinned Zig `0.17.1` toolchain:
   - macOS and Linux: run `./tools/install-zig.sh`
   - Windows: see [`tools/setup-windows-build.ps1`](tools/setup-windows-build.ps1) and [`docs/windows-port.md`](docs/windows-port.md)
3. On Linux (Ubuntu/Debian), install the native Wayland/XKB/Vulkan/font development packages used in [the CI workflow](.github/workflows/macos-publish.yml):
   `pkg-config`, `clang`, `libclang-dev`, `libxcb1-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libwayland-dev`, `libvulkan-dev`, `libfontconfig-dev`, `libfreetype-dev`, `mesa-vulkan-drivers`.
4. Build and test:

```sh
cargo test --locked --workspace
cargo build --release --locked -p dogr-app
```

**Running a build from source.** By default the app connects to your own herdr-core (the session named `default`) and attaches to its real terminals. To try a build without touching them, give it a scratch core and a scratch settings folder:

```sh
DOGR_SESSION=scratch DOGR_CONFIG_DIR="$(mktemp -d)" cargo run -p dogr-app
```

It needs herdr-core on this computer; if it is missing, the app shows an install page. Rex servers are added afterwards as machines.

## Repository layout

| Path | What it holds |
|---|---|
| `crates/dogr-app` | The program: window, the three columns, Commander integration, session and clipboard panels, settings, the add-machine page, notifications, updates |
| `crates/dogr-term` | The terminal screen (libghostty state) and its drawing: pictures, links, search (including alternate-screen regex), scroll bar |
| `crates/dogr-theme` | Herdr theme files and the shipped theme catalog |
| `crates/dogr-hc` | What the window needs from herdr-core and dogr-backend beside the library: version checks, installing them, git, agents and worktrees run on a machine |
| `crates/dogr-remote` | Adding machines and installing herdr-core or dogr-backend over the system `ssh` |
| `crates/dogr-platform` | One small module for each difference between operating systems |
| `crates/ghostty-sys` | Bindings to libghostty-vt, built from `vendor/ghostty` with Zig |
| `crates/dogr-kit` | Reserved for a future chat view; nothing depends on it |
| `dogr-shell/` | The backend library (submodule, [its own repository](https://github.com/mithyer/dogr-shell)) |
| `dogr-backend/` | Optional backend submodule (`dgrn`, [its own repository](https://github.com/mithyer/dogr-backend), skipped by default recursive clone) |
| `resources/` | Reviewed snapshots of the shared texts, themes and icon |

## Documentation and contributing

- [`AGENTS.md`](AGENTS.md): repository rules (English only for code, comments, documents and commit messages; run `tools/install-hooks.sh` once per clone), the local configuration model, testing isolation, and release procedures (`tools/desktop-publish.py`).
- [`docs/design.md`](docs/design.md): architecture, design decisions, and verification records.
- [`docs/dogr-shell-adoption.md`](docs/dogr-shell-adoption.md): how the app moved onto `dogr-shell` and what each backend offers.
- [`docs/direct-release.md`](docs/direct-release.md): public distribution, code signing, notarization, Linux packaging, and auto-update design.

Before a commit run `cargo fmt --check`, `cargo clippy --workspace --all-targets` and `cargo test --workspace`.

## Code signing policy

macOS releases are signed with the developer's Apple Developer ID certificate and notarized by Apple.

Windows (`x86_64`) and Linux preview packages are **currently unsigned** (Windows shows a SmartScreen warning until code signing is enabled).

- **Scope and provenance**: Official Windows release artifacts (`Dogr.exe` and the Inno Setup installer) are built strictly on GitHub-hosted runners (`windows-2022` in [the release workflow](.github/workflows/macos-publish.yml)) from committed, reviewed source in `mithyer/dogr-desktop`. The workflow includes [SignPath.io](https://signpath.io/) / [SignPath Foundation](https://signpath.org/) integration gated on `SIGNPATH_PROJECT_SLUG`, reserved for re-application once the repository meets SignPath Foundation's visibility criteria.
- **Team roles**:
  - **Committers and reviewers**: Project maintainer (`@mithyer`). External contributions are accepted only via pull requests reviewed and merged by the maintainer.
  - **Approvers**: Project maintainer (`@mithyer`), who dispatches release workflows and approves signing requests once enabled.
- **Privacy policy**: Dogr Desktop collects no telemetry, analytics, ads, or personal data, and sends nothing to our servers (when automatic update checks are enabled, macOS, Windows, and Linux check only the public release feed at `raw.githubusercontent.com`). See the project privacy policy at [dogr.dev/privacy](https://dogr.dev/privacy/).

## License and credits

Dogr Desktop is licensed under the [Apache License 2.0](LICENSE). Third-party attributions and copied upstream notices are recorded in [`NOTICE`](NOTICE) and [`resources/third-party-notices.json`](resources/third-party-notices.json); parts of the terminal and theme code come from [herdr-app](https://github.com/herdrdev/herdr-app) (Apache-2.0).

Dogr is an independent project. It is not made by, or affiliated with, Herdr or Herdr, Inc., or with the makers of Rex. "Herdr" and "Rex" are the names of their products.
