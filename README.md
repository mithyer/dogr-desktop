# Dogr Desktop

A native desktop app (macOS first, Linux and Windows later) for terminals and coding agents that run
on this computer or on machines reached over SSH. It is the desktop sibling of the Dogr iOS app and a
submodule of the `herdogr-v2` repository.

Terminals are run by a backend that the person chooses when a machine is added: [herdr-core](https://github.com/herdrdev/herdr-core)
(`hc`) or a [Rex](https://www.superlogical.com/rex/docs/reference/api) server. Both are reached through the
[dogr-shell](https://github.com/mithyer/dogr-shell) library (`dogr-shell/`, a public submodule), so the window above the
choice is the same. The window is drawn with GPUI through [gpui-kit](https://github.com/longbridge/gpui-kit) (the
`gpui-fast` engine).

Read AGENTS.md for the scope, the layout and the rules, and `docs/design.md` for the design, the decisions, the
verification results and the current status.
