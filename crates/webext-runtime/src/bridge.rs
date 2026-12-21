use crate::js_bridge::{generate_js_bridge_shim_for_target, JsBridgeConfig};
use crate::manager::{ExtensionManager, ResolvedAsset};
use futures_channel::oneshot;
use std::collections::{HashMap, VecDeque};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use webext_core::api::dnr::{DnrEngine, DnrEvaluation, DnrRule, RuleActionType};
use webext_core::api::web_request::{ResourceType, WebRequestDetails};
use webext_core::match_pattern::glob_match;
use webext_core::{
    CallerContext, ExtensionId, ExtensionPackage, FrameId, NormalizedManifest, TabId, WebExtError,
    WebExtResult, guess_mime_type, normalize_rel_path,
};
use webext_host::BrowserHost;

/// Reserved virtual asset path served by a custom protocol handler (`webext://<id>/__webext_bridge__.js`)
/// to inject the WebExtension JS API shim while satisfying strict MV3 `script-src 'self'` CSP.
pub const WEBEXT_BRIDGE_SCRIPT_PATH: &str = "__webext_bridge__.js";
/// Reserved virtual RPC endpoint (`webext://<id>/__webext_rpc__`) handled by the engine's
/// custom protocol handler and routed through [`ExtensionRpcBroker`].
pub const WEBEXT_RPC_ENDPOINT_PATH: &str = "__webext_rpc__";

struct BridgeEntry {
    manifest: NormalizedManifest,
    package: Option<Arc<ExtensionPackage>>,
    active_dnr_rules: Vec<DnrRule>,
}

#[derive(Default)]
struct BridgeInner {
    scheme: String,
    extensions: HashMap<ExtensionId, BridgeEntry>,
}

/// Thread-safe (`Send + Sync`), zero-async snapshot bridge synced from [`ExtensionManager`].
///
/// Browser engines with multi-threaded network stacks (such as Servo's `ProtocolHandler` and
/// `load_web_resource` delegates) can hold a cloned `ExtensionNetworkBridge` directly on
/// background I/O threads to:
/// 1. Serve `webext://<id>/<path>` assets synchronously with MIME type + `web_accessible_resources` checks.
/// 2. Evaluate MV3 `declarativeNetRequest` rules synchronously without hopping back to a `!Send` UI thread.
#[derive(Clone, Default)]
pub struct ExtensionNetworkBridge {
    inner: Arc<RwLock<BridgeInner>>,
}

impl ExtensionNetworkBridge {
    pub fn new(scheme: impl Into<String>) -> Self {
        Self {
            inner: Arc::new(RwLock::new(BridgeInner {
                scheme: scheme.into(),
                extensions: HashMap::new(),
            })),
        }
    }

    /// Refreshes the thread-safe bridge snapshot from the live [`ExtensionManager`].
    pub fn sync_from<H: BrowserHost>(&self, manager: &ExtensionManager<H>) {
        let scheme = manager.host().runtime().extension_url_scheme().to_owned();
        let mut next = HashMap::new();
        for ext in manager.list_extensions() {
            if !ext.is_enabled() {
                continue;
            }
            let mut rules = Vec::new();
            for rs_id in &ext.dnr_enabled_static_ids {
                if let Some(list) = ext.dnr_static_rulesets.get(rs_id) {
                    rules.extend(list.iter().cloned());
                }
            }
            rules.extend(ext.dnr_dynamic_rules.values().cloned());
            rules.extend(ext.dnr_session_rules.values().cloned());

            next.insert(
                ext.id.clone(),
                BridgeEntry {
                    manifest: ext.manifest.clone(),
                    package: ext.package.clone(),
                    active_dnr_rules: rules,
                },
            );
        }
        let mut guard = self.inner.write().unwrap();
        guard.scheme = scheme;
        guard.extensions = next;
    }

