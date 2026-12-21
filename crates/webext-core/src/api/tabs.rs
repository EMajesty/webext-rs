use crate::id::{TabId, WindowId};
use serde::{Deserialize, Serialize};

/// Loading status of a tab (`tabs.TabStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabStatus {
    Unloaded,
    Loading,
    Complete,
}

/// Audio mute state (`tabs.MutedInfo`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutedInfo {
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension_id: Option<String>,
}

/// Browser tab representation (`tabs.Tab`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tab {
    pub id: TabId,
    pub index: usize,
    pub window_id: WindowId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opener_tab_id: Option<TabId>,
    #[serde(default)]
    pub highlighted: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub audible: bool,
    #[serde(default)]
    pub discarded: bool,
    #[serde(default)]
    pub incognito: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted_info: Option<MutedInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fav_icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<TabStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

impl Tab {
    /// Returns a redacted copy of this tab when the caller lacks `tabs` permission or matching host permission.
    pub fn redact_sensitive(&self) -> Self {
        let mut copy = self.clone();
        copy.url = None;
        copy.pending_url = None;
        copy.title = None;
        copy.fav_icon_url = None;
        copy
    }
}

/// Filter passed to `tabs.query(queryInfo)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabQueryInfo {
    #[serde(default)]
    pub active: Option<bool>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub audible: Option<bool>,
    #[serde(default)]
    pub discarded: Option<bool>,
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub highlighted: Option<bool>,
    #[serde(default)]
    pub current_window: Option<bool>,
    #[serde(default)]
    pub last_focused_window: Option<bool>,
    #[serde(default)]
    pub status: Option<TabStatus>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub url: Option<TabUrlQuery>,
    #[serde(default)]
    pub window_id: Option<WindowId>,
    #[serde(default)]
    pub index: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TabUrlQuery {
    Single(String),
    Multiple(Vec<String>),
}

/// Properties passed to `tabs.create(createProperties)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTabProperties {
    #[serde(default)]
    pub window_id: Option<WindowId>,
    #[serde(default)]
    pub index: Option<usize>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub active: Option<bool>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub opener_tab_id: Option<TabId>,
}

/// Properties passed to `tabs.update(tabId, updateProperties)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTabProperties {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub active: Option<bool>,
    #[serde(default)]
    pub highlighted: Option<bool>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub opener_tab_id: Option<TabId>,
}

/// Properties passed to `tabs.reload(tabId, reloadProperties)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReloadTabProperties {
    #[serde(default)]
    pub bypass_cache: bool,
}

/// Properties passed to `tabs.move(tabIds, moveProperties)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveTabProperties {
    #[serde(default)]
    pub window_id: Option<WindowId>,
    pub index: isize,
}

/// Options passed to `tabs.captureVisibleTab(windowId, options)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureVisibleTabOptions {
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub quality: Option<u8>,
}
