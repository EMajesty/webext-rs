use serde::{Deserialize, Serialize};

/// Navigation transition type (`history.TransitionType`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionType {
    #[default]
    Link,
    Typed,
    AutoBookmark,
    AutoSubframe,
    ManualSubframe,
    Generated,
    AutoToplevel,
    FormSubmit,
    Reload,
    Keyword,
    KeywordGenerated,
}

/// Entry in browsing history (`history.HistoryItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_visit_time: Option<u64>,
    #[serde(default)]
    pub visit_count: u64,
    #[serde(default)]
    pub typed_count: u64,
}

/// Individual visit record (`history.VisitItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisitItem {
    pub id: String,
    pub visit_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visit_time: Option<u64>,
    #[serde(default)]
    pub referring_visit_id: String,
    pub transition: TransitionType,
}

/// Query passed to `history.search(query)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchQuery {
    pub text: String,
    #[serde(default)]
    pub start_time: Option<u64>,
    #[serde(default)]
    pub end_time: Option<u64>,
    #[serde(default)]
    pub max_results: Option<usize>,
}

/// Details passed to `history.addUrl(details)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddHistoryUrlDetails {
    pub url: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub transition: Option<TransitionType>,
    #[serde(default)]
    pub visit_time: Option<u64>,
}

/// Time range passed to `history.deleteRange(range)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDeleteRange {
    pub start_time: u64,
    pub end_time: u64,
}
