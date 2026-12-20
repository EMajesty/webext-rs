use async_trait::async_trait;
use webext_core::api::windows::{CreateWindowData, UpdateWindowInfo, Window, WindowGetInfo};
use webext_core::{WebExtResult, WindowId};

/// Browser engine interface for the `windows.*` WebExtension API.
#[async_trait]
pub trait WindowsHost: Send + Sync {
    async fn get(&self, window_id: WindowId, info: WindowGetInfo) -> WebExtResult<Window>;

    async fn get_current(&self, info: WindowGetInfo) -> WebExtResult<Window>;

    async fn get_last_focused(&self, info: WindowGetInfo) -> WebExtResult<Window>;

    async fn get_all(&self, info: WindowGetInfo) -> WebExtResult<Vec<Window>>;

    async fn create(&self, data: CreateWindowData) -> WebExtResult<Window>;

    async fn update(&self, window_id: WindowId, info: UpdateWindowInfo) -> WebExtResult<Window>;

    async fn remove(&self, window_id: WindowId) -> WebExtResult<()>;
}
