use crate::id::{FrameId, TabId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// JavaScript world where a content script runs (`scripting.ExecutionWorld`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ExecutionWorld {
    #[default]
    Isolated,
    Main,
}

/// Document lifecycle stage when a content script injects (`extensionTypes.RunAt`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunAt {
    DocumentStart,
    DocumentEnd,
    #[default]
    DocumentIdle,
}

/// Target tab and frames for `scripting.executeScript` / `insertCSS` / `removeCSS`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InjectionTarget {
    pub tab_id: TabId,
    #[serde(default)]
    pub frame_ids: Option<Vec<FrameId>>,
    #[serde(default)]
    pub all_frames: bool,
}

/// Request passed to `scripting.executeScript(injection)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptInjection {
    pub target: InjectionTarget,
    #[serde(default)]
    pub files: Option<Vec<String>>,
    /// Inline JS source (supported for MV2 `tabs.executeScript` bridge and serialized functions).
    #[serde(default)]
    pub code: Option<String>,
    /// Function source string serialized by the JS shim for `scripting.executeScript({ func, args })`.
    #[serde(default)]
    pub func: Option<String>,
    #[serde(default)]
    pub args: Vec<Value>,
    #[serde(default)]
    pub world: ExecutionWorld,
    #[serde(default)]
    pub inject_immediately: bool,
}

/// Result of a single frame's script execution (`scripting.InjectionResult`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InjectionResult {
    pub frame_id: FrameId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    #[serde(default)]
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// CSS origin (`scripting.StyleOrigin`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StyleOrigin {
    #[default]
    Author,
    User,
}

/// Request passed to `scripting.insertCSS` / `scripting.removeCSS`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CssInjection {
    pub target: InjectionTarget,
    #[serde(default)]
    pub files: Option<Vec<String>>,
    #[serde(default)]
    pub css: Option<String>,
    #[serde(default)]
    pub origin: StyleOrigin,
}

/// Dynamically registered content script (`scripting.RegisteredContentScript`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredContentScript {
    pub id: String,
    #[serde(default)]
    pub matches: Vec<String>,
    #[serde(default)]
    pub exclude_matches: Vec<String>,
    #[serde(default)]
    pub js: Vec<String>,
    #[serde(default)]
    pub css: Vec<String>,
    #[serde(default)]
    pub all_frames: bool,
    #[serde(default = "default_true")]
    pub persist_across_sessions: bool,
    #[serde(default)]
    pub run_at: RunAt,
    #[serde(default)]
    pub world: ExecutionWorld,
}

fn default_true() -> bool {
    true
}

/// Filter passed to `scripting.getRegisteredContentScripts` / `unregisterContentScripts`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentScriptFilter {
    #[serde(default)]
    pub ids: Option<Vec<String>>,
}
