//! One small module per operating-system difference (secret storage, notifications, keeping
//! the computer awake, opening links). Shared code never uses `#[cfg(target_os)]` directly.

pub mod clock;
pub mod dirs;
pub mod path;
pub mod pointer;
pub mod process;
pub mod reveal;
pub mod spawn;
pub mod ssh;
