use crate::extension::LoadedExtension;
use crate::handlers;
use crate::manager::ExtensionManager;
use serde::de::DeserializeOwned;
use serde_json::Value;
use webext_core::{
    ApiPermission, CallerContext, ExecutionContextType, RpcRequest, WebExtError, WebExtResult,
};
use webext_host::BrowserHost;

/// Routes incoming JSON/Value [`RpcRequest`]s to subsystem handlers while enforcing
/// extension lifecycle state, execution context restrictions, API permissions, and host permissions.
pub struct RpcDispatcher<'a, H: BrowserHost> {
    pub(crate) manager: &'a ExtensionManager<H>,
}

impl<'a, H: BrowserHost> RpcDispatcher<'a, H> {
    pub fn new(manager: &'a ExtensionManager<H>) -> Self {
        Self { manager }
    }

    pub async fn dispatch(&self, req: RpcRequest) -> WebExtResult<Value> {
        let ext = self.require_enabled_extension(&req.caller.extension_id)?;

        // Enforce content script API surface restrictions
        if req.caller.context_type == ExecutionContextType::ContentScript
            && !is_allowed_in_content_script(&req.method)
        {
            return Err(WebExtError::ContextNotAllowed {
                method: req.method,
                context: req.caller.context_type.as_str().to_owned(),
            });
        }

        let (namespace, rest) = req
            .method
            .split_once('.')
            .ok_or_else(|| WebExtError::UnsupportedMethod {
                method: req.method.clone(),
            })?;

        match namespace {
            "__events" => handlers::core::dispatch_events(self, &ext, &req.caller, rest, req.args),
            "runtime" => handlers::core::dispatch_runtime(self, &ext, &req.caller, rest, req.args).await,
            "storage" => handlers::core::dispatch_storage(self, &ext, &req.caller, rest, req.args).await,
            "permissions" => {
                handlers::core::dispatch_permissions(self, &ext, &req.caller, rest, req.args).await
            }
            "i18n" => handlers::core::dispatch_i18n(self, &ext, &req.caller, rest, req.args).await,
            "tabs" => handlers::ui::dispatch_tabs(self, &ext, &req.caller, rest, req.args).await,
            "windows" => {
                handlers::ui::dispatch_windows(self, &ext, &req.caller, rest, req.args).await
            }
            "action" | "browserAction" | "pageAction" => {
                handlers::ui::dispatch_action(self, &ext, namespace, rest, req.args).await
            }
            "menus" | "contextMenus" => {
                handlers::ui::dispatch_menus(self, &ext, namespace, rest, req.args).await
            }
            "bookmarks" => handlers::ui::dispatch_bookmarks(self, &ext, rest, req.args).await,
            "history" => handlers::ui::dispatch_history(self, &ext, rest, req.args).await,
            "scripting" => {
                handlers::content_net::dispatch_scripting(self, &ext, rest, req.args).await
            }
            "webRequest" => {
                handlers::content_net::dispatch_web_request(self, &ext, &req.caller, rest, req.args)
                    .await
            }
            "declarativeNetRequest" => {
                handlers::content_net::dispatch_dnr(self, &ext, rest, req.args).await
            }
            "cookies" => handlers::content_net::dispatch_cookies(self, &ext, rest, req.args).await,
            "alarms" => handlers::content_net::dispatch_alarms(self, &ext, rest, req.args).await,
            "webNavigation" => {
                handlers::extended::dispatch_web_navigation(self, &ext, rest, req.args).await
            }
            "commands" => handlers::extended::dispatch_commands(self, &ext, rest, req.args).await,
            "notifications" => {
                handlers::extended::dispatch_notifications(self, &ext, rest, req.args).await
            }
            "downloads" => {
                handlers::extended::dispatch_downloads(self, &ext, rest, req.args).await
            }
            "sidePanel" => {
                handlers::extended::dispatch_side_panel(self, &ext, rest, req.args).await
            }
            "offscreen" => {
                handlers::extended::dispatch_offscreen(self, &ext, rest, req.args).await
            }
            "management" => {
                handlers::extended::dispatch_management(self, &ext, rest, req.args).await
            }
            _ => Err(WebExtError::UnsupportedMethod { method: req.method }),
        }
    }

    pub(crate) fn require_enabled_extension(
        &self,
        ext_id: &webext_core::ExtensionId,
    ) -> WebExtResult<LoadedExtension> {
        let ext = self
            .manager
            .get_extension(ext_id)
            .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
        if !ext.is_enabled() {
            return Err(WebExtError::ExtensionDisabled(ext_id.to_string()));
        }
        Ok(ext)
    }

    pub(crate) fn require_api_permission(
        &self,
        ext: &LoadedExtension,
        perm: ApiPermission,
        method: &str,
    ) -> WebExtResult<()> {
        if ext.permissions.has_api(&perm) {
            Ok(())
        } else {
            Err(WebExtError::PermissionDenied {
                permission: perm.to_string(),
                method: method.to_owned(),
            })
        }
    }

    pub(crate) fn require_host_permission(
        &self,
        ext: &LoadedExtension,
        url: &str,
        tab_id: Option<webext_core::TabId>,
    ) -> WebExtResult<()> {
        if ext.has_host_access(url, tab_id) {
            Ok(())
        } else {
            Err(WebExtError::HostPermissionDenied {
                url: url.to_owned(),
            })
        }
    }

    pub(crate) fn parse_args<T: DeserializeOwned>(method: &str, args: Value) -> WebExtResult<T> {
        serde_json::from_value(args).map_err(|e| WebExtError::invalid_args(method, e.to_string()))
    }

    pub(crate) async fn build_sender(
        &self,
        caller: &CallerContext,
    ) -> webext_core::api::runtime::MessageSender {
        let tab = match (caller.tab_id, self.manager.host.tabs()) {
            (Some(tid), Some(tabs)) => tabs.get(tid).await.ok(),
            _ => None,
        };
        let origin = caller.url.as_deref().and_then(|u| {
            url::Url::parse(u)
                .ok()
                .map(|parsed| parsed.origin().ascii_serialization())
        });
        webext_core::api::runtime::MessageSender {
            id: Some(caller.extension_id.clone()),
            url: caller.url.clone(),
            origin,
            frame_id: caller.frame_id,
            tab,
        }
    }
}

fn is_allowed_in_content_script(method: &str) -> bool {
    matches!(
        method,
        "__events.addListener"
            | "__events.removeListener"
            | "runtime.getManifest"
            | "runtime.getURL"
            | "runtime.sendMessage"
            | "runtime.messageResponse"
            | "runtime.connect"
            | "runtime.portPostMessage"
            | "runtime.portDisconnect"
            | "i18n.getMessage"
            | "i18n.getUILanguage"
            | "i18n.getAcceptLanguages"
    ) || method.starts_with("storage.")
}