    /// Synchronously resolves an extension-origin URL (`webext://<id>/<path>`) on any thread,
    /// including Gecko-style IDs containing `@` (e.g. `webext://uBlock0@raymondhill.net/dashboard.html`).
    pub fn resolve_url(
        &self,
        url_str: &str,
        requester_origin_url: Option<&str>,
    ) -> WebExtResult<ResolvedAsset> {
        let guard = self.inner.read().unwrap();
        let expected_scheme = if guard.scheme.is_empty() {
            "webext"
        } else {
            guard.scheme.as_str()
        };
        let prefix = format!("{expected_scheme}://");
        let after_scheme = url_str.strip_prefix(&prefix).ok_or_else(|| {
            WebExtError::invalid_args(
                "resolve_url",
                format!("expected URL starting with '{prefix}'"),
            )
        })?;
        let (authority, raw_path_and_query) = after_scheme.split_once('/').ok_or_else(|| {
            WebExtError::invalid_args("resolve_url", "extension URL missing asset path after '/'")
        })?;
        if authority.is_empty() {
            return Err(WebExtError::invalid_args(
                "resolve_url",
                "missing extension id in URL",
            ));
        }
        let raw_path = raw_path_and_query
            .split(['?', '#'])
            .next()
            .unwrap_or(raw_path_and_query);
        let ext_id = ExtensionId::new(authority);
        let rel_path = normalize_rel_path(raw_path)?;

        let entry = guard
            .extensions
            .get(&ext_id)
            .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;

        // Enforce web_accessible_resources if requested from a non-extension origin
        if let Some(req_url) = requester_origin_url {
            let own_prefix = format!("{expected_scheme}://{}/", ext_id.as_str());
            if !req_url.starts_with(&own_prefix) {
                let allowed = entry.manifest.web_accessible_resources.iter().any(|rule| {
                    rule.resources
                        .iter()
                        .any(|pat| glob_match(pat.trim_start_matches('/'), &rel_path))
                        && rule.matches.matches_str(req_url)
                });
                if !allowed {
                    return Err(WebExtError::HostPermissionDenied {
                        url: url_str.to_owned(),
                    });
                }
            }
        }

        let pkg = entry.package.as_ref().ok_or_else(|| {
            WebExtError::NotFound(format!(
                "no in-memory package attached for extension '{}'",
                ext_id.as_str()
            ))
        })?;
        let bytes = pkg.read_bytes(&rel_path)?.to_vec();
        Ok(ResolvedAsset {
            extension_id: ext_id,
            mime_type: guess_mime_type(&rel_path),
            path: rel_path,
            bytes,
        })
    }

    /// Evaluates active MV3 `declarativeNetRequest` rules synchronously on any thread.
    pub fn evaluate_dnr(&self, request: &WebRequestDetails) -> DnrEvaluation {
        let guard = self.inner.read().unwrap();
        let mut pairs: Vec<(&ExtensionId, &DnrRule)> = Vec::new();
        for (ext_id, entry) in &guard.extensions {
            for rule in &entry.active_dnr_rules {
                pairs.push((ext_id, rule));
            }
        }
        DnrEngine::evaluate_all(request, pairs.into_iter())
    }

    /// Convenience check for engine subresource interceptors (`load_web_resource`).
    pub fn should_block_url(
        &self,
        url: &str,
        initiator: Option<&str>,
        resource_type: ResourceType,
    ) -> bool {
        let req = WebRequestDetails {
            request_id: String::new(),
            url: url.to_owned(),
            method: "GET".into(),
            frame_id: FrameId::TOP_LEVEL,
            parent_frame_id: FrameId(-1),
            tab_id: TabId::NONE,
            resource_type,
            initiator: initiator.map(str::to_owned),
            time_stamp: 0,
            request_headers: None,
            response_headers: None,
            status_code: None,
        };
        let eval = self.evaluate_dnr(&req);
        eval.primary_action
            .is_some_and(|a| a.action.action_type == RuleActionType::Block)
    }

    /// Returns the configured extension URL scheme (default `"webext"`).
    pub fn scheme(&self) -> String {
        let guard = self.inner.read().unwrap();
        if guard.scheme.is_empty() {
            "webext".to_owned()
        } else {
            guard.scheme.clone()
        }
    }

