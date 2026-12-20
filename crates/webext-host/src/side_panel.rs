use async_trait::async_trait;
use webext_core::api::side_panel::{OpenSidePanelOptions, SidePanelBehavior, SidePanelOptions};
use webext_core::{ExtensionId, TabId, WebExtResult};

/// Browser engine interface for MV3 `sidePanel.*`.
#[async_trait]
pub trait SidePanelHost: Send + Sync {
    async fn set_options(
        &self,
        extension_id: &ExtensionId,
        options: SidePanelOptions,
    ) -> WebExtResult<()>;

    async fn get_options(
        &self,
        extension_id: &ExtensionId,
        tab_id: Option<TabId>,
    ) -> WebExtResult<SidePanelOptions>;

    async fn set_panel_behavior(
        &self,
        extension_id: &ExtensionId,
        behavior: SidePanelBehavior,
    ) -> WebExtResult<()>;

    async fn get_panel_behavior(
        &self,
        extension_id: &ExtensionId,
    ) -> WebExtResult<SidePanelBehavior>;

    async fn open(
        &self,
        extension_id: &ExtensionId,
        options: OpenSidePanelOptions,
    ) -> WebExtResult<()>;
}
