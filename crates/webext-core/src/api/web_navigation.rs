use crate::id::{FrameId, TabId};
use serde::{Deserialize, Serialize};

/// Stage of a `webNavigation` lifecycle event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NavigationEventType {
    OnBeforeNavigate,
    OnCommitted,
    OnDOMContentLoaded,
    OnCompleted,
    OnErrorOccurred,
    OnHistoryStateUpdated,
    OnReferenceFragmentUpdated,
}

impl NavigationEventType {
    pub fn event_name(self) -> &'static str {
        match self {
            Self::OnBeforeNavigate => "webNavigation.onBeforeNavigate",
            Self::OnCommitted => "webNavigation.onCommitted",
            Self::OnDOMContentLoaded => "webNavigation.onDOMContentLoaded",
            Self::OnCompleted => "webNavigation.onCompleted",
            Self::OnErrorOccurred => "webNavigation.onErrorOccurred",
            Self::OnHistoryStateUpdated => "webNavigation.onHistoryStateUpdated",
            Self::OnReferenceFragmentUpdated => "webNavigation.onReferenceFragmentUpdated",
        }
    }
}

/// Information about a single frame inside a tab (`webNavigation.getFrame` / `getAllFrames`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameDetails {
    pub frame_id: FrameId,
    pub parent_frame_id: FrameId,
    pub url: String,
    #[serde(default)]
    pub error_occurred: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
}

/// Event payload for `webNavigation.on*` events.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavigationDetails {
    pub tab_id: TabId,
    pub url: String,
    pub frame_id: FrameId,
    pub parent_frame_id: FrameId,
    pub time_stamp: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