    /// Generates a self-contained JS bridge script for an extension page (`webext://<id>/*.html`)
    /// that binds `globalThis.browser` and `globalThis.chrome` to the engine's fetch RPC endpoint
    /// using the unguessable per-realm `rpc_token`.
    pub fn generate_fetch_page_bridge(
        &self,
        ext_id: &ExtensionId,
        rpc_token: &str,
        realm_nonce: u64,
    ) -> Option<String> {
        let guard = self.inner.read().unwrap();
        let entry = guard.extensions.get(ext_id)?;
        let scheme = if guard.scheme.is_empty() {
            "webext"
        } else {
            guard.scheme.as_str()
        };
        let cfg = JsBridgeConfig {
            extension_id: ext_id.clone(),
            extension_url_scheme: scheme.to_owned(),
            ui_locale: "en-US".to_owned(),
            manifest_raw: entry.manifest.raw.clone(),
            realm_nonce,
            expose_chrome_alias: true,
        };
        let rpc_url = format!("{scheme}://__rpc__/{WEBEXT_RPC_ENDPOINT_PATH}");
        let transport = build_fetch_transport_js(&rpc_url, rpc_token, "globalThis");
        let shim = generate_js_bridge_shim_for_target(&cfg, "globalThis");
        let ev_key = serde_json::to_string(&format!("__webext_ev_{rpc_token}")).unwrap();
        Some(format!(
            "(function() {{\n{transport}\n{shim}\nObject.defineProperty(globalThis, {ev_key}, {{ value: globalThis.__webext_dispatch_event, configurable: true, enumerable: false, writable: false }});\n}})();"
        ))
    }

    /// Wraps a content script in an isolated closure with its own private `browser` and `chrome`
    /// bindings backed by `rpc_token`, so untrusted page scripts on `https://` cannot inspect
    /// `window.browser`, `window.chrome`, or the secret RPC token.
    pub fn wrap_content_script_with_fetch_bridge(
        &self,
        ext_id: &ExtensionId,
        rpc_token: &str,
        realm_nonce: u64,
        script_source: &str,
    ) -> Option<String> {
        let guard = self.inner.read().unwrap();
        let entry = guard.extensions.get(ext_id)?;
        let scheme = if guard.scheme.is_empty() {
            "webext"
        } else {
            guard.scheme.as_str()
        };
        let cfg = JsBridgeConfig {
            extension_id: ext_id.clone(),
            extension_url_scheme: scheme.to_owned(),
            ui_locale: "en-US".to_owned(),
            manifest_raw: entry.manifest.raw.clone(),
            realm_nonce,
            expose_chrome_alias: true,
        };
        let rpc_url = format!("{scheme}://__rpc__/{WEBEXT_RPC_ENDPOINT_PATH}");
        let transport = build_fetch_transport_js(&rpc_url, rpc_token, "__webextTarget");
        let shim = generate_js_bridge_shim_for_target(&cfg, "__webextTarget");
        let ev_key = serde_json::to_string(&format!("__webext_ev_{rpc_token}")).unwrap();
        Some(format!(
            "(function() {{\n  const __webextTarget = {{}};\n{transport}\n{shim}\n  const browser = __webextTarget.browser;\n  const chrome = __webextTarget.chrome;\n  Object.defineProperty(globalThis, {ev_key}, {{ value: __webextTarget.__webext_dispatch_event, configurable: true, enumerable: false, writable: false }});\n  (function() {{\n{script_source}\n  }})();\n}})();"
        ))
    }
}

fn build_fetch_transport_js(rpc_url: &str, rpc_token: &str, target_expr: &str) -> String {
    let url_json = serde_json::to_string(rpc_url).unwrap_or_else(|_| "\"\"".into());
    let tok_json = serde_json::to_string(rpc_token).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"  const __webextRpcUrl = {url_json};
  const __webextRpcToken = {tok_json};
  function __webextToBase64Utf8(str) {{
    const bytes = new TextEncoder().encode(str);
    let bin = "";
    const chunk = 8192;
    for (let i = 0; i < bytes.length; i += chunk) {{
      bin += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
    }}
    return btoa(bin);
  }}
  {target_expr}.__webext_invoke = function (payloadJson) {{
    const b64 = __webextToBase64Utf8(String(payloadJson));
    const headers = {{ "x-webext-token": __webextRpcToken }};
    const maxChunk = 12000;
    let part = 0;
    for (let off = 0; off < b64.length || part === 0; off += maxChunk) {{
      headers["x-webext-p" + part] = b64.slice(off, off + maxChunk);
      part++;
    }}
    headers["x-webext-parts"] = String(part);
    return fetch(__webextRpcUrl, {{ method: "GET", headers }}).then(function (resp) {{
      return resp.text();
    }});
  }};"#
    )
}

