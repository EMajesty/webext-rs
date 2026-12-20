use crate::action::ActionHost;
use crate::alarms::AlarmsHost;
use crate::bookmarks::BookmarksHost;
use crate::commands::CommandsHost;
use crate::cookies::CookiesHost;
use crate::downloads::DownloadsHost;
use crate::events::EventSink;
use crate::history::HistoryHost;
use crate::menus::MenusHost;
use crate::notifications::NotificationsHost;
use crate::offscreen::OffscreenHost;
use crate::permissions::PermissionsHost;
use crate::runtime::{ExtensionAssetLoader, RuntimeHost};
use crate::scripting::ScriptingHost;
use crate::side_panel::SidePanelHost;
use crate::storage::StorageHost;
use crate::tabs::TabsHost;
use crate::web_navigation::WebNavigationHost;
use crate::web_request::WebRequestHost;
use crate::windows::WindowsHost;

/// Root interface implemented by a browser engine integrating `webext-rs`.
///
/// Only [`BrowserHost::runtime`] and [`BrowserHost::event_sink`] are strictly required.
/// Every other WebExtension subsystem is opt-in and returns `None` by default, allowing
/// browser engines to adopt APIs incrementally while returning spec-compliant
/// `UnsupportedApi` errors for unimplemented namespaces.
pub trait BrowserHost: Send + Sync {
    /// Core runtime/platform integration (required).
    fn runtime(&self) -> &dyn RuntimeHost;

    /// Delivery sink for dispatching WebExtension events to JS contexts (required).
    fn event_sink(&self) -> &dyn EventSink;

    /// Optional package asset loader (used to read `_locales/*/messages.json`, static DNR rulesets, etc.).
    fn assets(&self) -> Option<&dyn ExtensionAssetLoader> {
        None
    }

    /// `tabs.*` browser subsystem.
    fn tabs(&self) -> Option<&dyn TabsHost> {
        None
    }

    /// `windows.*` browser subsystem.
    fn windows(&self) -> Option<&dyn WindowsHost> {
        None
    }

    /// `storage.*` persistent/session storage subsystem.
    fn storage(&self) -> Option<&dyn StorageHost> {
        None
    }

    /// Unified `action.*` / `browserAction.*` / `pageAction.*` toolbar subsystem.
    fn action(&self) -> Option<&dyn ActionHost> {
        None
    }

    /// Unified `menus.*` / `contextMenus.*` subsystem.
    fn menus(&self) -> Option<&dyn MenusHost> {
        None
    }

    /// `bookmarks.*` subsystem.
    fn bookmarks(&self) -> Option<&dyn BookmarksHost> {
        None
    }

    /// `history.*` subsystem.
    fn history(&self) -> Option<&dyn HistoryHost> {
        None
    }

    /// `scripting.*` and dynamic content script execution subsystem.
    fn scripting(&self) -> Option<&dyn ScriptingHost> {
        None
    }

    /// `webRequest.*` network interception registration subsystem.
    fn web_request(&self) -> Option<&dyn WebRequestHost> {
        None
    }

    /// `cookies.*` subsystem.
    fn cookies(&self) -> Option<&dyn CookiesHost> {
        None
    }

    /// `alarms.*` scheduling subsystem.
    fn alarms(&self) -> Option<&dyn AlarmsHost> {
        None
    }

    /// User consent / prompt interface for `permissions.request`.
    fn permissions(&self) -> Option<&dyn PermissionsHost> {
        None
    }

    /// `webNavigation.*` frame inspection subsystem.
    fn web_navigation(&self) -> Option<&dyn WebNavigationHost> {
        None
    }

    /// `commands.*` keyboard shortcut subsystem.
    fn commands(&self) -> Option<&dyn CommandsHost> {
        None
    }

    /// `notifications.*` system notification subsystem.
    fn notifications(&self) -> Option<&dyn NotificationsHost> {
        None
    }

    /// `downloads.*` download manager subsystem.
    fn downloads(&self) -> Option<&dyn DownloadsHost> {
        None
    }

    /// `sidePanel.*` MV3 side panel subsystem.
    fn side_panel(&self) -> Option<&dyn SidePanelHost> {
        None
    }

    /// `offscreen.*` MV3 offscreen document subsystem.
    fn offscreen(&self) -> Option<&dyn OffscreenHost> {
        None
    }
}
