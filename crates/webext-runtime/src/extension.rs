use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use webext_core::api::dnr::DnrRule;
use webext_core::api::web_request::WebRequestListenerSpec;
use webext_core::{
    ContextId, ExtensionId, ExtensionPackage, LocaleCatalog, NormalizedManifest, PermissionState,
    RuleId, TabId,
};

/// A `webRequest` listener bound to the JS execution context that registered it.
#[derive(Debug, Clone)]
pub struct RegisteredWebRequestListener {
    pub context_id: ContextId,
    /// Listener ID generated inside the owning JS realm.
    pub local_listener_id: String,
    /// Globally unique host-scoped listener ID passed to [`webext_host::WebRequestHost`].
    pub host_listener_id: String,
    pub spec: WebRequestListenerSpec,
}

/// Builds a globally unique host listener ID combining `(context_id, local_listener_id)`
/// so independent JS realms can never collide in `WebRequestHost`.
pub fn scoped_web_request_listener_id(context_id: &ContextId, local_listener_id: &str) -> String {
    format!("{}::{local_listener_id}", context_id.as_str())
}

/// Lifecycle state of an installed WebExtension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExtensionState {
    Enabled,
    Disabled,
}

/// Options supplied when installing or updating an extension in [`crate::ExtensionManager`].
#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    /// Explicit extension ID override (otherwise uses `browser_specific_settings.gecko.id`, CRX ID, or generates one).
    pub id: Option<ExtensionId>,
    /// Marks the extension as temporarily loaded (e.g., unpacked developer mode).
    pub temporary: bool,
    /// Pre-loaded locale catalog (if omitted and `BrowserHost::assets()` is available, default locale is loaded automatically).
    pub locales: Option<LocaleCatalog>,
    /// Pre-loaded static DNR rulesets keyed by ruleset ID from the manifest.
    pub static_dnr_rulesets: HashMap<String, Vec<DnrRule>>,
    /// Optional attached package archive/directory for serving `webext://` assets directly.
    pub package: Option<Arc<ExtensionPackage>>,
}

/// Runtime state of a loaded WebExtension managed by [`crate::ExtensionManager`].
#[derive(Debug, Clone)]
pub struct LoadedExtension {
    pub id: ExtensionId,
    pub manifest: NormalizedManifest,
    pub state: ExtensionState,
    pub temporary: bool,
    pub permissions: PermissionState,
    pub locales: LocaleCatalog,
    /// Optional packaged asset bundle (from unpacked dir / `.zip` / `.xpi` / `.crx`).
    pub package: Option<Arc<ExtensionPackage>>,
    /// Static DNR rulesets declared in manifest.
    pub dnr_static_rulesets: HashMap<String, Vec<DnrRule>>,
    /// Currently enabled static DNR ruleset IDs.
    pub dnr_enabled_static_ids: HashSet<String>,
    /// Dynamic DNR rules (persisted across sessions via snapshots).
    pub dnr_dynamic_rules: HashMap<RuleId, DnrRule>,
    /// Session-scoped DNR rules (cleared on browser restart).
    pub dnr_session_rules: HashMap<RuleId, DnrRule>,
    /// Registered `webRequest` listeners keyed by `(owning_context_id, local_listener_id)`.
    pub web_request_listeners: HashMap<(ContextId, String), RegisteredWebRequestListener>,
    /// Tabs temporarily granted host access via `activeTab` user gesture.
    pub active_tab_grants: HashSet<TabId>,
}

impl LoadedExtension {
    pub fn is_enabled(&self) -> bool {
        self.state == ExtensionState::Enabled
    }

    /// Returns true if this extension has host access to `url`, either via manifest/optional
    /// host permissions or via an `activeTab` grant on `tab_id`.
    pub fn has_host_access(&self, url: &str, tab_id: Option<TabId>) -> bool {
        if self.permissions.has_host_str(url) {
            return true;
        }
        if let Some(tid) = tab_id {
            if self.permissions.has_api(&webext_core::ApiPermission::ActiveTab)
                && self.active_tab_grants.contains(&tid)
            {
                return true;
            }
        }
        false
    }

    /// Iterates over all active DNR rules (enabled static rulesets + dynamic + session).
    pub fn active_dnr_rules(&self) -> impl Iterator<Item = &DnrRule> {
        let static_iter = self
            .dnr_enabled_static_ids
            .iter()
            .filter_map(|id| self.dnr_static_rulesets.get(id))
            .flat_map(|rules| rules.iter());
        let dynamic_iter = self.dnr_dynamic_rules.values();
        let session_iter = self.dnr_session_rules.values();
        static_iter.chain(dynamic_iter).chain(session_iter)
    }
}