/// Injects `<script src="{script_src}"></script>` right after `<head>` (or at the start of the
/// HTML document) so extension pages receive `browser.*`/`chrome.*` before inline/external scripts
/// run while obeying strict MV3 `script-src 'self'` CSP.
pub fn inject_script_tag_into_html(html: &str, script_src: &str) -> String {
    let tag = format!("<script src=\"{script_src}\"></script>");
    let lower = html.to_ascii_lowercase();
    if let Some(head_pos) = lower.find("<head") {
        if let Some(gt_rel) = lower[head_pos..].find('>') {
            let insert_at = head_pos + gt_rel + 1;
            let mut out = String::with_capacity(html.len() + tag.len() + 1);
            out.push_str(&html[..insert_at]);
            out.push_str(&tag);
            out.push_str(&html[insert_at..]);
            return out;
        }
    }
    if let Some(html_pos) = lower.find("<html") {
        if let Some(gt_rel) = lower[html_pos..].find('>') {
            let insert_at = html_pos + gt_rel + 1;
            let mut out = String::with_capacity(html.len() + tag.len() + 1);
            out.push_str(&html[..insert_at]);
            out.push_str(&tag);
            out.push_str(&html[insert_at..]);
            return out;
        }
    }
    format!("{tag}{html}")
}

/// Decodes standard Base64 ASCII into raw UTF-8 bytes without external dependencies.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return Err("invalid base64 character"),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

/// An incoming RPC call submitted by a browser engine network/protocol thread waiting for a
/// response from the main-thread [`ExtensionManager`].
pub struct PendingRpcRequest {
    pub caller: CallerContext,
    pub payload_json: String,
    responder: oneshot::Sender<String>,
}

impl PendingRpcRequest {
    /// Completes the pending engine fetch with the JSON-encoded [`webext_core::RpcResponse`].
    pub fn reply(self, response_json: String) {
        let _ = self.responder.send(response_json);
    }
}

#[derive(Debug, Clone)]
pub struct RegisteredRealm {
    pub token: String,
    pub caller: CallerContext,
    pub realm_nonce: u64,
}

struct RpcBrokerInner {
    pending: Mutex<VecDeque<PendingRpcRequest>>,
    waker: RwLock<Option<Arc<dyn Fn() + Send + Sync>>>,
    next_nonce: AtomicU64,
}

/// Thread-safe (`Send + Sync`) broker bridging multi-threaded engine protocol handlers
/// (e.g. Servo's `ProtocolHandler::load`) to a single-threaded [`ExtensionManager`].
///
/// Security model: each extension page or content script realm receives a fresh unguessable
/// 128-bit token mapped to its trusted [`CallerContext`] on the Rust side. Untrusted JS cannot
/// forge another extension's identity or escalate a content script into a privileged page.
#[derive(Clone)]
pub struct ExtensionRpcBroker {
    inner: Arc<RpcBrokerInner>,
    realms_lock: Arc<RwLock<HashMap<String, RegisteredRealm>>>,
}

