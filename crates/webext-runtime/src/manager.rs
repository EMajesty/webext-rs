use crate::dispatcher::RpcDispatcher;
use crate::events::{dispatch_packets, dispatch_packets_with_reply, EventRouter};
use crate::extension::{
    ExtensionState, InstallOptions, LoadedExtension, RegisteredWebRequestListener,
};
use crate::js_bridge::{generate_js_bridge_shim, JsBridgeConfig};
use crate::messaging::MessagingHub;
use crate::snapshot::{ExtensionSnapshot, RuntimeSnapshot};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use webext_core::api::alarms::Alarm;
use webext_core::api::cookies::CookieChangeInfo;
use webext_core::api::dnr::{DnrEngine, DnrEvaluation, DnrMatchOutcome, DnrRule};
use webext_core::api::downloads::DownloadItem;
use webext_core::api::menus::MenuOnClickData;
use webext_core::api::runtime::{InstalledDetails, OnInstalledReason};
use webext_core::api::tabs::Tab;
use webext_core::api::web_navigation::{NavigationDetails, NavigationEventType};
use webext_core::api::web_request::{
    merge_blocking_responses, BlockingResponse, WebRequestDetails, WebRequestListenerSpec,
    WebRequestStage,
};
use webext_core::match_pattern::glob_match;
use webext_core::{
    guess_mime_type, normalize_rel_path, ApiPermission, CallerContext, ContentScriptManifest,
    ContextId, EventPacket, ExtensionId, ExtensionPackage, LocaleCatalog, ManifestVersion,
    NormalizedManifest, PermissionState, RpcRequest, RpcResponse, TabId, UntrustedRpcCall,
    WebExtError, WebExtResult,
};
use webext_host::BrowserHost;

/// Resolved asset payload returned by [`ExtensionManager::resolve_extension_url`]
/// for browser engines implementing custom `webext://` / `chrome-extension://` / `moz-extension://`
/// protocol handlers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAsset {
    pub extension_id: ExtensionId,
    pub path: String,
    pub mime_type: &'static str,
    pub bytes: Vec<u8>,
}

/// Central WebExtension lifecycle manager, event broadcaster, DNR evaluator, and RPC coordinator.
///
/// Browser engines construct a single `ExtensionManager<H>` wrapping their [`BrowserHost`]
/// implementation, install/manage extensions, forward JS RPC calls through [`Self::dispatch_rpc`]
/// (or [`Self::dispatch_rpc_json`]), and report browser events via the `notify_*` methods.
pub struct ExtensionManager<H: BrowserHost> {
    pub(crate) host: Arc<H>,
    pub(crate) extensions: RwLock<HashMap<ExtensionId, LoadedExtension>>,
    pub(crate) events: RwLock<EventRouter>,
    pub(crate) messaging: RwLock<MessagingHub>,
    next_id_seq: AtomicU64,
    next_realm_nonce: AtomicU64,
}

