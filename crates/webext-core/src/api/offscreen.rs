use serde::{Deserialize, Serialize};

/// Reason for creating an MV3 offscreen document (`offscreen.Reason`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OffscreenReason {
    Testing,
    AudioPlayback,
    IframeScripting,
    DomScraping,
    Blobs,
    DomParser,
    UserMedia,
    DisplayMedia,
    WebRtc,
    Clipboard,
    LocalStorage,
    Workers,
    BatteryStatus,
    MatchMedia,
    Geolocation,
}

/// Parameters passed to `offscreen.createDocument(parameters)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateOffscreenDocumentParams {
    pub url: String,
    pub reasons: Vec<OffscreenReason>,
    pub justification: String,
}
