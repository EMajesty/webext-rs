use async_trait::async_trait;
use webext_core::api::commands::CommandInfo;
use webext_core::{ExtensionId, WebExtResult};

/// Browser engine interface for `commands.*` keyboard shortcuts.
#[async_trait]
pub trait CommandsHost: Send + Sync {
    /// Returns the effective active commands (including any user-rebound shortcuts).
    async fn get_all(&self, extension_id: &ExtensionId) -> WebExtResult<Vec<CommandInfo>>;
}
