//! Browser-engine host trait interfaces for `webext-rs`.
//!
//! A browser engine integrates WebExtension compatibility by implementing [`BrowserHost`]
//! (with required [`RuntimeHost`] and [`EventSink`] plus whichever optional subsystem traits
//! the browser supports). All traits are executor-agnostic `async` traits using `async-trait`.

pub mod action;
pub mod alarms;
pub mod bookmarks;
pub mod browser;
pub mod cookies;
pub mod events;
pub mod history;
pub mod menus;
pub mod permissions;
pub mod runtime;
pub mod scripting;
pub mod storage;
pub mod tabs;
pub mod web_request;
pub mod windows;

pub use action::ActionHost;
pub use alarms::AlarmsHost;
pub use bookmarks::BookmarksHost;
pub use browser::BrowserHost;
pub use cookies::CookiesHost;
pub use events::EventSink;
pub use history::HistoryHost;
pub use menus::MenusHost;
pub use permissions::PermissionsHost;
pub use runtime::{ExtensionAssetLoader, RuntimeHost};
pub use scripting::ScriptingHost;
pub use storage::StorageHost;
pub use tabs::TabsHost;
pub use web_request::WebRequestHost;
pub use windows::WindowsHost;
