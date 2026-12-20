use crate::id::TabId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Color specification accepted by `action.setBadgeBackgroundColor` / `setBadgeTextColor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ColorValue {
    Css(String),
    Rgba([u8; 4]),
}

/// Target scope for action getters/setters (`tabId` optional = global default).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionTabDetails {
    #[serde(default)]
    pub tab_id: Option<TabId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetTitleDetails {
    pub title: String,
    #[serde(default)]
    pub tab_id: Option<TabId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPopupDetails {
    pub popup: String,
    #[serde(default)]
    pub tab_id: Option<TabId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBadgeTextDetails {
    pub text: Option<String>,
    #[serde(default)]
    pub tab_id: Option<TabId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBadgeColorDetails {
    pub color: ColorValue,
    #[serde(default)]
    pub tab_id: Option<TabId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ActionIconPath {
    Single(String),
    Sized(BTreeMap<String, String>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetIconDetails {
    #[serde(default)]
    pub path: Option<ActionIconPath>,
    #[serde(default)]
    pub tab_id: Option<TabId>,
}
