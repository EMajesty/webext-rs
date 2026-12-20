use async_trait::async_trait;
use webext_core::api::alarms::{Alarm, AlarmCreateInfo};
use webext_core::{ExtensionId, WebExtResult};

/// Browser engine interface for `alarms.*`.
#[async_trait]
pub trait AlarmsHost: Send + Sync {
    async fn create(
        &self,
        extension_id: &ExtensionId,
        name: String,
        info: AlarmCreateInfo,
    ) -> WebExtResult<Alarm>;

    async fn get(&self, extension_id: &ExtensionId, name: &str) -> WebExtResult<Option<Alarm>>;

    async fn get_all(&self, extension_id: &ExtensionId) -> WebExtResult<Vec<Alarm>>;

    async fn clear(&self, extension_id: &ExtensionId, name: &str) -> WebExtResult<bool>;

    async fn clear_all(&self, extension_id: &ExtensionId) -> WebExtResult<bool>;
}
