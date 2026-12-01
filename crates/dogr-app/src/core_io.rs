//! The terminal view's way to its program over one channel of a herdr-core connection.
use base64::Engine as _;
use dogr_hc::Core;
use dogr_term::paste::Upload;
use dogr_term::view::TerminalIo;
use std::sync::Arc;
use std::time::Duration;

/// How long the core may take to send one file to another machine (`terminal.put`).
const PUT_TIMEOUT: Duration = Duration::from_secs(60);
/// One attached terminal of a [`Core`] connection, as the terminal view sees it.
pub struct CoreIo {
    /// The connection to herdr-core.
    pub core: Arc<Core>,
    /// The terminal's channel on that connection.
    pub channel: u32,
    /// The terminal's address (`t7`, or `machine/t7` for one on another machine): the core needs it to put a file
    /// beside the terminal.
    pub terminal: String,
}

/// Whether a terminal address names a terminal on another machine (`machine/t7`).
///
/// # Parameters
/// - `address`: the terminal's address.
// TEST:core_io::tests[only_a_machine_slash_address_is_remote]
pub fn is_remote(address: &str) -> bool {
    address.contains('/')
}

/// Sends one local file to the machine a terminal runs on, with `terminal.put`, and returns the path it has there.
///
/// It blocks until the core answers, so it runs on a background thread (the view's paste does that).
// TEST:tests/put_file.rs[a_file_put_beside_a_terminal_lands_with_its_bytes] (live, `--ignored`)
///
/// # Parameters
/// - `core`: the connection to the core.
/// - `terminal`: the terminal's address.
/// - `path`: the local file.
///
/// # Returns
/// The file's path on the terminal's machine, or why it could not be sent.
pub fn put_file(core: &Core, terminal: &str, path: &std::path::Path) -> Result<String, String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the file has no name")?;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let reply = core
        .call_timeout(
            "terminal.put",
            serde_json::json!({"terminal": terminal, "name": name, "data": data}),
            PUT_TIMEOUT,
        )
        .map_err(|e| format!("{e:#}"))?;
    reply["path"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "the core gave no path".to_owned())
}
impl TerminalIo for CoreIo {
    fn input(&self, bytes: &[u8]) {
        self.core.input(self.channel, bytes);
    }
    fn automatic_input(&self, bytes: &[u8]) {
        self.core.automatic_input(self.channel, bytes);
    }
    fn credit(&self, n: usize) {
        self.core.credit(self.channel, n);
    }
    fn resize(&self, cols: u16, rows: u16) {
        self.core.resize(self.channel, cols, rows);
    }
    fn focus(&self, focused: bool) {
        // The core counts "gained focus" as being active, which gives this window the size of a shared terminal.
        self.core.focus(self.channel, focused);
    }
    fn cell_size(&self, width: u32, height: u32) {
        // Only the cell: the core keeps the colours it was given at attach (none yet, see docs/design.md).
        self.core
            .facts(self.channel, &serde_json::json!({"cell": [width, height]}));
    }
    fn uploader(&self) -> Option<Upload> {
        if !is_remote(&self.terminal) {
            return None;
        }
        let core = self.core.clone();
        let terminal = self.terminal.clone();
        Some(Arc::new(move |path| put_file(&core, &terminal, path)))
    }
}

#[cfg(test)]
mod tests {
    use super::is_remote;

    #[test]
    fn only_a_machine_slash_address_is_remote() {
        assert!(!is_remote("t7"));
        assert!(!is_remote("t7k"));
        assert!(is_remote("studio/t7"));
    }
}
