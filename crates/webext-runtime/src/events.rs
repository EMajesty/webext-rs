use serde_json::Value;
use std::collections::{HashMap, HashSet};
use webext_core::{ContextId, EventPacket, ExtensionId, WebExtResult};
use webext_host::EventSink;

/// Tracks optional per-context event listener subscriptions and routes events to [`EventSink`].
#[derive(Debug, Default)]
pub struct EventRouter {
    /// Map of `(extension_id, event_name) -> set of subscribed context IDs`.
    /// When empty for a given `(extension_id, event_name)`, events broadcast to the extension (`target_context: None`).
    subscriptions: HashMap<(ExtensionId, String), HashSet<ContextId>>,
}

impl EventRouter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&mut self, ext_id: ExtensionId, context_id: ContextId, event: String) {
        self.subscriptions
            .entry((ext_id, event))
            .or_default()
            .insert(context_id);
    }

    pub fn unsubscribe(&mut self, ext_id: &ExtensionId, context_id: &ContextId, event: &str) {
        let key = (ext_id.clone(), event.to_owned());
        if let Some(set) = self.subscriptions.get_mut(&key) {
            set.remove(context_id);
            if set.is_empty() {
                self.subscriptions.remove(&key);
            }
        }
    }

    pub fn remove_extension(&mut self, ext_id: &ExtensionId) {
        self.subscriptions.retain(|(e, _), _| e != ext_id);
    }

    pub fn remove_context(&mut self, ext_id: &ExtensionId, context_id: &ContextId) {
        self.subscriptions.retain(|(e, _), set| {
            if e == ext_id {
                set.remove(context_id);
                !set.is_empty()
            } else {
                true
            }
        });
    }

    /// Computes the [`EventPacket`]s to dispatch for a given `(extension_id, event, args)`.
    pub fn build_packets(
        &self,
        ext_id: &ExtensionId,
        event: &str,
        args: Vec<Value>,
    ) -> Vec<EventPacket> {
        let key = (ext_id.clone(), event.to_owned());
        match self.subscriptions.get(&key) {
            Some(contexts) if !contexts.is_empty() => contexts
                .iter()
                .map(|ctx| EventPacket::for_context(ext_id.clone(), ctx.clone(), event, args.clone()))
                .collect(),
            _ => vec![EventPacket::new(ext_id.clone(), event, args)],
        }
    }
}

pub async fn dispatch_packets(sink: &dyn EventSink, packets: Vec<EventPacket>) -> WebExtResult<()> {
    for pkt in packets {
        sink.dispatch_event(pkt).await?;
    }
    Ok(())
}
