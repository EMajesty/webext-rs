//! Engine-agnostic WebExtension compatibility runtime, JSON/Value RPC dispatcher,
//! permission & context enforcement, event routing, DNR coordinator, and JS bridge shim.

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

pub use dispatcher::RpcDispatcher;
pub use events::EventRouter;
pub use extension::{ExtensionState, InstallOptions, LoadedExtension};
pub use js_bridge::{generate_js_bridge_shim, JsBridgeConfig};
pub use manager::{ExtensionManager, ResolvedAsset};
pub use messaging::{ActivePort, MessagingHub};
pub use network::{BeforeRequestDecision, HttpFetchOutcome, HttpNetworkPipeline, HttpRequest, HttpResponse};
pub use persist::{ExtensionRegistry, FileStorageHost};
pub use snapshot::{ExtensionSnapshot, RuntimeSnapshot};
