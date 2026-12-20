use async_trait::async_trait;
use webext_core::api::scripting::{
    ContentScriptFilter, CssInjection, InjectionResult, RegisteredContentScript, ScriptInjection,
};
use webext_core::{ExtensionId, WebExtResult};

/// Browser engine interface for `scripting.*` (and MV2 `tabs.executeScript` / `tabs.insertCSS` bridge).
#[async_trait]
pub trait ScriptingHost: Send + Sync {
    async fn execute_script(
        &self,
        extension_id: &ExtensionId,
        injection: ScriptInjection,
    ) -> WebExtResult<Vec<InjectionResult>>;

    async fn insert_css(
        &self,
        extension_id: &ExtensionId,
        injection: CssInjection,
    ) -> WebExtResult<()>;

    async fn remove_css(
        &self,
        extension_id: &ExtensionId,
        injection: CssInjection,
    ) -> WebExtResult<()>;

    async fn register_content_scripts(
        &self,
        extension_id: &ExtensionId,
        scripts: Vec<RegisteredContentScript>,
    ) -> WebExtResult<()>;

    async fn update_content_scripts(
        &self,
        extension_id: &ExtensionId,
        scripts: Vec<RegisteredContentScript>,
    ) -> WebExtResult<()>;

    async fn unregister_content_scripts(
        &self,
        extension_id: &ExtensionId,
        filter: ContentScriptFilter,
    ) -> WebExtResult<()>;

    async fn get_registered_content_scripts(
        &self,
        extension_id: &ExtensionId,
        filter: ContentScriptFilter,
    ) -> WebExtResult<Vec<RegisteredContentScript>>;
}