impl Default for ExtensionRpcBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtensionRpcBroker {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RpcBrokerInner {
                pending: Mutex::new(VecDeque::new()),
                waker: RwLock::new(None),
                next_nonce: AtomicU64::new(1),
            }),
            realms_lock: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Registers a wakeup callback (e.g. Servo `EventLoopWaker` or `winit::EventLoopProxy`)
    /// invoked whenever an engine thread submits a new RPC request.
    pub fn set_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        *self.inner.waker.write().unwrap() = Some(waker);
    }

    /// Mints an unguessable per-realm RPC token bound to the trusted `caller`.
    pub fn register_realm(&self, caller: CallerContext) -> RegisteredRealm {
        let nonce = self.inner.next_nonce.fetch_add(1, Ordering::Relaxed);
        let token = mint_random_token(nonce);
        let entry = RegisteredRealm {
            token: token.clone(),
            caller,
            realm_nonce: nonce,
        };
        self.realms_lock
            .write()
            .unwrap()
            .insert(token, entry.clone());
        entry
    }

    pub fn lookup_realm(&self, token: &str) -> Option<RegisteredRealm> {
        self.realms_lock.read().unwrap().get(token).cloned()
    }

    pub fn revoke_realm(&self, token: &str) {
        self.realms_lock.write().unwrap().remove(token);
    }

    /// Revokes all realm tokens belonging to `tab_id` (e.g. on tab close or navigation).
    pub fn revoke_tab(&self, tab_id: TabId) {
        self.realms_lock
            .write()
            .unwrap()
            .retain(|_, r| r.caller.tab_id != Some(tab_id));
    }

    /// Returns all active registered realms for an extension (used to push host events such as
    /// `storage.onChanged` and `runtime.onMessage` back into live browser tabs).
    pub fn realms_for_extension(&self, ext_id: &ExtensionId) -> Vec<RegisteredRealm> {
        self.realms_lock
            .read()
            .unwrap()
            .values()
            .filter(|r| &r.caller.extension_id == ext_id)
            .cloned()
            .collect()
    }

    /// Validates `token`, attaches its trusted [`CallerContext`], queues the RPC call for the
    /// main thread, wakes the host event loop, and returns an async [`oneshot::Receiver`] for the
    /// JSON response.
    pub fn submit_with_token(
        &self,
        token: &str,
        expected_ext_id: Option<&ExtensionId>,
        payload_json: String,
    ) -> Result<oneshot::Receiver<String>, &'static str> {
        let realm = self
            .lookup_realm(token)
            .ok_or("invalid or expired WebExtension RPC token")?;
        if let Some(exp) = expected_ext_id {
            if &realm.caller.extension_id != exp {
                return Err("WebExtension RPC token does not match target extension origin");
            }
        }
        let (tx, rx) = oneshot::channel();
        self.inner.pending.lock().unwrap().push_back(PendingRpcRequest {
            caller: realm.caller,
            payload_json,
            responder: tx,
        });
        if let Some(waker) = self.inner.waker.read().unwrap().as_ref() {
            waker();
        }
        Ok(rx)
    }

    /// Drains all queued RPC requests on the main thread.
    pub fn drain_requests(&self) -> Vec<PendingRpcRequest> {
        let mut q = self.inner.pending.lock().unwrap();
        q.drain(..).collect()
    }

    /// Convenience helper for main-thread event loops: drains and dispatches every queued RPC
    /// request through `manager.dispatch_untrusted_json` and sends each JSON reply back to the
    /// waiting engine protocol future.
    pub async fn dispatch_all<H: BrowserHost>(&self, manager: &ExtensionManager<H>) -> usize {
        let requests = self.drain_requests();
        let count = requests.len();
        for req in requests {
            let response_json = manager
                .dispatch_untrusted_json(&req.caller, &req.payload_json)
                .await;
            req.reply(response_json);
        }
        count
    }
}

fn mint_random_token(nonce: u64) -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut h1 = RandomState::new().build_hasher();
    h1.write_u64(nonce);
    h1.write_u128(ts);
    let a = h1.finish();

    let mut h2 = RandomState::new().build_hasher();
    h2.write_u64(a ^ 0x9E37_79B9_7F4A_7C15);
    h2.write_u64(nonce.wrapping_mul(0xBF58_476D_1CE4_E5B9));
    let b = h2.finish();

    format!("{a:016x}{b:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injects_script_tag_right_after_head() {
        let html = "<!doctype html><html><HEAD lang=\"en\"><title>T</title></HEAD><body></body></html>";
        let injected = inject_script_tag_into_html(html, "webext://demo/__webext_bridge__.js?t=abc");
        assert!(injected.contains(
            "<HEAD lang=\"en\"><script src=\"webext://demo/__webext_bridge__.js?t=abc\"></script><title>T</title>"
        ));
    }

    #[test]
    fn decodes_base64_utf8_roundtrip() {
        let bytes = decode_base64("eyJtZXRob2QiOiJzdG9yYWdlLmxvY2FsLmdldCJ9").unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            r#"{"method":"storage.local.get"}"#
        );
    }

    #[test]
    fn rpc_broker_validates_token_and_origin() {
        let broker = ExtensionRpcBroker::new();
        let ext = ExtensionId::new("demo@navi");
        let other = ExtensionId::new("other@navi");
        let realm = broker.register_realm(CallerContext::extension_page(
            ext.clone(),
            "webext://demo@navi/popup.html",
        ));

        assert!(broker
            .submit_with_token("bad-token", Some(&ext), "{}".into())
            .is_err());
        assert!(broker
            .submit_with_token(&realm.token, Some(&other), "{}".into())
            .is_err());

        let mut rx = broker
            .submit_with_token(&realm.token, Some(&ext), r#"{"request_id":1}"#.into())
            .unwrap();
        let reqs = broker.drain_requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].caller.extension_id, ext);
        reqs.into_iter()
            .next()
            .unwrap()
            .reply(r#"{"request_id":1,"result":{"ok":true}}"#.into());
        assert_eq!(
            rx.try_recv().unwrap().unwrap(),
            r#"{"request_id":1,"result":{"ok":true}}"#
        );
    }
}
