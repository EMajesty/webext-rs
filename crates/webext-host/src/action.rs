use async_trait::async_trait;
use webext_core::api::action::{
    ActionTabDetails, ColorValue, SetBadgeColorDetails, SetBadgeTextDetails, SetIconDetails,
    SetPopupDetails, SetTitleDetails,
};
use webext_core::{ExtensionId, TabId, WebExtResult};

/// Browser engine interface for the unified MV3 `action.*` and MV2 `browserAction.*`/`pageAction.*` APIs.
#[async_trait]
pub trait ActionHost: Send + Sync {
    async fn set_title(
        &self,
        extension_id: &ExtensionId,
        details: SetTitleDetails,
    ) -> WebExtResult<()>;

    async fn get_title(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<String>;

    async fn set_popup(
        &self,
        extension_id: &ExtensionId,
        details: SetPopupDetails,
    ) -> WebExtResult<()>;

    async fn get_popup(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<String>;

    async fn set_badge_text(
        &self,
        extension_id: &ExtensionId,
        details: SetBadgeTextDetails,
    ) -> WebExtResult<()>;

    async fn get_badge_text(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<String>;

    async fn set_badge_background_color(
        &self,
        extension_id: &ExtensionId,
        details: SetBadgeColorDetails,
    ) -> WebExtResult<()>;

    async fn get_badge_background_color(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<ColorValue>;

    async fn set_icon(
        &self,
        extension_id: &ExtensionId,
        details: SetIconDetails,
    ) -> WebExtResult<()>;

    async fn enable(&self, extension_id: &ExtensionId, tab_id: Option<TabId>) -> WebExtResult<()>;

    async fn disable(&self, extension_id: &ExtensionId, tab_id: Option<TabId>) -> WebExtResult<()>;

    async fn is_enabled(
        &self,
        extension_id: &ExtensionId,
        tab_id: Option<TabId>,
    ) -> WebExtResult<bool>;
}
