use async_trait::async_trait;
use serde_json::Value;
use webext_core::api::runtime::{BrowserInfo, PlatformInfo};
use webext_core::{ExtensionId, WebExtError, WebExtResult};

/// Core browser runtime & platform hooks that every browser engine must provide.
#[async_trait]
pub trait RuntimeHost: Send + Sync {
    /// URL scheme used for extension-origin URLs (e.g. `"chrome-extension"`, `"moz-extension"`, or `"webext"`).
    fn extension_url_scheme(&self) -> &str {
        "webext"
    }

    /// Current browser UI locale (BCP 47 / underscore tag, e.g. `"en-US"`).
    fn ui_locale(&self) -> String {
        "en-US".to_owned()
    }

    /// Preferred accept languages in order (`i18n.getAcceptLanguages`).
    async fn accept_languages(&self) -> WebExtResult<Vec<String>> {
        Ok(vec![self.ui_locale()])
    }

    /// OS and CPU architecture metadata (`runtime.getPlatformInfo`).
    async fn platform_info(&self) -> WebExtResult<PlatformInfo> {
        Ok(PlatformInfo::default())
    }

    /// Browser product identification (`runtime.getBrowserInfo`).
    async fn browser_info(&self) -> WebExtResult<BrowserInfo>;

    /// Opens the extension's options page (`runtime.openOptionsPage`).
    async fn open_options_page(
        &self,
        extension_id: &ExtensionId,
        options_url: &str,
        open_in_tab: bool,
    ) -> WebExtResult<()>;

    /// Requests reloading the extension's background & views (`runtime.reload`).
    async fn reload_extension(&self, _extension_id: &ExtensionId) -> WebExtResult<()> {
        Ok(())
    }

    /// Sends a single native messaging request (`runtime.sendNativeMessage`).
    async fn send_native_message(
        &self,
        _extension_id: &ExtensionId,
        application: &str,
        _message: Value,
    ) -> WebExtResult<Value> {
        Err(WebExtError::UnsupportedApi {
            api: format!("runtime.sendNativeMessage({application})"),
        })
    }

    /// Returns the current epoch timestamp in milliseconds (can be mocked for deterministic testing).
    fn now_ms(&self) -> u64 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

/// Optional asset loader allowing the runtime to read packaged files from an extension
/// (e.g. `_locales/en/messages.json`, static DNR ruleset JSON files, content scripts, icons).
#[async_trait]
pub trait ExtensionAssetLoader: Send + Sync {
    /// Reads a UTF-8 text asset relative to the extension package root.
    async fn read_text(&self, extension_id: &ExtensionId, rel_path: &str) -> WebExtResult<String>;

    /// Reads raw binary asset bytes relative to the extension package root.
    /// Defaults to delegating to [`Self::read_text`].
    async fn read_bytes(&self, extension_id: &ExtensionId, rel_path: &str) -> WebExtResult<Vec<u8>> {
        self.read_text(extension_id, rel_path)
            .await
            .map(String::into_bytes)
    }
}
