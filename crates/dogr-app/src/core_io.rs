//! The terminal view's way to its program over one channel of a herdr-core connection.
use dogr_hc::Core;
use dogr_term::view::TerminalIo;
use std::sync::Arc;
/// One attached terminal of a [`Core`] connection, as the terminal view sees it.
pub struct CoreIo {
    /// The connection to herdr-core.
    pub core: Arc<Core>,
    /// The terminal's channel on that connection.
    pub channel: u32,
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
    fn cell_size(&self, width: u32, height: u32) {
        // Only the cell: the core keeps the colours it was given at attach (none yet, see docs/design.md).
        self.core
            .facts(self.channel, &serde_json::json!({"cell": [width, height]}));
    }
}
