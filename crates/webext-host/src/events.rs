use async_trait::async_trait;
use serde_json::Value;
use webext_core::{EventPacket, WebExtResult};

/// Sink implemented by the browser engine to deliver WebExtension events into JS realms.
///
/// The browser engine routes each [`EventPacket`] to the corresponding JS engine context(s)
/// (service worker, background page, popup, content scripts) where the JS bridge shim invokes
/// registered `browser.<ns>.<event>.addListener(...)` callbacks.
#[async_trait(?Send)]
pub trait EventSink {
    async fn dispatch_event(&self, event: EventPacket) -> WebExtResult<()>;

    /// Dispatches an event and collects an optional JSON return value from the target JS realm
    /// (used for `webRequest` blocking listeners and synchronous event return values).
    async fn dispatch_event_with_reply(&self, event: EventPacket) -> WebExtResult<Option<Value>> {
        self.dispatch_event(event).await?;
        Ok(None)
    }
}
