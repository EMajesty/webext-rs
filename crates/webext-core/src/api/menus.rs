use crate::id::{FrameId, MenuItemId};
use serde::{Deserialize, Serialize};

/// UI context in which a context menu item appears (`menus.ContextType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MenuContextType {
    All,
    Page,
    Frame,
    Selection,
    Link,
    Editable,
    Image,
    Video,
    Audio,
    Action,
    BrowserAction,
    PageAction,
    Tab,
}

/// Visual type of a context menu item (`menus.ItemType`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MenuItemType {
    #[default]
    Normal,
    Checkbox,
    Radio,
    Separator,
}

/// Properties passed to `menus.create` / `contextMenus.create`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateMenuProperties {
    #[serde(default)]
    pub id: Option<MenuItemId>,
    #[serde(default, rename = "type")]
    pub item_type: MenuItemType,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default)]
    pub contexts: Vec<MenuContextType>,
    #[serde(default)]
    pub parent_id: Option<MenuItemId>,
    #[serde(default)]
    pub document_url_patterns: Vec<String>,
    #[serde(default)]
    pub target_url_patterns: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub visible: bool,
}

impl Default for CreateMenuProperties {
    fn default() -> Self {
        Self {
            id: None,
            item_type: MenuItemType::default(),
            title: None,
            checked: None,
            contexts: Vec::new(),
            parent_id: None,
            document_url_patterns: Vec::new(),
            target_url_patterns: Vec::new(),
            enabled: true,
            visible: true,
        }
    }
}

fn default_true() -> bool {
    true
}

/// Properties passed to `menus.update` / `contextMenus.update`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMenuProperties {
    #[serde(default, rename = "type")]
    pub item_type: Option<MenuItemType>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default)]
    pub contexts: Option<Vec<MenuContextType>>,
    #[serde(default)]
    pub parent_id: Option<MenuItemId>,
    #[serde(default)]
    pub document_url_patterns: Option<Vec<String>>,
    #[serde(default)]
    pub target_url_patterns: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub visible: Option<bool>,
}

/// Click metadata passed to `menus.onClicked` / `contextMenus.onClicked`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuOnClickData {
    pub menu_item_id: MenuItemId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_menu_item_id: Option<MenuItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<FrameId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_text: Option<String>,
    #[serde(default)]
    pub editable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_checked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}