impl<H: BrowserHost> ExtensionManager<H> {
    pub fn new(host: Arc<H>) -> Self {
        Self {
            host,
            extensions: RwLock::new(HashMap::new()),
            events: RwLock::new(EventRouter::new()),
            messaging: RwLock::new(MessagingHub::new()),
            next_id_seq: AtomicU64::new(1),
            next_realm_nonce: AtomicU64::new(1),
        }
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    /// Installs a WebExtension from a raw `manifest.json` string.
    pub async fn install_from_json(
        &self,
        manifest_json: &str,
        options: InstallOptions,
    ) -> WebExtResult<ExtensionId> {
        let manifest = NormalizedManifest::parse_json(manifest_json)?;
        self.install(manifest, options).await
    }

    /// Installs a complete [`ExtensionPackage`] (loaded from a directory, `.zip`, `.xpi`, or `.crx`),
    /// attaching its locales, static DNR rulesets, derived ID, and asset bundle automatically.
    pub async fn install_package(
        &self,
        package: ExtensionPackage,
        temporary: bool,
    ) -> WebExtResult<ExtensionId> {
        let pkg = Arc::new(package);
        let opts = InstallOptions {
            id: pkg.derived_id.clone(),
            temporary,
            locales: Some(pkg.locales.clone()),
            static_dnr_rulesets: pkg.static_dnr_rulesets.clone(),
            package: Some(pkg.clone()),
        };
        self.install(pkg.manifest.clone(), opts).await
    }

    /// Idempotently installs or updates an [`ExtensionPackage`] (ideal for declarative
    /// Nix/policy provisioning where extensions are reconciled on startup or config reload).
    ///
    /// If an extension with the same ID is already installed, updates its manifest, locales,
    /// static DNR rulesets, and package bundle while preserving granted optional permissions
    /// and existing storage data.
    pub async fn install_or_update_package(
        &self,
        package: ExtensionPackage,
        temporary: bool,
    ) -> WebExtResult<ExtensionId> {
        let candidate_id = package
            .derived_id
            .clone()
            .or_else(|| package.manifest.explicit_id.clone().map(ExtensionId::new));
        if let Some(ext_id) = candidate_id {
            if self.get_extension(&ext_id).is_some() {
                let pkg = Arc::new(package);
                let ui_locale = self.host.runtime().ui_locale();
                let localized_manifest =
                    pkg.manifest
                        .localize(&pkg.locales, &ui_locale, ext_id.as_str());
                self.update(&ext_id, localized_manifest).await?;
                self.attach_package(&ext_id, pkg)?;
                return Ok(ext_id);
            }
        }
        self.install_package(package, temporary).await
    }

    /// Installs a parsed [`NormalizedManifest`], optionally loading packaged locales & static DNR rulesets,
    /// and dispatches `runtime.onInstalled`.
    pub async fn install(
        &self,
        manifest: NormalizedManifest,
        mut options: InstallOptions,
    ) -> WebExtResult<ExtensionId> {
        let ext_id = options
            .id
            .take()
            .or_else(|| manifest.explicit_id.clone().map(ExtensionId::new))
            .unwrap_or_else(|| {
                let seq = self.next_id_seq.fetch_add(1, Ordering::Relaxed);
                ExtensionId::new(format!("ext-{seq}@webext.local"))
            });

        if self
            .extensions
            .read()
            .unwrap()
            .contains_key(&ext_id)
        {
            return Err(WebExtError::AlreadyInstalled(ext_id.to_string()));
        }

        // Load default locale from assets if not pre-populated
        let mut locales = options
            .locales
            .take()
            .unwrap_or_else(|| LocaleCatalog::new(manifest.default_locale.clone()));
        if let (Some(assets), Some(default_locale)) =
            (self.host.assets(), manifest.default_locale.as_deref())
        {
            let path = format!("_locales/{default_locale}/messages.json");
            if let Ok(json) = assets.read_text(&ext_id, &path).await {
                let _ = locales.add_locale_json(default_locale, &json);
            }
        }

        // Load static DNR rulesets from options or assets
        let mut dnr_static_rulesets = std::mem::take(&mut options.static_dnr_rulesets);
        let mut dnr_enabled_static_ids = HashSet::new();
        for rs in &manifest.dnr_rulesets {
            if rs.enabled {
                dnr_enabled_static_ids.insert(rs.id.clone());
            }
            if !dnr_static_rulesets.contains_key(&rs.id) {
                if let Some(assets) = self.host.assets() {
                    if let Ok(json) = assets.read_text(&ext_id, &rs.path).await {
                        if let Ok(rules) = serde_json::from_str::<Vec<DnrRule>>(&json) {
                            dnr_static_rulesets.insert(rs.id.clone(), rules);
                        }
                    }
                }
            }
        }

        let permissions = PermissionState::new(
            manifest.required_permissions.clone(),
            manifest.optional_permissions.clone(),
        );

        let ui_locale = self.host.runtime().ui_locale();
        let localized_manifest = manifest.localize(&locales, &ui_locale, ext_id.as_str());

        let loaded = LoadedExtension {
            id: ext_id.clone(),
            manifest: localized_manifest,
            state: ExtensionState::Enabled,
            temporary: options.temporary,
            permissions,
            locales,
            package: options.package,
            dnr_static_rulesets,
            dnr_enabled_static_ids,
            dnr_dynamic_rules: HashMap::new(),
            dnr_session_rules: HashMap::new(),
            web_request_listeners: HashMap::new(),
            active_tab_grants: HashSet::new(),
        };

        self.extensions
            .write()
            .unwrap()
            .insert(ext_id.clone(), loaded);

        // Emit runtime.onInstalled
        let details = InstalledDetails {
            reason: OnInstalledReason::Install,
            previous_version: None,
            temporary: options.temporary,
        };
        self.emit_to_extension(&ext_id, "runtime.onInstalled", vec![json!(details)])
            .await?;

        Ok(ext_id)
    }

    /// Updates an already-installed extension to a new manifest version and fires `runtime.onInstalled`.
    pub async fn update(
        &self,
        ext_id: &ExtensionId,
        new_manifest: NormalizedManifest,
    ) -> WebExtResult<()> {
        let prev_version = {
            let mut map = self.extensions.write().unwrap();
            let ext = map
                .get_mut(ext_id)
                .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
            let prev = ext.manifest.version.clone();
            let prev_optional_granted = ext.permissions.optional_granted.clone();
            let mut next_perms = PermissionState::new(
                new_manifest.required_permissions.clone(),
                new_manifest.optional_permissions.clone(),
            );
            // Retain previously granted optional permissions that are still declared optional.
            for p in &prev_optional_granted.permissions {
                if next_perms.optional_declared.has_api(p) {
                    next_perms.optional_granted.permissions.insert(p.clone());
                }
            }
            for o in prev_optional_granted.origins.iter() {
                if next_perms.optional_declared.origins.contains(o) {
                    next_perms.optional_granted.origins.insert(o.clone());
                }
            }
            ext.manifest = new_manifest;
            ext.permissions = next_perms;
            prev
        };

        let details = InstalledDetails {
            reason: OnInstalledReason::Update,
            previous_version: Some(prev_version),
            temporary: false,
        };
        self.emit_to_extension(ext_id, "runtime.onInstalled", vec![json!(details)])
            .await
    }

    pub fn enable(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
        let mut map = self.extensions.write().unwrap();
        let ext = map
            .get_mut(ext_id)
            .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
        ext.state = ExtensionState::Enabled;
        Ok(())
    }

    pub fn disable(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
        let mut map = self.extensions.write().unwrap();
        let ext = map
            .get_mut(ext_id)
            .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
        ext.state = ExtensionState::Disabled;
        ext.active_tab_grants.clear();
        Ok(())
    }

    /// Disables an extension and cleans up all live host registrations (`webRequest` listeners,
    /// `EventRouter` subscriptions, active `Port`s, offscreen document).
    pub async fn disable_and_cleanup(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
        let removed_wr: Vec<String> = {
            let mut map = self.extensions.write().unwrap();
            let ext = map
                .get_mut(ext_id)
                .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
            ext.state = ExtensionState::Disabled;
            ext.active_tab_grants.clear();
            ext.web_request_listeners
                .drain()
                .map(|(_, reg)| reg.host_listener_id)
                .collect()
        };
        self.events.write().unwrap().remove_extension(ext_id);
        self.messaging.write().unwrap().remove_extension(ext_id);
        if let Some(wr) = self.host.web_request() {
            for host_id in removed_wr {
                let _ = wr.remove_listener(ext_id, &host_id).await;
            }
        }
        if let Some(off) = self.host.offscreen() {
            let _ = off.close_document(ext_id).await;
        }
        Ok(())
    }

    pub async fn uninstall(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
        let removed = self.extensions.write().unwrap().remove(ext_id);
        let Some(ext) = removed else {
            return Err(WebExtError::ExtensionNotFound(ext_id.to_string()));
        };
        self.events.write().unwrap().remove_extension(ext_id);
        self.messaging.write().unwrap().remove_extension(ext_id);
        if let Some(wr) = self.host.web_request() {
            for reg in ext.web_request_listeners.values() {
                let _ = wr.remove_listener(ext_id, &reg.host_listener_id).await;
            }
        }
        if let Some(scripting) = self.host.scripting() {
            let _ = scripting
                .unregister_content_scripts(
                    ext_id,
                    webext_core::api::scripting::ContentScriptFilter::default(),
                )
                .await;
        }
        if let Some(off) = self.host.offscreen() {
            let _ = off.close_document(ext_id).await;
        }
        if let Some(notifs) = self.host.notifications() {
            if let Ok(ids) = notifs.get_all(ext_id).await {
                for id in ids {
                    let _ = notifs.clear(ext_id, &id).await;
                }
            }
        }
        if let Some(menus) = self.host.menus() {
            let _ = menus.remove_all(ext_id).await;
        }
        if let Some(alarms) = self.host.alarms() {
            let _ = alarms.clear_all(ext_id).await;
        }
        Ok(())
    }

    pub fn get_extension(&self, ext_id: &ExtensionId) -> Option<LoadedExtension> {
        self.extensions.read().unwrap().get(ext_id).cloned()
    }

    pub fn list_extensions(&self) -> Vec<LoadedExtension> {
        self.extensions.read().unwrap().values().cloned().collect()
    }

    /// Attaches (or replaces) a persisted [`ExtensionPackage`] on an already-loaded extension,
    /// populating its locale catalog and static DNR rulesets from the package bundle.
    pub fn attach_package(
        &self,
        ext_id: &ExtensionId,
        package: Arc<ExtensionPackage>,
    ) -> WebExtResult<()> {
        let mut map = self.extensions.write().unwrap();
        let ext = map
            .get_mut(ext_id)
            .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
        ext.locales = package.locales.clone();
        for (rs_id, rules) in &package.static_dnr_rulesets {
            ext.dnr_static_rulesets.insert(rs_id.clone(), rules.clone());
        }
        ext.package = Some(package);
        Ok(())
    }

    /// Registers a JS context's interest in a specific event (optional optimization over extension-wide broadcast).
    pub fn register_event_listener(
        &self,
        ext_id: ExtensionId,
        context_id: ContextId,
        event: impl Into<String>,
    ) {
        self.events
            .write()
            .unwrap()
            .subscribe(ext_id, context_id, event.into());
    }

    /// Unregisters a destroyed JS context from event routing.
    pub fn unregister_context(&self, ext_id: &ExtensionId, context_id: &ContextId) {
        self.events
            .write()
            .unwrap()
            .remove_context(ext_id, context_id);
    }

    /// Computes the extension-origin URL for a relative resource path (e.g. `webext://<id>/popup.html`).
    pub fn extension_url(&self, ext_id: &ExtensionId, path: &str) -> String {
        let scheme = self.host.runtime().extension_url_scheme();
        let clean = path.trim_start_matches('/');
        format!("{scheme}://{}/{clean}", ext_id.as_str())
    }

    /// Generates the engine-agnostic JS bridge shim (`browser.*` and `chrome.*`) for a JS realm.
    ///
    /// Note: caller identity is NEVER embedded in the JS shim; the host JS engine binding must
    /// attach the trusted [`CallerContext`] when forwarding calls via [`Self::dispatch_untrusted`]
    /// or [`Self::dispatch_untrusted_json`].
    pub fn generate_js_shim(&self, caller: CallerContext) -> String {
        let manifest_raw = self
            .get_extension(&caller.extension_id)
            .map(|e| e.manifest.raw)
            .unwrap_or_else(|| json!({}));
        let realm_nonce = self.next_realm_nonce.fetch_add(1, Ordering::Relaxed);
        let cfg = JsBridgeConfig {
            extension_id: caller.extension_id,
            extension_url_scheme: self.host.runtime().extension_url_scheme().to_owned(),
            ui_locale: self.host.runtime().ui_locale(),
            manifest_raw,
            realm_nonce,
            expose_chrome_alias: true,
        };
        generate_js_bridge_shim(&cfg)
    }

    /// Synchronous, non-blocking fast-path for pure in-memory WebExtension RPCs
    /// (`runtime.getManifest`, `runtime.getURL`, `i18n.getMessage`, `i18n.getUILanguage`,
    /// `__events.addListener`, `__events.removeListener`).
    ///
    /// Returns `Some(RpcResponse)` when the method can be completed synchronously without touching
    /// any async `BrowserHost` trait, or `None` when async dispatch is required.
    pub fn try_dispatch_sync_untrusted(
        &self,
        trusted_caller: &CallerContext,
        call: &UntrustedRpcCall,
    ) -> Option<RpcResponse> {
        let req_id = call.request_id;
        let ext = match self.get_extension(&trusted_caller.extension_id) {
            Some(e) if e.is_enabled() => e,
            Some(_) => {
                return Some(RpcResponse::err(
                    req_id,
                    &WebExtError::ExtensionDisabled(trusted_caller.extension_id.to_string()),
                ));
            }
            None => {
                return Some(RpcResponse::err(
                    req_id,
                    &WebExtError::ExtensionNotFound(trusted_caller.extension_id.to_string()),
                ));
            }
        };

        let result: WebExtResult<Value> = match call.method.as_str() {
            "runtime.getManifest" => Ok(ext.manifest.raw),
            "runtime.getURL" => match serde_json::from_value::<String>(call.args.clone()) {
                Ok(path) => Ok(json!(self.extension_url(&ext.id, &path))),
                Err(e) => Err(WebExtError::invalid_args("runtime.getURL", e.to_string())),
            },
            "i18n.getUILanguage" => Ok(json!(self.host.runtime().ui_locale())),
            "i18n.getMessage" => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct GetMsgArgs {
                    message_name: String,
                    #[serde(default)]
                    substitutions: Vec<String>,
                }
                match serde_json::from_value::<GetMsgArgs>(call.args.clone()) {
                    Ok(parsed) => {
                        let ui_locale = self.host.runtime().ui_locale();
                        let text = ext
                            .locales
                            .get_message(
                                &parsed.message_name,
                                &parsed.substitutions,
                                &ui_locale,
                                ext.id.as_str(),
                            )
                            .unwrap_or_default();
                        Ok(json!(text))
                    }
                    Err(e) => Err(WebExtError::invalid_args("i18n.getMessage", e.to_string())),
                }
            }
            "__events.addListener" => {
                #[derive(serde::Deserialize)]
                struct Args {
                    event: String,
                }
                match serde_json::from_value::<Args>(call.args.clone()) {
                    Ok(parsed) => {
                        self.register_event_listener(
                            ext.id.clone(),
                            trusted_caller.context_id.clone(),
                            parsed.event,
                        );
                        Ok(Value::Null)
                    }
                    Err(e) => Err(WebExtError::invalid_args(
                        "__events.addListener",
                        e.to_string(),
                    )),
                }
            }
            "__events.removeListener" => {
                #[derive(serde::Deserialize)]
                struct Args {
                    event: String,
                }
                match serde_json::from_value::<Args>(call.args.clone()) {
                    Ok(parsed) => {
                        self.events.write().unwrap().unsubscribe(
                            &ext.id,
                            &trusted_caller.context_id,
                            &parsed.event,
                        );
                        Ok(Value::Null)
                    }
                    Err(e) => Err(WebExtError::invalid_args(
                        "__events.removeListener",
                        e.to_string(),
                    )),
                }
            }
            _ => return None,
        };

        Some(match result {
            Ok(v) => RpcResponse::ok(req_id, v),
            Err(e) => RpcResponse::err(req_id, &e),
        })
    }

