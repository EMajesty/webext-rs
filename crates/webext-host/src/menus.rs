use async_trait::async_trait;
use webext_core::api::menus::{CreateMenuProperties, UpdateMenuProperties};
use webext_core::{ExtensionId, MenuItemId, WebExtResult};

/// Browser engine interface for unified `menus.*` and `contextMenus.*`.
#[async_trait]
pub trait MenusHost: Send + Sync {
    async fn create(
        &self,
        extension_id: &ExtensionId,
        props: CreateMenuProperties,
    ) -> WebExtResult<MenuItemId>;

    async fn update(
        &self,
        extension_id: &ExtensionId,
        id: MenuItemId,
        props: UpdateMenuProperties,
    ) -> WebExtResult<()>;

    async fn remove(&self, extension_id: &ExtensionId, id: MenuItemId) -> WebExtResult<()>;

    async fn remove_all(&self, extension_id: &ExtensionId) -> WebExtResult<()>;
}
