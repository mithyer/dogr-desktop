//! Dogr Desktop's app layer: the main window (three columns) and what ties the terminal view (`dogr-term`) to a
//! herdr-core connection (`dogr-hc`).
//!
//! The binary is `main.rs`; the examples in `examples/` use the same library.
pub mod about;
pub mod add_panel;
pub mod agent_dots;
pub mod app_install;
pub mod app_update;
pub mod attached_io;
pub mod backend;
pub mod choice;
pub mod commands;
pub mod core_toast;
pub mod find;
pub mod folder;
pub mod goto;
pub mod groups;
pub mod hollow;
pub mod hover_tip;
pub mod i18n;
pub mod icons;
pub mod identity;
pub mod layout;
pub mod layout_io;
pub mod menu;
pub mod model;
pub mod notify;
pub mod palette;
pub mod pop_window;
pub mod pump;
pub mod quick;
pub mod quick_panel;
pub mod reorder;
pub mod rex_hosts;
pub mod rex_layout;
pub mod rex_link;
pub mod rex_probe;
pub mod rex_world;
pub mod session;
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
pub mod ui;
pub mod unseen;
pub mod update_toast;
pub mod version_note;
pub mod workspaces;
pub mod world_view;
