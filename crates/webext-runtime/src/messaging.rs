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

/// Manages long-lived `Port` connections across extension contexts and tabs.
#[derive(Debug, Default)]
pub struct MessagingHub {
    next_port_seq: AtomicU64,
    ports: HashMap<PortId, ActivePort>,
}

impl MessagingHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open_port(
        &mut self,
        name: String,
        source_extension: ExtensionId,
        source_context: ContextId,
        target_extension: ExtensionId,
        target_tab: Option<TabId>,
        sender: MessageSender,
    ) -> ActivePort {
        let seq = self.next_port_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let port_id = PortId::new(format!("port-{seq}"));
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
