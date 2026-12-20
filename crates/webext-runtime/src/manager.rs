use crate::dispatcher::RpcDispatcher;
use crate::events::{dispatch_packets, EventRouter};
use crate::extension::{ExtensionState, InstallOptions, LoadedExtension};
use crate::js_bridge::{generate_js_bridge_shim, JsBridgeConfig};
use crate::messaging::MessagingHub;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use webext_core::api::alarms::Alarm;
use webext_core::api::cookies::CookieChangeInfo;
use webext_core::api::dnr::{DnrEngine, DnrMatchOutcome, DnrRule};
use webext_core::api::menus::MenuOnClickData;
use webext_core::api::runtime::{InstalledDetails, OnInstalledReason};
use webext_core::api::tabs::Tab;
use webext_core::api::web_request::WebRequestDetails;
use webext_core::match_pattern::glob_match;
use webext_core::{
    ApiPermission, CallerContext, ContentScriptManifest, ContextId, EventPacket, ExtensionId,
    LocaleCatalog, ManifestVersion, NormalizedManifest, PermissionState, RpcRequest, RpcResponse,
    TabId, WebExtError, WebExtResult,
};
use webext_host::BrowserHost;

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
}

impl<H: BrowserHost> ExtensionManager<H> {
    pub fn new(host: Arc<H>) -> Self {
        Self {
            host,
            extensions: RwLock::new(HashMap::new()),
            events: RwLock::new(EventRouter::new()),
            messaging: RwLock::new(MessagingHub::new()),
            next_id_seq: AtomicU64::new(1),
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

        let loaded = LoadedExtension {
            id: ext_id.clone(),
            manifest,
            state: ExtensionState::Enabled,
            temporary: options.temporary,
            permissions,
            locales,
            dnr_static_rulesets,
            dnr_enabled_static_ids,
            dnr_dynamic_rules: HashMap::new(),
            dnr_session_rules: HashMap::new(),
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

    pub async fn uninstall(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
        let removed = self.extensions.write().unwrap().remove(ext_id);
        if removed.is_none() {
            return Err(WebExtError::ExtensionNotFound(ext_id.to_string()));
        }
        self.events.write().unwrap().remove_extension(ext_id);
        self.messaging.write().unwrap().remove_extension(ext_id);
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
    pub fn generate_js_shim(&self, caller: CallerContext) -> String {
        let cfg = JsBridgeConfig::new(caller, self.host.runtime().extension_url_scheme());
        generate_js_bridge_shim(&cfg)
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
    /// across all enabled extensions.
    pub fn evaluate_dnr(&self, request: &WebRequestDetails) -> Option<DnrMatchOutcome> {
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
        DnrEngine::evaluate(request, rules.iter().map(|(id, r)| (id, r)))
    }

    // --- Browser-to-Extension Event Notification Helpers ---

    pub(crate) async fn emit_to_extension(
        &self,
        ext_id: &ExtensionId,
        event: &str,
        args: Vec<Value>,
    ) -> WebExtResult<()> {
        let packets = self.events.read().unwrap().build_packets(ext_id, event, args);
        dispatch_packets(self.host.event_sink(), packets).await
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
