use async_trait::async_trait;
use webext_core::api::web_request::WebRequestListenerSpec;
use webext_core::{ExtensionId, WebExtResult};

/// Browser engine interface for registering `webRequest.*` network listeners with the browser's
/// networking stack.
#[async_trait]
pub trait WebRequestHost: Send + Sync {
    async fn add_listener(
        &self,
        extension_id: &ExtensionId,
        spec: WebRequestListenerSpec,
    ) -> WebExtResult<()>;

    async fn remove_listener(
        &self,
        extension_id: &ExtensionId,
        listener_id: &str,
    ) -> WebExtResult<()>;

    async fn handler_behavior_changed(&self, _extension_id: &ExtensionId) -> WebExtResult<()> {
        Ok(())
    }
}
