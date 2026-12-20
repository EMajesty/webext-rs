//! WebKitGTK 6.0 / GTK4 reference browser engine integration for `webext-rs`.
//!
//! - [`bridge`]: WebKit `UserContentManager` isolated world shim, URI scheme router (`webext://`),
//!   and content-script injection planner (compiles and tests headlessly with zero C dependencies).
//! - [`host`]: Single-threaded (`?Send`, `Rc<RefCell<...>>`) [`WebKitBrowserHost`] implementing
//!   [`webext_host::BrowserHost`] backed by on-disk [`webext_runtime::FileStorageHost`].
//! - `gtk_app` (behind `--features gtk4-webkit6`): Full GTK4 + WebKitGTK 6.0 GUI window using
//!   `glib::MainContext::default().spawn_local` as [`webext_quickjs::LocalTaskSpawner`].

pub mod bridge;
#[cfg(feature = "gtk4-webkit6")]
pub mod gtk_app;
pub mod host;

pub use bridge::{
    build_webkit_injection_plans, generate_webkit_content_world_shim,
    handle_webkit_uri_scheme_request, webkit_isolated_world_name, WebKitLoadEvent,
    WebKitUserScriptPlan, WebKitViewCommand, WEBKIT_RPC_HANDLER_NAME,
};
pub use host::WebKitBrowserHost;
