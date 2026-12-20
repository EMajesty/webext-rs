use crate::id::{TabId, WindowId};
use serde::{Deserialize, Serialize};

/// Per-tab or global side panel configuration (`sidePanel.PanelOptions`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidePanelOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<TabId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// Side panel toolbar click behavior (`sidePanel.PanelBehavior`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidePanelBehavior {
    #[serde(default)]
    pub open_panel_on_action_click: bool,
}

/// Target passed to `sidePanel.open(options)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSidePanelOptions {
    #[serde(default)]
    pub tab_id: Option<TabId>,
    #[serde(default)]
    pub window_id: Option<WindowId>,
}
