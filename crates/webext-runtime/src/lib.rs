//! Engine-agnostic WebExtension compatibility runtime, JSON/Value RPC dispatcher,
//! permission & context enforcement, event routing, DNR coordinator, and JS bridge shim.

pub mod bridge;
pub mod dispatcher;
pub mod events;
pub mod extension;
pub mod handlers;
pub mod js_bridge;
pub mod manager;
pub mod messaging;
pub mod network;
pub mod persist;
pub mod snapshot;

pub use bridge::{
    decode_base64, inject_script_tag_into_html, ExtensionNetworkBridge, ExtensionRpcBroker,
    PendingRpcRequest, RegisteredRealm, WEBEXT_BRIDGE_SCRIPT_PATH, WEBEXT_RPC_ENDPOINT_PATH,
};
pub use dispatcher::RpcDispatcher;
pub use events::EventRouter;
pub use extension::{ExtensionState, InstallOptions, LoadedExtension};
pub use js_bridge::{
    generate_js_bridge_shim, generate_js_bridge_shim_for_target, JsBridgeConfig,
};
pub use manager::{ExtensionManager, ResolvedAsset};
pub use messaging::{ActivePort, MessagingHub};
pub use network::{BeforeRequestDecision, HttpFetchOutcome, HttpNetworkPipeline, HttpRequest, HttpResponse};
pub use persist::{ExtensionRegistry, FileStorageHost};
pub use snapshot::{ExtensionSnapshot, RuntimeSnapshot};