    /// Dispatches an untrusted RPC call originating from a JS realm using the **host-bound**
    /// trusted [`CallerContext`], preventing JS from spoofing its extension ID or context type.
    pub async fn dispatch_untrusted(
        &self,
        trusted_caller: &CallerContext,
        call: UntrustedRpcCall,
    ) -> RpcResponse {
        self.dispatch_rpc(call.into_trusted(trusted_caller.clone()))
            .await
    }

    /// JSON-string entry point for JS engine bindings that attach the trusted [`CallerContext`]
    /// on the Rust host side (recommended over `dispatch_rpc_json` for untrusted JS realms).
    pub async fn dispatch_untrusted_json(
        &self,
        trusted_caller: &CallerContext,
        call_json: &str,
    ) -> String {
        let resp = match serde_json::from_str::<UntrustedRpcCall>(call_json) {
            Ok(call) => self.dispatch_untrusted(trusted_caller, call).await,
            Err(e) => RpcResponse::err(
                0,
                &WebExtError::InvalidArguments {
                    method: "<rpc>".into(),
                    reason: e.to_string(),
                },
            ),
        };
        serde_json::to_string(&resp).unwrap_or_else(|_| {
            r#"{"request_id":0,"error":{"code":"INTERNAL","message":"failed to serialize response"}}"#
                .to_owned()
        })
    }

