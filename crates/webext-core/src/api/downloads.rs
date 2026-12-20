use serde::{Deserialize, Serialize};

/// Download transfer state (`downloads.State`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    #[default]
    InProgress,
    Interrupted,
    Complete,
}

/// Action taken on filename conflict (`downloads.FilenameConflictAction`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilenameConflictAction {
    #[default]
    Uniquify,
    Overwrite,
    Prompt,
}

/// Download item metadata (`downloads.DownloadItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    pub id: i64,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_url: Option<String>,
    pub filename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    pub start_time: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_time: Option<String>,
    pub state: DownloadState,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub bytes_received: u64,
    #[serde(default)]
    pub total_bytes: i64,
    #[serde(default)]
    pub incognito: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Options passed to `downloads.download(options)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadOptions {
    pub url: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub conflict_action: FilenameConflictAction,
    #[serde(default)]
    pub save_as: bool,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub incognito: bool,
}

/// Query passed to `downloads.search` / `downloads.erase`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadQuery {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub state: Option<DownloadState>,
    #[serde(default)]
    pub paused: Option<bool>,
    #[serde(default)]
    pub limit: Option<usize>,
}
