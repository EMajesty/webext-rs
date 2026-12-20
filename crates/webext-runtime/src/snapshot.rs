use crate::extension::ExtensionState;
use serde::{Deserialize, Serialize};
use webext_core::api::dnr::DnrRule;
use webext_core::{ExtensionId, NormalizedManifest, PermissionSet};

/// Serializable persistent snapshot of a single installed extension's state.
///
/// Browser engines can serialize [`RuntimeSnapshot`] to disk (JSON, SQLite, etc.) and restore
/// it on startup using [`crate::ExtensionManager::restore_snapshot`]. Session-scoped DNR rules
/// and temporary `activeTab` grants are intentionally omitted per spec.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionSnapshot {
    pub id: ExtensionId,
    pub manifest: NormalizedManifest,
    pub state: ExtensionState,
    pub temporary: bool,
    pub optional_granted_permissions: PermissionSet,
    pub enabled_static_dnr_rulesets: Vec<String>,
    pub dynamic_dnr_rules: Vec<DnrRule>,
}

/// Serializable snapshot of all non-temporary extensions and persistent runtime state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeSnapshot {
    pub version: u32,
    pub extensions: Vec<ExtensionSnapshot>,
}

impl RuntimeSnapshot {
    pub const CURRENT_VERSION: u32 = 1;
}