    /// Tears down a JS execution realm: removes its event subscriptions, unregisters its
    /// `webRequest` listeners from the host, and disconnects its open `Port`s (notifying peers).
    pub async fn teardown_context(
        &self,
        ext_id: &ExtensionId,
        context_id: &ContextId,
    ) -> WebExtResult<()> {
        self.events
            .write()
            .unwrap()
            .remove_context(ext_id, context_id);

        // Remove webRequest listeners owned by this context ONLY
        let removed_wr: Vec<String> = {
            let mut map = self.extensions.write().unwrap();
            if let Some(ext) = map.get_mut(ext_id) {
                let keys: Vec<(ContextId, String)> = ext
                    .web_request_listeners
                    .keys()
                    .filter(|(ctx, _)| ctx == context_id)
                    .cloned()
                    .collect();
                let mut host_ids = Vec::with_capacity(keys.len());
                for key in keys {
                    if let Some(reg) = ext.web_request_listeners.remove(&key) {
                        host_ids.push(reg.host_listener_id);
                    }
                }
                host_ids
            } else {
                Vec::new()
            }
        };
        if let Some(wr) = self.host.web_request() {
            for host_id in removed_wr {
                let _ = wr.remove_listener(ext_id, &host_id).await;
            }
        }

        // Disconnect ports opened by this context and notify peers
        let closed_ports = self.messaging.write().unwrap().remove_context(context_id);
        for port in closed_ports {
            let payload = vec![json!({ "portId": port.info.port_id })];
            let _ = self
                .emit_to_extension_except(
                    &port.target_extension,
                    Some(context_id),
                    "runtime.onPortDisconnect",
                    payload,
                )
                .await;
        }
        Ok(())
    }

    /// Dispatches a structured [`RpcRequest`] from a JS realm and returns an [`RpcResponse`].
    pub async fn dispatch_rpc(&self, req: RpcRequest) -> RpcResponse {
        let req_id = req.request_id;
        match RpcDispatcher::new(self).dispatch(req).await {
            Ok(val) => RpcResponse::ok(req_id, val),
            Err(err) => RpcResponse::err(req_id, &err),
        }
    }

    /// Convenience JSON-string-in / JSON-string-out RPC entry point for FFI or JS engine hooks.
    pub async fn dispatch_rpc_json(&self, request_json: &str) -> String {
        let resp = match serde_json::from_str::<RpcRequest>(request_json) {
            Ok(req) => self.dispatch_rpc(req).await,
            Err(e) => RpcResponse::err(
                0,
                &WebExtError::InvalidArguments {
                    method: "<rpc>".into(),
                    reason: e.to_string(),
                },
            ),
        };
        serde_json::to_string(&resp).unwrap_or_else(|_| {
            r#"{"request_id":0,"error":{"code":"INTERNAL","message":"failed to serialize response"}}"#
                .to_owned()
        })
    }

    /// Grants temporary `activeTab` host access for a tab (call on toolbar click / menu click / shortcut).
    pub fn grant_active_tab(&self, ext_id: &ExtensionId, tab_id: TabId) -> WebExtResult<()> {
        let mut map = self.extensions.write().unwrap();
        let ext = map
            .get_mut(ext_id)
            .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
        if ext.permissions.has_api(&ApiPermission::ActiveTab) {
            ext.active_tab_grants.insert(tab_id);
        }
        Ok(())
    }

