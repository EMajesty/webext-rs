//! Real QuickJS (`rquickjs`) execution engine, isolated extension realms, MV3/MV2
//! background lifecycle & auto-wake controller, and executable JavaScript conformance tests
//! for `webext-rs`.

pub mod realm;
pub mod runner;

pub use realm::{block_on_reentrant, QuickJsRealm, RpcBridgeFn};
pub use runner::{QuickJsBrowserHost, QuickJsExtensionRunner};
