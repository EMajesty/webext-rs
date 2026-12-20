//! Real QuickJS (`rquickjs`) execution engine, isolated extension realms, shared DOM
//! `MAIN` vs `ISOLATED` world support, non-blocking cooperative async task scheduler,
//! MV3/MV2 background lifecycle & auto-wake controller, and executable JavaScript
//! conformance tests for `webext-rs`.

pub mod dom;
pub mod realm;
pub mod runner;
pub mod scheduler;

pub use dom::{attach_shared_dom, DomDocument, DomNode, PageMainWorld, SharedDom};
pub use realm::{QuickJsRealm, RpcBridgeFn};
pub use runner::{QuickJsBrowserHost, QuickJsExtensionRunner};
pub use scheduler::{poll_future_once, LocalBoxFuture, LocalTaskQueue, LocalTaskSpawner};
