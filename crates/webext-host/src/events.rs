use async_trait::async_trait;
use webext_core::{EventPacket, WebExtResult};

/// Sink implemented by the browser engine to deliver WebExtension events into JS realms.
///
/// The browser engine routes each [`EventPacket`] to the corresponding JS engine context(s)
/// (service worker, background page, popup, content scripts) where the JS bridge shim invokes
/// registered `browser.<ns>.<event>.addListener(...)` callbacks.
#[async_trait]
pub trait EventSink: Send + Sync {
    async fn dispatch_event(&self, event: EventPacket) -> WebExtResult<()>;
}
