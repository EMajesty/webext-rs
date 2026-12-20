use async_trait::async_trait;
use webext_core::api::offscreen::CreateOffscreenDocumentParams;
use webext_core::{ExtensionId, WebExtResult};

/// Browser engine interface for MV3 `offscreen.*` documents.
#[async_trait]
pub trait OffscreenHost: Send + Sync {
    async fn create_document(
        &self,
        extension_id: &ExtensionId,
        params: CreateOffscreenDocumentParams,
    ) -> WebExtResult<()>;

    async fn close_document(&self, extension_id: &ExtensionId) -> WebExtResult<()>;

    async fn has_document(&self, extension_id: &ExtensionId) -> WebExtResult<bool>;
}
