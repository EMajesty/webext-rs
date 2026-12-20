use serde::{Deserialize, Serialize};
use webext_core::api::scripting::{ExecutionWorld, RunAt};
use webext_core::{ExtensionId, TabId, WebExtResult};
use webext_host::BrowserHost;
use webext_runtime::{ExtensionManager, ResolvedAsset};

/// Name of the WebKit `UserContentManager` script message handler used for extension RPC.
pub const WEBKIT_RPC_HANDLER_NAME: &str = "webextRpc";

/// Returns the isolated WebKit `UserContentManager` script world name for `ext_id`.
///
/// Each extension executes its content scripts in its own isolated world sharing the page's DOM
/// without sharing JS globals or prototypes with the web page (`MAIN` world) or other extensions.
pub fn webkit_isolated_world_name(ext_id: &ExtensionId) -> String {
    format!("webext-isolated-{}", ext_id.as_str())
}

/// Wraps `webext-runtime`'s generated ES2020 bridge shim with WebKitGTK's
/// `window.webkit.messageHandlers.<handler>.postMessage(...)` native IPC transport.
///
/// The host binds the trusted `CallerContext` to the `(web_view_id, world_name)` registration
/// on the Rust side — JS never transmits caller privilege metadata.
pub fn generate_webkit_content_world_shim(base_shim_js: &str, handler_name: &str) -> String {
    let handler_json = serde_json::to_string(handler_name).unwrap_or_else(|_| "\"webextRpc\"".into());
    format!(
        r#"(function (global) {{
  "use strict";
  const HANDLER = {handler_json};
  global.__webext_invoke = function (untrustedRpcJson) {{
    const mh = global.webkit && global.webkit.messageHandlers && global.webkit.messageHandlers[HANDLER];
    if (!mh || typeof mh.postMessage !== "function") {{
      throw new Error("WebKitGTK messageHandler '" + HANDLER + "' is not registered");
    }}
    mh.postMessage(untrustedRpcJson);
  }};
}})(globalThis);
{base_shim_js}
"#
    )
}

/// WebKit `LoadEvent` stage mapped onto WebExtension `tabs.onUpdated` and `webNavigation.on*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WebKitLoadEvent {
    Started,
    Redirected,
    Committed,
    Finished,
}

/// Declarative script/CSS injection plan computed for a WebKit `WebView` + `UserContentManager`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebKitUserScriptPlan {
    pub extension_id: ExtensionId,
    /// `Some(world_name)` for `ISOLATED` content scripts, `None` for page `MAIN` world.
    pub world_name: Option<String>,
    pub run_at: RunAt,
    pub all_frames: bool,
    pub js_sources: Vec<(String, String)>,
    pub css_sources: Vec<(String, String)>,
}

/// Computes the exact set of isolated WebKit `UserScript` / `UserStyleSheet` plans to inject
/// for an extension when a `WebView` navigates to `url`.
pub fn build_webkit_injection_plans<H: BrowserHost>(
    manager: &ExtensionManager<H>,
    url: &str,
) -> Vec<WebKitUserScriptPlan> {
    let mut plans = Vec::new();
    for (ext_id, cs) in manager.matching_content_scripts(url) {
        let Some(ext) = manager.get_extension(&ext_id) else {
            continue;
        };
        let Some(pkg) = ext.package else {
            continue;
        };
        let mut js_sources = Vec::new();
        for js_path in &cs.js {
            if let Ok(src) = pkg.read_text(js_path) {
                js_sources.push((js_path.clone(), src));
            }
        }
        let mut css_sources = Vec::new();
        for css_path in &cs.css {
            if let Ok(src) = pkg.read_text(css_path) {
                css_sources.push((css_path.clone(), src));
            }
        }
        let world_name = match cs.world {
            ExecutionWorld::Isolated => Some(webkit_isolated_world_name(&ext_id)),
            ExecutionWorld::Main => None,
        };
        plans.push(WebKitUserScriptPlan {
            extension_id: ext_id,
            world_name,
            run_at: cs.run_at,
            all_frames: cs.all_frames,
            js_sources,
            css_sources,
        });
    }
    plans
}

/// Adapter invoked by WebKitGTK's `NetworkSession::register_uri_scheme("webext", ...)`
/// callback to resolve `webext://<extension_id>/<asset_path>` requests cleanly.
pub async fn handle_webkit_uri_scheme_request<H: BrowserHost>(
    manager: &ExtensionManager<H>,
    uri: &str,
    referer_origin: Option<&str>,
) -> WebExtResult<ResolvedAsset> {
    manager.resolve_extension_url(uri, referer_origin).await
}

/// Command recorded by [`crate::host::WebKitBrowserHost`] when an extension invokes
/// `scripting.executeScript`, `scripting.insertCSS`, or `scripting.removeCSS` against a WebKit tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebKitViewCommand {
    EvaluateJavaScript {
        tab_id: TabId,
        extension_id: ExtensionId,
        world_name: Option<String>,
        source: String,
    },
    InsertStyleSheet {
        tab_id: TabId,
        extension_id: ExtensionId,
        css: String,
    },
    RemoveStyleSheet {
        tab_id: TabId,
        extension_id: ExtensionId,
        css: String,
    },
    NavigateTab {
        tab_id: TabId,
        url: String,
    },
    ReloadTab {
        tab_id: TabId,
        bypass_cache: bool,
    },
}
