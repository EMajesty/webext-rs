use crate::id::ExtensionId;
use serde::{Deserialize, Serialize};

/// Installation type (`management.ExtensionInstallType`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionInstallType {
    Admin,
    Development,
    #[default]
    Normal,
    Sideload,
    Other,
}

/// Public extension metadata returned by `management.get` / `getSelf` / `getAll`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionInfo {
    pub id: ExtensionId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_name: Option<String>,
    pub description: String,
    pub version: String,
    pub enabled: bool,
    pub may_disable: bool,
    pub install_type: ExtensionInstallType,
    #[serde(rename = "type")]
    pub extension_type: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub host_permissions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options_url: Option<String>,
}
