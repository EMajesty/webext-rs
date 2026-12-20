//! Real QuickJS (`rquickjs`) execution engine, isolated extension realms, non-blocking
//! cooperative async task scheduler, MV3/MV2 background lifecycle & auto-wake controller,
//! and executable JavaScript conformance tests for `webext-rs`.

pub mod realm;
pub mod runner;
pub mod scheduler;

pub use realm::{QuickJsRealm, RpcBridgeFn};
pub use runner::{QuickJsBrowserHost, QuickJsExtensionRunner};
pub use scheduler::{poll_future_once, LocalBoxFuture, LocalTaskQueue, LocalTaskSpawner};