    /// Revokes temporary `activeTab` grant (call when the tab navigates to a new origin or closes).
    pub fn revoke_active_tab(&self, tab_id: TabId) {
        let mut map = self.extensions.write().unwrap();
        for ext in map.values_mut() {
            ext.active_tab_grants.remove(&tab_id);
        }
    }

    /// Finds all declarative content scripts from enabled extensions that match a navigating URL.
    pub fn matching_content_scripts(
        &self,
        url_str: &str,
    ) -> Vec<(ExtensionId, ContentScriptManifest)> {
        let Ok(url) = url::Url::parse(url_str) else {
            return Vec::new();
        };
        let map = self.extensions.read().unwrap();
        let mut out = Vec::new();
        for ext in map.values() {
            if !ext.is_enabled() {
                continue;
            }
            for cs in &ext.manifest.content_scripts {
                if cs.matches_url(&url) {
                    out.push((ext.id.clone(), cs.clone()));
                }
            }
        }
        out
    }

    /// Checks whether a web page at `requester_url` is permitted to load `resource_path` from `ext_id`
    /// according to `web_accessible_resources`.
    pub fn is_web_accessible(
        &self,
        ext_id: &ExtensionId,
        resource_path: &str,
        requester_url: &str,
    ) -> bool {
        let map = self.extensions.read().unwrap();
        let Some(ext) = map.get(ext_id) else {
            return false;
        };
        if !ext.is_enabled() {
            return false;
        }
        let clean_path = resource_path.trim_start_matches('/');
        for rule in &ext.manifest.web_accessible_resources {
            let path_ok = rule
                .resources
                .iter()
                .any(|pat| glob_match(pat.trim_start_matches('/'), clean_path));
            if path_ok && rule.matches.matches_str(requester_url) {
                return true;
            }
        }
        false
    }

    /// Evaluates an outgoing network request against all active `declarativeNetRequest` rules
    /// across all enabled extensions, returning the primary winning outcome.
    pub fn evaluate_dnr(&self, request: &WebRequestDetails) -> Option<DnrMatchOutcome> {
        let eval = self.evaluate_dnr_full(request);
        eval.primary_action
            .or_else(|| eval.matched_rules.into_iter().next())
    }

    /// Evaluates an outgoing network request against all active `declarativeNetRequest` rules
    /// across all enabled extensions, returning both the primary action and additive `ModifyHeaders` operations.
    pub fn evaluate_dnr_full(&self, request: &WebRequestDetails) -> DnrEvaluation {
        let map = self.extensions.read().unwrap();
        let mut rules: Vec<(ExtensionId, DnrRule)> = Vec::new();
        for ext in map.values() {
            if !ext.is_enabled() {
                continue;
            }
            if !ext
                .permissions
                .has_api(&ApiPermission::DeclarativeNetRequest)
                && !ext
                    .permissions
                    .has_api(&ApiPermission::DeclarativeNetRequestWithHostAccess)
            {
                continue;
            }
            for r in ext.active_dnr_rules() {
                rules.push((ext.id.clone(), r.clone()));
            }
        }
        DnrEngine::evaluate_all(request, rules.iter().map(|(id, r)| (id, r)))
    }

    /// Returns all registered `webRequest` listeners across enabled extensions that match
    /// `stage`, `request`, and have host permission for `request.url`.
    pub fn matching_web_request_listeners(
        &self,
        stage: WebRequestStage,
        request: &WebRequestDetails,
    ) -> Vec<(ExtensionId, WebRequestListenerSpec)> {
        self.matching_web_request_entries(stage, request)
            .into_iter()
            .map(|(ext_id, reg)| (ext_id, reg.spec))
            .collect()
    }

    fn matching_web_request_entries(
        &self,
        stage: WebRequestStage,
        request: &WebRequestDetails,
    ) -> Vec<(ExtensionId, RegisteredWebRequestListener)> {
        let map = self.extensions.read().unwrap();
        let mut matches = Vec::new();
        for ext in map.values() {
            if !ext.is_enabled()
                || !ext.permissions.has_api(&ApiPermission::WebRequest)
                || !ext.permissions.has_host_str(&request.url)
            {
                continue;
            }
            for reg in ext.web_request_listeners.values() {
                if reg.spec.stage == stage && reg.spec.filter.matches(request) {
                    matches.push((ext.id.clone(), reg.clone()));
                }
            }
        }
        matches
    }

    /// Dispatches a `webRequest` lifecycle event to all matching extension listeners,
    /// collecting and merging [`BlockingResponse`] decisions from blocking listeners.
    pub async fn dispatch_web_request(
        &self,
        stage: WebRequestStage,
        details: &WebRequestDetails,
    ) -> WebExtResult<BlockingResponse> {
        let entries = self.matching_web_request_entries(stage, details);
        let event_name = stage.event_name();
        let mut blocking_responses = Vec::new();

        for (ext_id, reg) in entries {
            let is_blocking = reg.spec.extra_info_spec.iter().any(|s| s == "blocking");
            let pkt = EventPacket::for_context(
                ext_id,
                reg.context_id,
                event_name,
                vec![
                    json!(details),
                    json!({ "listenerId": reg.local_listener_id, "blocking": is_blocking }),
                ],
            );
            if is_blocking {
                if let Some(reply) = self
                    .host
                    .event_sink()
                    .dispatch_event_with_reply(pkt)
                    .await?
                {
                    if !reply.is_null() {
                        if let Ok(br) = serde_json::from_value::<BlockingResponse>(reply) {
                            blocking_responses.push(br);
                        }
                    }
                }
            } else {
                self.host.event_sink().dispatch_event(pkt).await?;
            }
        }

        Ok(merge_blocking_responses(&blocking_responses))
    }

