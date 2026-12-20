use crate::match_pattern::{MatchPattern, MatchPatternSet};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeSet;
use std::fmt;
use url::Url;

/// Standard WebExtension API permissions (plus `Custom` for browser-specific or future permissions).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ApiPermission {
    ActiveTab,
    Alarms,
    Bookmarks,
    BrowsingData,
    ClipboardRead,
    ClipboardWrite,
    ContextMenus,
    Cookies,
    DeclarativeNetRequest,
    DeclarativeNetRequestFeedback,
    DeclarativeNetRequestWithHostAccess,
    Downloads,
    History,
    Identity,
    Idle,
    Management,
    Menus,
    NativeMessaging,
    Notifications,
    Offscreen,
    Privacy,
    Proxy,
    Scripting,
    Search,
    Sessions,
    SidePanel,
    Storage,
    TabGroups,
    Tabs,
    UnlimitedStorage,
    WebNavigation,
    WebRequest,
    WebRequestBlocking,
    Windows,
    Custom(String),
}

impl ApiPermission {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "activeTab" => Self::ActiveTab,
            "alarms" => Self::Alarms,
            "bookmarks" => Self::Bookmarks,
            "browsingData" => Self::BrowsingData,
            "clipboardRead" => Self::ClipboardRead,
            "clipboardWrite" => Self::ClipboardWrite,
            "contextMenus" => Self::ContextMenus,
            "cookies" => Self::Cookies,
            "declarativeNetRequest" => Self::DeclarativeNetRequest,
            "declarativeNetRequestFeedback" => Self::DeclarativeNetRequestFeedback,
            "declarativeNetRequestWithHostAccess" => Self::DeclarativeNetRequestWithHostAccess,
            "downloads" => Self::Downloads,
            "history" => Self::History,
            "identity" => Self::Identity,
            "idle" => Self::Idle,
            "management" => Self::Management,
            "menus" => Self::Menus,
            "nativeMessaging" => Self::NativeMessaging,
            "notifications" => Self::Notifications,
            "offscreen" => Self::Offscreen,
            "privacy" => Self::Privacy,
            "proxy" => Self::Proxy,
            "scripting" => Self::Scripting,
            "search" => Self::Search,
            "sessions" => Self::Sessions,
            "sidePanel" => Self::SidePanel,
            "storage" => Self::Storage,
            "tabGroups" => Self::TabGroups,
            "tabs" => Self::Tabs,
            "unlimitedStorage" => Self::UnlimitedStorage,
            "webNavigation" => Self::WebNavigation,
            "webRequest" => Self::WebRequest,
            "webRequestBlocking" => Self::WebRequestBlocking,
            "windows" => Self::Windows,
            other => Self::Custom(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::ActiveTab => "activeTab",
            Self::Alarms => "alarms",
            Self::Bookmarks => "bookmarks",
            Self::BrowsingData => "browsingData",
            Self::ClipboardRead => "clipboardRead",
            Self::ClipboardWrite => "clipboardWrite",
            Self::ContextMenus => "contextMenus",
            Self::Cookies => "cookies",
            Self::DeclarativeNetRequest => "declarativeNetRequest",
            Self::DeclarativeNetRequestFeedback => "declarativeNetRequestFeedback",
            Self::DeclarativeNetRequestWithHostAccess => "declarativeNetRequestWithHostAccess",
            Self::Downloads => "downloads",
            Self::History => "history",
            Self::Identity => "identity",
            Self::Idle => "idle",
            Self::Management => "management",
            Self::Menus => "menus",
            Self::NativeMessaging => "nativeMessaging",
            Self::Notifications => "notifications",
            Self::Offscreen => "offscreen",
            Self::Privacy => "privacy",
            Self::Proxy => "proxy",
            Self::Scripting => "scripting",
            Self::Search => "search",
            Self::Sessions => "sessions",
            Self::SidePanel => "sidePanel",
            Self::Storage => "storage",
            Self::TabGroups => "tabGroups",
            Self::Tabs => "tabs",
            Self::UnlimitedStorage => "unlimitedStorage",
            Self::WebNavigation => "webNavigation",
            Self::WebRequest => "webRequest",
            Self::WebRequestBlocking => "webRequestBlocking",
            Self::Windows => "windows",
            Self::Custom(s) => s.as_str(),
        }
    }
}

