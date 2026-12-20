use async_trait::async_trait;
use webext_core::api::notifications::NotificationOptions;
use webext_core::{ExtensionId, WebExtResult};

/// Browser engine interface for `notifications.*`.
#[async_trait]
pub trait NotificationsHost: Send + Sync {
    async fn create(
        &self,
        extension_id: &ExtensionId,
        notification_id: Option<String>,
        options: NotificationOptions,
    ) -> WebExtResult<String>;

    async fn update(
        &self,
        extension_id: &ExtensionId,
        notification_id: &str,
        options: NotificationOptions,
    ) -> WebExtResult<bool>;

    async fn clear(
        &self,
        extension_id: &ExtensionId,
        notification_id: &str,
    ) -> WebExtResult<bool>;

    async fn get_all(&self, extension_id: &ExtensionId) -> WebExtResult<Vec<String>>;
}
