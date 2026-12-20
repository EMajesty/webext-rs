use crate::id::{FrameId, TabId};
use crate::match_pattern::MatchPattern;
use serde::{Deserialize, Serialize};

/// Network resource type shared across `webRequest` and `declarativeNetRequest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceType {
    MainFrame,
    SubFrame,
    Stylesheet,
    Script,
    Image,
    Font,
    Object,
    Xmlhttprequest,
    Ping,
    CspReport,
    Media,
    Websocket,
    Webtransport,
    Webbundle,
    Other,
}

/// HTTP header name/value pair (`webRequest.HttpHeaders`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpHeader {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_value: Option<Vec<u8>>,
}

/// Lifecycle stage of an HTTP request in `webRequest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WebRequestStage {
    OnBeforeRequest,
    OnBeforeSendHeaders,
    OnSendHeaders,
    OnHeadersReceived,
    OnAuthRequired,
    OnBeforeRedirect,
    OnResponseStarted,
    OnCompleted,
    OnErrorOccurred,
}

impl WebRequestStage {
    pub fn event_name(self) -> &'static str {
        match self {
            Self::OnBeforeRequest => "webRequest.onBeforeRequest",
            Self::OnBeforeSendHeaders => "webRequest.onBeforeSendHeaders",
            Self::OnSendHeaders => "webRequest.onSendHeaders",
            Self::OnHeadersReceived => "webRequest.onHeadersReceived",
            Self::OnAuthRequired => "webRequest.onAuthRequired",
            Self::OnBeforeRedirect => "webRequest.onBeforeRedirect",
            Self::OnResponseStarted => "webRequest.onResponseStarted",
            Self::OnCompleted => "webRequest.onCompleted",
            Self::OnErrorOccurred => "webRequest.onErrorOccurred",
        }
    }
}

/// Filter passed when registering a `webRequest` listener (`webRequest.RequestFilter`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestFilter {
    pub urls: Vec<String>,
    #[serde(default)]
    pub types: Option<Vec<ResourceType>>,
    #[serde(default)]
    pub tab_id: Option<TabId>,
    #[serde(default)]
    pub window_id: Option<crate::id::WindowId>,
}

/// Request metadata provided to `webRequest` listeners and DNR evaluation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebRequestDetails {
    pub request_id: String,
    pub url: String,
    pub method: String,
    #[serde(default = "default_frame")]
    pub frame_id: FrameId,
    #[serde(default = "default_parent_frame")]
    pub parent_frame_id: FrameId,
    #[serde(default = "default_tab")]
    pub tab_id: TabId,
    #[serde(rename = "type")]
    pub resource_type: ResourceType,
    pub time_stamp: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initiator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_headers: Option<Vec<HttpHeader>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_headers: Option<Vec<HttpHeader>>,
}

fn default_frame() -> FrameId {
    FrameId::TOP_LEVEL
}
fn default_parent_frame() -> FrameId {
    FrameId(-1)
}
fn default_tab() -> TabId {
    TabId::NONE
}

/// Blocking response returned from a `webRequest` listener (`webRequest.BlockingResponse`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockingResponse {
    #[serde(default)]
    pub cancel: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_headers: Option<Vec<HttpHeader>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_headers: Option<Vec<HttpHeader>>,
}

/// Registration record sent to the browser engine's `WebRequestHost`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebRequestListenerSpec {
    pub listener_id: String,
    pub stage: WebRequestStage,
    pub filter: RequestFilter,
    #[serde(default)]
    pub extra_info_spec: Vec<String>,
}

impl RequestFilter {
    /// Returns true if `details` matches this listener's URL patterns, resource types, and tab filter.
    pub fn matches(&self, details: &WebRequestDetails) -> bool {
        if let Some(tid) = self.tab_id {
            if details.tab_id != tid {
                return false;
            }
        }
        if let Some(types) = &self.types {
            if !types.contains(&details.resource_type) {
                return false;
            }
        }
        if self.urls.is_empty() {
            return true;
        }
        self.urls.iter().any(|raw| {
            MatchPattern::parse(raw)
                .map(|p| p.matches_str(&details.url))
                .unwrap_or(false)
        })
    }
}

/// Merges multiple extensions' [`BlockingResponse`] decisions for a single network stage
/// following WebExtension conflict resolution precedence:
/// `cancel` > first `redirect_url` > header mutations (`request_headers` / `response_headers`).
pub fn merge_blocking_responses(responses: &[BlockingResponse]) -> BlockingResponse {
    let mut merged = BlockingResponse::default();
    for resp in responses {
        if resp.cancel {
            merged.cancel = true;
            merged.redirect_url = None;
            return merged;
        }
        if merged.redirect_url.is_none() {
            if let Some(url) = &resp.redirect_url {
                merged.redirect_url = Some(url.clone());
            }
        }
        if let Some(req_hdrs) = &resp.request_headers {
            merged.request_headers = Some(req_hdrs.clone());
        }
        if let Some(resp_hdrs) = &resp.response_headers {
            merged.response_headers = Some(resp_hdrs.clone());
        }
    }
    merged
}
