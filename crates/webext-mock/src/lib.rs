//! In-memory reference browser engine implementation (`MockBrowser`) implementing
//! `webext_host::BrowserHost` and every WebExtension subsystem trait.

pub mod browser;

pub use browser::{ExecutedScriptRecord, InjectedCssRecord, MockBrowser};
