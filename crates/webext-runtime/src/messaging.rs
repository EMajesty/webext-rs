use futures_channel::oneshot;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use webext_core::api::runtime::{MessageSender, PortInfo};
use webext_core::{ContextId, ExtensionId, PortId, TabId, WebExtError, WebExtResult};

/// Active long-lived messaging channel (`runtime.connect` / `tabs.connect`).
#[derive(Debug, Clone)]
pub struct ActivePort {
    pub info: PortInfo,
    pub source_extension: ExtensionId,
    pub source_context: ContextId,
    pub target_extension: ExtensionId,
    pub target_tab: Option<TabId>,
}

/// Manages long-lived `Port` connections and async request-response message correlation
/// (`runtime.sendMessage` / `tabs.sendMessage` <-> `sendResponse`).
#[derive(Debug, Default)]
pub struct MessagingHub {
    next_port_seq: AtomicU64,
    next_msg_seq: AtomicU64,
    ports: HashMap<PortId, ActivePort>,
    pending_replies: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
}

impl MessagingHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a pending async message awaiting a receiver's `runtime.messageResponse`.
    pub fn register_pending_message(&mut self) -> (u64, oneshot::Receiver<Result<Value, String>>) {
        let msg_id = self.next_msg_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.pending_replies.insert(msg_id, tx);
        (msg_id, rx)
    }

    /// Completes a pending `runtime.sendMessage` / `tabs.sendMessage` call with a reply or error.
    pub fn resolve_pending_message(
        &mut self,
        message_id: u64,
        result: Result<Value, String>,
    ) -> bool {
        if let Some(tx) = self.pending_replies.remove(&message_id) {
            let _ = tx.send(result);
            true
        } else {
            false
        }
    }

    /// Cancels a pending message (e.g. if dispatch failed before reaching a listener).
    pub fn cancel_pending_message(&mut self, message_id: u64) {
        self.pending_replies.remove(&message_id);
    }

    pub fn open_port(
        &mut self,
        requested_id: Option<PortId>,
        name: String,
        source_extension: ExtensionId,
        source_context: ContextId,
        target_extension: ExtensionId,
        target_tab: Option<TabId>,
        sender: MessageSender,
    ) -> ActivePort {
        let port_id = requested_id.unwrap_or_else(|| {
            let seq = self.next_port_seq.fetch_add(1, Ordering::Relaxed) + 1;
            PortId::new(format!("port-{seq}"))
        });
        let port = ActivePort {
            info: PortInfo {
                port_id: port_id.clone(),
                name,
                sender: Some(sender),
            },
            source_extension,
            source_context,
            target_extension,
            target_tab,
        };
        self.ports.insert(port_id, port.clone());
        port
    }

    /// Removes all ports opened by `context_id` and returns them so peers can be notified.
    pub fn remove_context(&mut self, context_id: &ContextId) -> Vec<ActivePort> {
        let mut closed = Vec::new();
        self.ports.retain(|_, p| {
            if &p.source_context == context_id {
                closed.push(p.clone());
                false
            } else {
                true
            }
        });
        closed
    }

    pub fn get_port(&self, port_id: &PortId) -> WebExtResult<&ActivePort> {
        self.ports
            .get(port_id)
            .ok_or_else(|| WebExtError::NotFound(format!("port '{}'", port_id)))
    }

    pub fn close_port(&mut self, port_id: &PortId) -> Option<ActivePort> {
        self.ports.remove(port_id)
    }

    pub fn remove_extension(&mut self, ext_id: &ExtensionId) {
        self.ports
            .retain(|_, p| &p.source_extension != ext_id && &p.target_extension != ext_id);
    }
}

/// Payload delivered over `runtime.onPortMessage`.
pub fn port_message_payload(port_id: &PortId, message: Value) -> Vec<Value> {
    vec![serde_json::json!({ "portId": port_id, "message": message })]
}
