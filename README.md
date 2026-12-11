# Dogr Desktop

An open-source (Apache-2.0) native GPUI client for terminals and coding agents running locally or over SSH on macOS (Apple Silicon and Intel), Windows (`x86_64`), and Linux (`x86_64` and `arm64`). It is the desktop sibling of the Dogr iOS app.

Terminals run through a backend chosen per machine: [herdr-core](https://github.com/herdrdev/herdr-core) (`hc`) or a [Rex](https://www.superlogical.com/rex/docs/reference/api) server, connected through the Apache-2.0 [`dogr-shell`](https://github.com/mithyer/dogr-shell) library (`dogr-shell/`). The UI is built with [gpui-kit](https://github.com/longbridge/gpui-kit) (`gpui-fast`) and terminal rendering uses libghostty (`vendor/ghostty`).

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

## Releases and documentation

- [`AGENTS.md`](AGENTS.md): repository rules, local configuration model, testing isolation, and release procedures (`tools/desktop-publish.py`).
- [`docs/design.md`](docs/design.md): architecture, design decisions, and verification records.
- [`docs/direct-release.md`](docs/direct-release.md): public distribution, code signing, notarization, Linux packaging, and auto-update design.

## License

Dogr Desktop is licensed under the [Apache License 2.0](LICENSE). Third-party attributions and copied upstream notices are recorded in [`NOTICE`](NOTICE) and [`resources/third-party-notices.json`](resources/third-party-notices.json).