impl fmt::Display for ApiPermission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for ApiPermission {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ApiPermission {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Ok(Self::parse(&s))
    }
}

/// Set of API permissions and host origin patterns (matching `permissions.Permissions`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionSet {
    #[serde(default)]
    pub permissions: BTreeSet<ApiPermission>,
    #[serde(default)]
    pub origins: MatchPatternSet,
}

impl PermissionSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.permissions.is_empty() && self.origins.is_empty()
    }

    pub fn has_api(&self, perm: &ApiPermission) -> bool {
        // Treat `menus` and `contextMenus` as mutually compatible aliases.
        match perm {
            ApiPermission::Menus | ApiPermission::ContextMenus => {
                self.permissions.contains(&ApiPermission::Menus)
                    || self.permissions.contains(&ApiPermission::ContextMenus)
            }
            _ => self.permissions.contains(perm),
        }
    }

    pub fn has_host_url(&self, url: &Url) -> bool {
        self.origins.matches_url(url)
    }

    pub fn has_host_str(&self, url: &str) -> bool {
        self.origins.matches_str(url)
    }

    pub fn contains_subset(&self, subset: &Self) -> bool {
        subset.permissions.iter().all(|p| self.has_api(p))
            && subset
                .origins
                .iter()
                .all(|origin| self.origins.contains(origin) || self.origins.contains(&MatchPattern::AllUrls))
    }
}

/// Runtime permission state for an installed extension, separating required (manifest)
/// permissions from optional permissions that can be dynamically granted or revoked.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PermissionState {
    pub required: PermissionSet,
    pub optional_declared: PermissionSet,
    pub optional_granted: PermissionSet,
}

impl PermissionState {
    pub fn new(required: PermissionSet, optional_declared: PermissionSet) -> Self {
        Self {
            required,
            optional_declared,
            optional_granted: PermissionSet::new(),
        }
    }

    /// Returns the union of required and currently granted optional permissions.
    pub fn effective(&self) -> PermissionSet {
        let mut combined = self.required.clone();
        combined
            .permissions
            .extend(self.optional_granted.permissions.iter().cloned());
        combined.origins.extend(&self.optional_granted.origins);
        combined
    }

    pub fn has_api(&self, perm: &ApiPermission) -> bool {
        self.required.has_api(perm) || self.optional_granted.has_api(perm)
    }

    pub fn has_host_url(&self, url: &Url) -> bool {
        self.required.has_host_url(url) || self.optional_granted.has_host_url(url)
    }

    pub fn has_host_str(&self, url: &str) -> bool {
        self.required.has_host_str(url) || self.optional_granted.has_host_str(url)
    }

    /// Checks whether a requested permission set is declared as optional (or already required).
    pub fn is_requestable(&self, req: &PermissionSet) -> bool {
        let apis_ok = req
            .permissions
            .iter()
            .all(|p| self.required.has_api(p) || self.optional_declared.has_api(p));
        let origins_ok = req.origins.iter().all(|o| {
            self.required.origins.contains(o)
                || self.optional_declared.origins.contains(o)
                || self.optional_declared.origins.contains(&MatchPattern::AllUrls)
        });
        apis_ok && origins_ok
    }

    /// Grants optional permissions and returns the newly added subset.
    pub fn grant_optional(&mut self, req: &PermissionSet) -> PermissionSet {
        let mut added = PermissionSet::new();
        for p in &req.permissions {
            if !self.has_api(p) {
                self.optional_granted.permissions.insert(p.clone());
                added.permissions.insert(p.clone());
            }
        }
        for o in req.origins.iter() {
            if !self.required.origins.contains(o) && !self.optional_granted.origins.contains(o) {
                self.optional_granted.origins.insert(o.clone());
                added.origins.insert(o.clone());
            }
        }
        added
    }

    /// Revokes granted optional permissions (required manifest permissions cannot be removed).
    pub fn revoke_optional(&mut self, req: &PermissionSet) -> PermissionSet {
        let mut removed = PermissionSet::new();
        for p in &req.permissions {
            if self.optional_granted.permissions.remove(p) {
                removed.permissions.insert(p.clone());
            }
        }
        for o in req.origins.iter() {
            if self.optional_granted.origins.remove(o) {
                removed.origins.insert(o.clone());
            }
        }
        removed
    }
}
