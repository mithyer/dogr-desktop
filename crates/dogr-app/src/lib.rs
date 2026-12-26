//! Dogr Desktop's app layer: the main window (three columns) and what ties the terminal view (`dogr-term`) to a
//! herdr-core connection (`dogr-hc`).
//!
//! The binary is `main.rs`; the examples in `examples/` use the same library.
pub mod about;
pub mod access_buttons;
pub mod access_toast;
pub mod add_panel;
pub mod agent_dots;
pub mod app_install;
pub mod app_update;
pub mod attached_io;
pub mod backend;
pub mod backend_toast;
pub mod backends;
/// The lines of a card with a commander, as plain data.
pub mod card_lines;
pub mod choice;
/// The floating clipboard panel's geometry rules (position, edge/corner resize limits and internal split width).
pub mod clip_bounds;
/// The clipboard panel: the list and the editor of one machine's clipboard.
pub mod clip_panel;
/// Where a machine's clipboard is kept (this computer's disk, or another machine through `machine.exec`).
pub mod clip_store;
/// The clipboard panel's items as plain data (names, paths, order, limits).
pub mod clipboard;
pub mod commander;
pub mod commands;
pub mod community;
/// The questions and final answers of a coding agent's session, read from its session file.
pub mod conversation;
pub mod conversation_panel;
pub mod core_toast;
pub mod dgrm_tool;
pub mod dgrn_hosts;
pub mod dgrn_link;
pub mod dgrn_world;
pub mod dgrs_tool;
pub mod find;
pub mod folder;
pub mod goto;
pub mod groups;
pub mod history_io;
pub mod hollow;
pub mod hover_tip;
pub mod i18n;
pub mod icons;
pub mod identity;
pub mod layout;
pub mod layout_io;
pub mod menu;
pub mod missing;
pub mod model;
pub mod notify;
pub mod palette;
pub mod pop_window;
pub mod pump;
pub mod quick;
pub mod quick_panel;
pub mod read_source;
pub mod reorder;
pub mod rex_hosts;
pub mod rex_install;
pub mod rex_layout;
pub mod rex_link;
pub mod rex_probe;
pub mod rex_world;
pub mod seen_share;
pub mod session;
/// Which session of its agent a pane shows, asked from the pane's backend.
pub mod session_ask;
/// Where the session files of a pane are: this computer, or the pane's machine.
pub mod session_files;
pub mod settings;
pub mod settings_panel;
pub mod setup;
pub mod sha256;
pub mod size_note;
pub mod split;
pub mod status_dot;
pub mod store;
#[cfg(test)]
pub mod testing;
pub mod theme_picker;
pub mod tools;
/// A conversation as text for a terminal screen (Markdown to styled lines).
/// Moves an agent's own screen to a question or an answer that was clicked in the conversation panel.
pub mod turn_jump;
pub mod turn_text;
pub mod ui;
pub mod unseen;
pub mod update_toast;
pub mod version_note;
pub mod workspaces;
pub mod world_view;
