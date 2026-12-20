use crate::api::tabs::Tab;
use crate::id::{TabId, WindowId};
use serde::{Deserialize, Serialize};

/// Browser window type (`windows.WindowType`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowType {
    #[default]
    Normal,
    Popup,
    Panel,
    App,
    Devtools,
}

/// Browser window state (`windows.WindowState`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowState {
    #[default]
    Normal,
    Minimized,
    Maximized,
    Fullscreen,
}

/// Browser window representation (`windows.Window`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub id: WindowId,
    pub focused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tabs: Option<Vec<Tab>>,
    #[serde(default)]
    pub incognito: bool,
    #[serde(default, rename = "type")]
    pub window_type: WindowType,
    #[serde(default)]
    pub state: WindowState,
    #[serde(default)]
    pub always_on_top: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Query options passed to `windows.get` / `windows.getAll`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowGetInfo {
    #[serde(default)]
    pub populate: bool,
    #[serde(default)]
    pub window_types: Option<Vec<WindowType>>,
}

/// Options passed to `windows.create(createData)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateWindowData {
    #[serde(default)]
    pub url: Option<WindowUrlSpec>,
    #[serde(default)]
    pub tab_id: Option<TabId>,
    #[serde(default)]
    pub left: Option<i32>,
    #[serde(default)]
    pub top: Option<i32>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub focused: Option<bool>,
    #[serde(default)]
    pub incognito: Option<bool>,
    #[serde(default, rename = "type")]
    pub window_type: Option<WindowType>,
    #[serde(default)]
    pub state: Option<WindowState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WindowUrlSpec {
    Single(String),
    Multiple(Vec<String>),
}

/// Options passed to `windows.update(windowId, updateInfo)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateWindowInfo {
    #[serde(default)]
    pub left: Option<i32>,
    #[serde(default)]
    pub top: Option<i32>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub focused: Option<bool>,
    #[serde(default)]
    pub state: Option<WindowState>,
    #[serde(default)]
    pub draw_attention: Option<bool>,
}
