//! Transport for Dogr's own per-session workspace layout document. The core treats its contents as opaque JSON.

use crate::Core;
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::time::Duration;

/// Dogr's document, deliberately separate from the herdr-app layout.
pub const DOCUMENT: &str = "dogr-workspaces";
/// A document request must not wait indefinitely for an SSH connection.
const TIMEOUT: Duration = Duration::from_secs(3);

/// A successful document read, including the version used for optimistic writes.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    /// Core's compare-and-set version; zero means the document does not exist yet.
    pub version: u64,
    /// The JSON value, null only for an uninitialized document.
    pub value: Value,
}

/// The owning session and its latest readable document, under the machine's display key in the world.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// The persistent core ID, also accepted by remote RPC routing. Names can be reused by another machine.
    pub id: String,
    /// Whether this is another core reached through the local core.
    pub remote: bool,
    /// No value until a read succeeds; a failed read is not an empty document.
    pub document: Option<Document>,
}

impl Source {
    /// Reads the Dogr document on the owning core.
    ///
    /// # Parameters
    /// - `core`: the connected local core client.
    ///
    /// # Returns
    /// The current version and value, or an RPC/response error.
    pub fn read(&self, core: &Core) -> Result<Document> {
        let answer = core.call_timeout("doc.get", self.params(), TIMEOUT)?;
        let version = answer["version"]
            .as_u64()
            .ok_or_else(|| anyhow!("invalid Dogr layout document version"))?;
        let value = answer
            .get("value")
            .ok_or_else(|| anyhow!("missing Dogr layout document value"))?
            .clone();
        Ok(Document { version, value })
    }

    /// Writes the Dogr document only if the core still holds the given version.
    ///
    /// # Parameters
    /// - `core`: the connected local core client.
    /// - `version`: the version returned by the last read.
    /// - `value`: the new document value.
    ///
    /// # Returns
    /// The saved document or an error; core returns `conflict` for a stale version.
    pub fn write(&self, core: &Core, version: u64, value: Value) -> Result<Document> {
        let mut params = self.params();
        params["version"] = version.into();
        params["value"] = value.clone();
        let answer = core.call_timeout("doc.set", params, TIMEOUT)?;
        let version = answer["version"]
            .as_u64()
            .ok_or_else(|| anyhow!("invalid saved Dogr layout document version"))?;
        Ok(Document { version, value })
    }

    /// Routes remote calls by permanent ID rather than by an editable machine name.
    fn params(&self) -> Value {
        let mut params = json!({"name": DOCUMENT});
        if self.remote {
            params["on"] = self.id.as_str().into();
        }
        params
    }
}
