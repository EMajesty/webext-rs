use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashMap;
use webext_core::api::storage::{StorageAreaName, StorageChange, StorageKeys};
use webext_core::{ExtensionId, WebExtResult};

/// Browser engine interface for `storage.local`, `storage.sync`, `storage.session`, and `storage.managed`.
///
/// Mutating methods (`set`, `remove`, `clear`) return the per-key [`StorageChange`] delta map
/// so `webext-runtime` can automatically emit `storage.onChanged` events to extension listeners.
#[async_trait]
pub trait StorageHost: Send + Sync {
    async fn get(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        keys: StorageKeys,
    ) -> WebExtResult<HashMap<String, Value>>;

    async fn set(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        items: HashMap<String, Value>,
    ) -> WebExtResult<HashMap<String, StorageChange>>;

    async fn remove(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        keys: Vec<String>,
    ) -> WebExtResult<HashMap<String, StorageChange>>;

    async fn clear(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
    ) -> WebExtResult<HashMap<String, StorageChange>>;

    async fn get_bytes_in_use(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        keys: Option<Vec<String>>,
    ) -> WebExtResult<usize>;
}