    /// Resolves an extension-origin URL (e.g. `webext://<id>/assets/icon.png`) into raw bytes
    /// and a MIME type, enforcing extension enabled state, path-traversal safety, and
    /// `web_accessible_resources` when requested from a non-extension web origin.
    pub async fn resolve_extension_url(
        &self,
        url_str: &str,
        requester_origin_url: Option<&str>,
    ) -> WebExtResult<ResolvedAsset> {
        let scheme = self.host.runtime().extension_url_scheme();
        let prefix = format!("{scheme}://");
        let after_scheme = url_str.strip_prefix(&prefix).ok_or_else(|| {
            WebExtError::invalid_args(
                "resolve_extension_url",
                format!("expected URL starting with '{prefix}'"),
            )
        })?;
        // Split authority (which may be a Gecko email-style ID containing '@', a UUID, or Chrome ID)
        // from the path/query/fragment component.
        let (authority, raw_path_and_query) = after_scheme.split_once('/').ok_or_else(|| {
            WebExtError::invalid_args(
                "resolve_extension_url",
                "extension URL missing asset path after '/'",
            )
        })?;
        if authority.is_empty() {
            return Err(WebExtError::invalid_args(
                "resolve_extension_url",
                "missing extension id in URL",
            ));
        }
        let raw_path = raw_path_and_query
            .split(['?', '#'])
            .next()
            .unwrap_or(raw_path_and_query);
        let ext_id = ExtensionId::new(authority);
        let rel_path = normalize_rel_path(raw_path)?;

        // Check enabled state, web_accessible_resources, and package attachment
        let pkg_opt = {
            let map = self.extensions.read().unwrap();
            let ext = map
                .get(&ext_id)
                .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
            if !ext.is_enabled() {
                return Err(WebExtError::ExtensionDisabled(ext_id.to_string()));
            }
            if let Some(req_url) = requester_origin_url {
                let own_prefix = format!("{scheme}://{}/", ext_id.as_str());
                if !req_url.starts_with(&own_prefix) {
                    let allowed = ext.manifest.web_accessible_resources.iter().any(|rule| {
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
            ext.package.clone()
        };

        let bytes = if let Some(pkg) = pkg_opt {
            pkg.read_bytes(&rel_path)?.to_vec()
        } else if let Some(assets) = self.host.assets() {
            assets.read_bytes(&ext_id, &rel_path).await?
        } else {
            return Err(WebExtError::NotFound(format!(
                "no asset loader or package attached for '{ext_id}'"
            )));
        };

        Ok(ResolvedAsset {
            extension_id: ext_id,
            mime_type: guess_mime_type(&rel_path),
            path: rel_path,
            bytes,
        })
    }

    /// Exports a serializable snapshot of all non-temporary installed extensions, their enabled
    /// state, granted optional permissions, enabled static DNR rulesets, and dynamic DNR rules.
    pub fn export_snapshot(&self) -> RuntimeSnapshot {
        let map = self.extensions.read().unwrap();
        let mut extensions: Vec<ExtensionSnapshot> = map
            .values()
            .filter(|e| !e.temporary)
            .map(|e| {
                let mut enabled_static: Vec<String> =
                    e.dnr_enabled_static_ids.iter().cloned().collect();
                enabled_static.sort();
                let mut dynamic_rules: Vec<DnrRule> =
                    e.dnr_dynamic_rules.values().cloned().collect();
                dynamic_rules.sort_by_key(|r| r.id);
                ExtensionSnapshot {
                    id: e.id.clone(),
                    manifest: e.manifest.clone(),
                    state: e.state,
                    temporary: e.temporary,
                    optional_granted_permissions: e.permissions.optional_granted.clone(),
                    enabled_static_dnr_rulesets: enabled_static,
                    dynamic_dnr_rules: dynamic_rules,
                }
            })
            .collect();
        extensions.sort_by(|a, b| a.id.cmp(&b.id));
        RuntimeSnapshot {
            version: RuntimeSnapshot::CURRENT_VERSION,
            extensions,
        }
    }

    /// Restores extensions and persistent permissions/DNR state from a [`RuntimeSnapshot`]
    /// (without re-firing `runtime.onInstalled`).
    pub async fn restore_snapshot(&self, snapshot: RuntimeSnapshot) -> WebExtResult<()> {
        for snap in snapshot.extensions {
            let mut perms = PermissionState::new(
                snap.manifest.required_permissions.clone(),
                snap.manifest.optional_permissions.clone(),
            );
            perms.optional_granted = snap.optional_granted_permissions;

            let mut locales = LocaleCatalog::new(snap.manifest.default_locale.clone());
            if let (Some(assets), Some(def)) = (
                self.host.assets(),
                snap.manifest.default_locale.as_deref(),
            ) {
                let path = format!("_locales/{def}/messages.json");
                if let Ok(json) = assets.read_text(&snap.id, &path).await {
                    let _ = locales.add_locale_json(def, &json);
                }
            }

            let mut dnr_static_rulesets = HashMap::new();
            if let Some(assets) = self.host.assets() {
                for rs in &snap.manifest.dnr_rulesets {
                    if let Ok(json) = assets.read_text(&snap.id, &rs.path).await {
                        if let Ok(rules) = serde_json::from_str::<Vec<DnrRule>>(&json) {
                            dnr_static_rulesets.insert(rs.id.clone(), rules);
                        }
                    }
                }
            }

            let dnr_dynamic_rules = snap
                .dynamic_dnr_rules
                .into_iter()
                .map(|r| (r.id, r))
                .collect();

            let loaded = LoadedExtension {
                id: snap.id.clone(),
                manifest: snap.manifest,
                state: snap.state,
                temporary: snap.temporary,
                permissions: perms,
                locales,
                package: None,
                dnr_static_rulesets,
                dnr_enabled_static_ids: snap.enabled_static_dnr_rulesets.into_iter().collect(),
                dnr_dynamic_rules,
                dnr_session_rules: HashMap::new(),
                web_request_listeners: HashMap::new(),
                active_tab_grants: HashSet::new(),
            };
            self.extensions.write().unwrap().insert(snap.id, loaded);
        }
        Ok(())
    }

    // --- Browser-to-Extension Event Notification Helpers ---

    pub(crate) async fn emit_to_extension(
        &self,
        ext_id: &ExtensionId,
        event: &str,
        args: Vec<Value>,
    ) -> WebExtResult<()> {
        self.emit_to_extension_except(ext_id, None, event, args)
            .await
    }

    pub(crate) async fn emit_to_extension_except(
        &self,
        ext_id: &ExtensionId,
        exclude_ctx: Option<&ContextId>,
        event: &str,
        args: Vec<Value>,
    ) -> WebExtResult<()> {
        let packets = self
            .events
            .read()
            .unwrap()
            .build_packets_except(ext_id, exclude_ctx, event, args);
        dispatch_packets(self.host.event_sink(), packets).await
    }

    pub(crate) async fn emit_to_extension_except_with_reply(
        &self,
        ext_id: &ExtensionId,
        exclude_ctx: Option<&ContextId>,
        event: &str,
        args: Vec<Value>,
    ) -> WebExtResult<Option<Value>> {
        let packets = self
            .events
            .read()
            .unwrap()
            .build_packets_except(ext_id, exclude_ctx, event, args);
        dispatch_packets_with_reply(self.host.event_sink(), packets).await
    }

    pub(crate) async fn emit_direct(&self, packet: EventPacket) -> WebExtResult<()> {
        self.host.event_sink().dispatch_event(packet).await
    }

    /// Notifies all enabled extensions that the browser profile started (`runtime.onStartup`).
    pub async fn notify_startup(&self) -> WebExtResult<()> {
        let enabled_ids: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled())
            .map(|e| e.id.clone())
            .collect();
        for id in enabled_ids {
            self.emit_to_extension(&id, "runtime.onStartup", vec![])
                .await?;
        }
        Ok(())
    }

    /// Notifies enabled extensions of a newly created tab (`tabs.onCreated`), redacting
    /// sensitive tab fields for extensions lacking `tabs` or matching host permission.
    pub async fn notify_tab_created(&self, tab: &Tab) -> WebExtResult<()> {
        let targets: Vec<(ExtensionId, Tab)> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled())
            .map(|e| {
                let visible = tab_for_extension(e, tab);
                (e.id.clone(), visible)
            })
            .collect();
        for (id, visible_tab) in targets {
            self.emit_to_extension(&id, "tabs.onCreated", vec![json!(visible_tab)])
                .await?;
        }
        Ok(())
    }

    /// Notifies enabled extensions of a tab update (`tabs.onUpdated`).
    pub async fn notify_tab_updated(
        &self,
        tab_id: TabId,
        change_info: Value,
        tab: &Tab,
    ) -> WebExtResult<()> {
        let targets: Vec<(ExtensionId, Tab)> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled())
            .map(|e| (e.id.clone(), tab_for_extension(e, tab)))
            .collect();
        for (id, visible_tab) in targets {
            self.emit_to_extension(
                &id,
                "tabs.onUpdated",
                vec![json!(tab_id), change_info.clone(), json!(visible_tab)],
            )
            .await?;
        }
        Ok(())
    }

    /// Notifies enabled extensions that a tab was closed (`tabs.onRemoved`).
    pub async fn notify_tab_removed(
        &self,
        tab_id: TabId,
        window_id: webext_core::WindowId,
        is_window_closing: bool,
    ) -> WebExtResult<()> {
        self.revoke_active_tab(tab_id);
        let ids: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled())
            .map(|e| e.id.clone())
            .collect();
        let remove_info = json!({ "windowId": window_id, "isWindowClosing": is_window_closing });
        for id in ids {
            self.emit_to_extension(
                &id,
                "tabs.onRemoved",
                vec![json!(tab_id), remove_info.clone()],
            )
            .await?;
        }
        Ok(())
    }

    /// Notifies enabled extensions that the active tab changed in a window (`tabs.onActivated`).
    pub async fn notify_tab_activated(
        &self,
        tab_id: TabId,
        window_id: webext_core::WindowId,
        previous_tab_id: Option<TabId>,
    ) -> WebExtResult<()> {
        let ids: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled())
            .map(|e| e.id.clone())
            .collect();
        let active_info = json!({
            "tabId": tab_id,
            "windowId": window_id,
            "previousTabId": previous_tab_id,
        });
        for id in ids {
            self.emit_to_extension(&id, "tabs.onActivated", vec![active_info.clone()])
                .await?;
        }
        Ok(())
    }

    /// Notifies enabled extensions that a browser window was created (`windows.onCreated`).
    pub async fn notify_window_created(
        &self,
        window: &webext_core::api::windows::Window,
    ) -> WebExtResult<()> {
        let ids: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled())
            .map(|e| e.id.clone())
            .collect();
        for id in ids {
            self.emit_to_extension(&id, "windows.onCreated", vec![json!(window)])
                .await?;
        }
        Ok(())
    }

    /// Notifies enabled extensions that a browser window was closed (`windows.onRemoved`).
    pub async fn notify_window_removed(
        &self,
        window_id: webext_core::WindowId,
    ) -> WebExtResult<()> {
        let ids: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled())
            .map(|e| e.id.clone())
            .collect();
        for id in ids {
            self.emit_to_extension(&id, "windows.onRemoved", vec![json!(window_id)])
                .await?;
        }
        Ok(())
    }

    /// Notifies enabled extensions that window focus changed (`windows.onFocusChanged`).
    pub async fn notify_window_focus_changed(
        &self,
        window_id: webext_core::WindowId,
    ) -> WebExtResult<()> {
        let ids: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled())
            .map(|e| e.id.clone())
            .collect();
        for id in ids {
            self.emit_to_extension(&id, "windows.onFocusChanged", vec![json!(window_id)])
                .await?;
        }
        Ok(())
    }

    /// Notifies an extension that the user clicked its toolbar button (`action.onClicked` / `browserAction.onClicked`)
    /// and automatically grants `activeTab` for `tab.id`.
    pub async fn notify_action_clicked(
        &self,
        ext_id: &ExtensionId,
        tab: &Tab,
    ) -> WebExtResult<()> {
        let _ = self.grant_active_tab(ext_id, tab.id);
        let (event_name, visible_tab) = {
            let map = self.extensions.read().unwrap();
            let ext = map
                .get(ext_id)
                .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
            let ev = match ext.manifest.manifest_version {
                ManifestVersion::V2 => "browserAction.onClicked",
                ManifestVersion::V3 => "action.onClicked",
            };
            (ev, tab_for_extension(ext, tab))
        };
        self.emit_to_extension(ext_id, event_name, vec![json!(visible_tab)])
            .await
    }

    /// Notifies an extension that one of its context menu items was clicked (`menus.onClicked` & `contextMenus.onClicked`).
    pub async fn notify_menu_clicked(
        &self,
        ext_id: &ExtensionId,
        info: MenuOnClickData,
        tab: Option<&Tab>,
    ) -> WebExtResult<()> {
        if let Some(t) = tab {
            let _ = self.grant_active_tab(ext_id, t.id);
        }
        let args = match tab {
            Some(t) => vec![json!(info), json!(t)],
            None => vec![json!(info)],
        };
        self.emit_to_extension(ext_id, "contextMenus.onClicked", args.clone())
            .await?;
        self.emit_to_extension(ext_id, "menus.onClicked", args).await
    }

    /// Notifies an extension that a scheduled alarm fired (`alarms.onAlarm`).
    pub async fn notify_alarm_fired(&self, ext_id: &ExtensionId, alarm: Alarm) -> WebExtResult<()> {
        self.emit_to_extension(ext_id, "alarms.onAlarm", vec![json!(alarm)])
            .await
    }

    /// Notifies enabled extensions with `cookies` + matching host permission that a cookie changed (`cookies.onChanged`).
    pub async fn notify_cookie_changed(&self, change: CookieChangeInfo) -> WebExtResult<()> {
        let scheme = if change.cookie.secure { "https" } else { "http" };
        let domain = change.cookie.domain.trim_start_matches('.');
        let cookie_url = format!("{scheme}://{domain}{}", change.cookie.path);
        let targets: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| {
                e.is_enabled()
                    && e.permissions.has_api(&ApiPermission::Cookies)
                    && e.permissions.has_host_str(&cookie_url)
            })
            .map(|e| e.id.clone())
            .collect();
        for id in targets {
            self.emit_to_extension(&id, "cookies.onChanged", vec![json!(change)])
                .await?;
        }
        Ok(())
    }

    /// Notifies enabled extensions with `webNavigation` permission of a navigation lifecycle event.
    pub async fn notify_navigation_event(
        &self,
        event_type: NavigationEventType,
        details: NavigationDetails,
    ) -> WebExtResult<()> {
        let targets: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled() && e.permissions.has_api(&ApiPermission::WebNavigation))
            .map(|e| e.id.clone())
            .collect();
        let ev_name = event_type.event_name();
        for id in targets {
            self.emit_to_extension(&id, ev_name, vec![json!(details)])
                .await?;
        }
        Ok(())
    }

    /// Notifies an extension that one of its keyboard shortcuts fired (`commands.onCommand`),
    /// granting `activeTab` for `tab` if provided.
    pub async fn notify_command(
        &self,
        ext_id: &ExtensionId,
        command_name: &str,
        tab: Option<&Tab>,
    ) -> WebExtResult<()> {
        if let Some(t) = tab {
            let _ = self.grant_active_tab(ext_id, t.id);
        }
        let args = match tab {
            Some(t) => vec![json!(command_name), json!(t)],
            None => vec![json!(command_name)],
        };
        self.emit_to_extension(ext_id, "commands.onCommand", args)
            .await
    }

    /// Notifies an extension that the user clicked one of its notifications (`notifications.onClicked`).
    pub async fn notify_notification_clicked(
        &self,
        ext_id: &ExtensionId,
        notification_id: &str,
    ) -> WebExtResult<()> {
        self.emit_to_extension(
            ext_id,
            "notifications.onClicked",
            vec![json!(notification_id)],
        )
        .await
    }

    /// Notifies an extension that a notification was closed (`notifications.onClosed`).
    pub async fn notify_notification_closed(
        &self,
        ext_id: &ExtensionId,
        notification_id: &str,
        by_user: bool,
    ) -> WebExtResult<()> {
        self.emit_to_extension(
            ext_id,
            "notifications.onClosed",
            vec![json!(notification_id), json!(by_user)],
        )
        .await
    }

    /// Notifies an extension that a notification action button was clicked (`notifications.onButtonClicked`).
    pub async fn notify_notification_button_clicked(
        &self,
        ext_id: &ExtensionId,
        notification_id: &str,
        button_index: usize,
    ) -> WebExtResult<()> {
        self.emit_to_extension(
            ext_id,
            "notifications.onButtonClicked",
            vec![json!(notification_id), json!(button_index)],
        )
        .await
    }

    /// Notifies enabled extensions with `downloads` permission of a newly created download (`downloads.onCreated`).
    pub async fn notify_download_created(&self, item: &DownloadItem) -> WebExtResult<()> {
        let targets: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled() && e.permissions.has_api(&ApiPermission::Downloads))
            .map(|e| e.id.clone())
            .collect();
        for id in targets {
            self.emit_to_extension(&id, "downloads.onCreated", vec![json!(item)])
                .await?;
        }
        Ok(())
    }

    /// Notifies enabled extensions with `downloads` permission of a download delta (`downloads.onChanged`).
    pub async fn notify_download_changed(&self, delta: Value) -> WebExtResult<()> {
        let targets: Vec<ExtensionId> = self
            .extensions
            .read()
            .unwrap()
            .values()
            .filter(|e| e.is_enabled() && e.permissions.has_api(&ApiPermission::Downloads))
            .map(|e| e.id.clone())
            .collect();
        for id in targets {
            self.emit_to_extension(&id, "downloads.onChanged", vec![delta.clone()])
                .await?;
        }
        Ok(())
    }
}

pub(crate) fn tab_for_extension(ext: &LoadedExtension, tab: &Tab) -> Tab {
    let has_tabs = ext.permissions.has_api(&ApiPermission::Tabs);
    let has_host = tab
        .url
        .as_deref()
        .is_some_and(|u| ext.has_host_access(u, Some(tab.id)));
    if has_tabs || has_host {
        tab.clone()
    } else {
        tab.redact_sensitive()
    }
}
