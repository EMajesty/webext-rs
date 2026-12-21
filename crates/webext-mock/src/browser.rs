use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::RwLock;
use url::Url;
use webext_core::api::action::{
    ActionTabDetails, ColorValue, SetBadgeColorDetails, SetBadgeTextDetails, SetIconDetails,
    SetPopupDetails, SetTitleDetails,
};
use webext_core::api::alarms::{Alarm, AlarmCreateInfo};
use webext_core::api::bookmarks::{
    BookmarkNodeType, BookmarkSearchQuery, BookmarkTreeNode, CreateBookmarkDetails,
    MoveBookmarkDestination, UpdateBookmarkDetails,
};
use webext_core::api::commands::CommandInfo;
use webext_core::api::cookies::{
    Cookie, CookieDetails, CookieFilter, SameSiteStatus, SetCookieDetails,
};
use webext_core::api::downloads::{DownloadItem, DownloadOptions, DownloadQuery, DownloadState};
use webext_core::api::history::{
    AddHistoryUrlDetails, HistoryDeleteRange, HistoryItem, HistorySearchQuery, TransitionType,
    VisitItem,
};
use webext_core::api::menus::{CreateMenuProperties, UpdateMenuProperties};
use webext_core::api::notifications::NotificationOptions;
use webext_core::api::offscreen::CreateOffscreenDocumentParams;
use webext_core::api::runtime::BrowserInfo;
use webext_core::api::scripting::{
    ContentScriptFilter, CssInjection, InjectionResult, RegisteredContentScript, ScriptInjection,
};
use webext_core::api::side_panel::{OpenSidePanelOptions, SidePanelBehavior, SidePanelOptions};
use webext_core::api::storage::{StorageAreaName, StorageChange, StorageKeys};
use webext_core::api::tabs::{
    CaptureVisibleTabOptions, CreateTabProperties, MoveTabProperties, MutedInfo,
    ReloadTabProperties, Tab, TabQueryInfo, TabStatus, TabUrlQuery, UpdateTabProperties,
};
use webext_core::api::web_navigation::FrameDetails;
use webext_core::api::web_request::WebRequestListenerSpec;
use webext_core::api::windows::{
    CreateWindowData, UpdateWindowInfo, Window, WindowGetInfo, WindowState, WindowType,
    WindowUrlSpec,
};
use webext_core::{
    BookmarkId, CookieStoreId, EventPacket, ExtensionId, FrameId, MatchPattern, MenuItemId,
    PermissionSet, TabId, WebExtError, WebExtResult, WindowId,
};
use webext_host::{
    ActionHost, AlarmsHost, BookmarksHost, BrowserHost, CommandsHost, CookiesHost, DownloadsHost,
    EventSink, ExtensionAssetLoader, HistoryHost, MenusHost, NotificationsHost, OffscreenHost,
    PermissionsHost, RuntimeHost, ScriptingHost, SidePanelHost, StorageHost, TabsHost,
    WebNavigationHost, WebRequestHost, WindowsHost,
};

#[derive(Debug, Default, Clone)]
struct ActionState {
    title: String,
    popup: String,
    badge_text: String,
    badge_color: Option<ColorValue>,
    enabled: bool,
}

#[derive(Debug, Clone)]
pub struct ExecutedScriptRecord {
    pub extension_id: ExtensionId,
    pub injection: ScriptInjection,
}

#[derive(Debug, Clone)]
pub struct InjectedCssRecord {
    pub extension_id: ExtensionId,
    pub injection: CssInjection,
}

/// Complete in-memory reference implementation of [`BrowserHost`] and all 14 subsystem traits.
///
/// Useful both as a blueprint for real browser engines implementing `webext-host` and as a
/// deterministic testing harness for WebExtension integration tests.
pub struct MockBrowser {
    ui_locale: RwLock<String>,
    clock_ms: AtomicU64,
    next_window_id: AtomicI64,
    next_tab_id: AtomicI64,
    next_menu_id: AtomicI64,
    next_bookmark_id: AtomicU64,
    next_history_id: AtomicU64,
    next_notification_id: AtomicU64,
    next_download_id: AtomicI64,
    auto_approve_permissions: AtomicBool,

    // Recorded outputs for assertions
    pub dispatched_events: RwLock<Vec<EventPacket>>,
    pub opened_options_pages: RwLock<Vec<(ExtensionId, String, bool)>>,
    pub executed_scripts: RwLock<Vec<ExecutedScriptRecord>>,
    pub injected_css: RwLock<Vec<InjectedCssRecord>>,
    pub opened_side_panels: RwLock<Vec<(ExtensionId, OpenSidePanelOptions)>>,

    // In-memory browser state
    assets: RwLock<HashMap<(ExtensionId, String), String>>,
    windows: RwLock<HashMap<WindowId, Window>>,
    tabs: RwLock<HashMap<TabId, Tab>>,
    frames: RwLock<HashMap<TabId, Vec<FrameDetails>>>,
    storage: RwLock<HashMap<(ExtensionId, StorageAreaName), HashMap<String, Value>>>,
    actions: RwLock<HashMap<(ExtensionId, Option<TabId>), ActionState>>,
    menus: RwLock<HashMap<(ExtensionId, MenuItemId), CreateMenuProperties>>,
    bookmarks: RwLock<HashMap<BookmarkId, BookmarkTreeNode>>,
    history: RwLock<HashMap<String, (HistoryItem, Vec<VisitItem>)>>,
    registered_scripts: RwLock<HashMap<ExtensionId, Vec<RegisteredContentScript>>>,
    web_request_listeners: RwLock<HashMap<(ExtensionId, String), WebRequestListenerSpec>>,
    cookies: RwLock<Vec<Cookie>>,
    alarms: RwLock<HashMap<(ExtensionId, String), Alarm>>,
    commands: RwLock<HashMap<ExtensionId, Vec<CommandInfo>>>,
    notifications: RwLock<HashMap<(ExtensionId, String), NotificationOptions>>,
    downloads: RwLock<HashMap<i64, DownloadItem>>,
    side_panel_options: RwLock<HashMap<(ExtensionId, Option<TabId>), SidePanelOptions>>,
    side_panel_behaviors: RwLock<HashMap<ExtensionId, SidePanelBehavior>>,
    offscreen_docs: RwLock<HashMap<ExtensionId, CreateOffscreenDocumentParams>>,
}

impl Default for MockBrowser {
    fn default() -> Self {
        Self::new()
    }
}

impl MockBrowser {
    pub fn new() -> Self {
        let mut windows = HashMap::new();
        let default_win = Window {
            id: WindowId(1),
            focused: true,
            top: Some(0),
            left: Some(0),
            width: Some(1280),
            height: Some(800),
            tabs: None,
            incognito: false,
            window_type: WindowType::Normal,
            state: WindowState::Normal,
            always_on_top: false,
            title: Some("MockBrowser".into()),
        };
        windows.insert(WindowId(1), default_win);

        // Seed standard root bookmark folder ("0" -> "1" Bookmarks Bar)
        let mut bookmarks = HashMap::new();
        bookmarks.insert(
            BookmarkId("0".into()),
            BookmarkTreeNode {
                id: BookmarkId("0".into()),
                parent_id: None,
                index: Some(0),
                url: None,
                title: String::new(),
                date_added: Some(0),
                date_group_modified: Some(0),
                node_type: Some(BookmarkNodeType::Folder),
                children: None,
            },
        );
        bookmarks.insert(
            BookmarkId("1".into()),
            BookmarkTreeNode {
                id: BookmarkId("1".into()),
                parent_id: Some(BookmarkId("0".into())),
                index: Some(0),
                url: None,
                title: "Bookmarks Bar".into(),
                date_added: Some(0),
                date_group_modified: Some(0),
                node_type: Some(BookmarkNodeType::Folder),
                children: None,
            },
        );

        Self {
            ui_locale: RwLock::new("en-US".into()),
            clock_ms: AtomicU64::new(1_700_000_000_000),
            next_window_id: AtomicI64::new(2),
            next_tab_id: AtomicI64::new(1),
            next_menu_id: AtomicI64::new(1),
            next_bookmark_id: AtomicU64::new(2),
            next_history_id: AtomicU64::new(1),
            next_notification_id: AtomicU64::new(1),
            next_download_id: AtomicI64::new(1),
            auto_approve_permissions: AtomicBool::new(true),
            dispatched_events: RwLock::new(Vec::new()),
            opened_options_pages: RwLock::new(Vec::new()),
            executed_scripts: RwLock::new(Vec::new()),
            injected_css: RwLock::new(Vec::new()),
            opened_side_panels: RwLock::new(Vec::new()),
            assets: RwLock::new(HashMap::new()),
            windows: RwLock::new(windows),
            tabs: RwLock::new(HashMap::new()),
            frames: RwLock::new(HashMap::new()),
            storage: RwLock::new(HashMap::new()),
            actions: RwLock::new(HashMap::new()),
            menus: RwLock::new(HashMap::new()),
            bookmarks: RwLock::new(bookmarks),
            history: RwLock::new(HashMap::new()),
            registered_scripts: RwLock::new(HashMap::new()),
            web_request_listeners: RwLock::new(HashMap::new()),
            cookies: RwLock::new(Vec::new()),
            alarms: RwLock::new(HashMap::new()),
            commands: RwLock::new(HashMap::new()),
            notifications: RwLock::new(HashMap::new()),
            downloads: RwLock::new(HashMap::new()),
            side_panel_options: RwLock::new(HashMap::new()),
            side_panel_behaviors: RwLock::new(HashMap::new()),
            offscreen_docs: RwLock::new(HashMap::new()),
        }
    }

    pub fn set_tab_frames(&self, tab_id: TabId, frames: Vec<FrameDetails>) {
        self.frames.write().unwrap().insert(tab_id, frames);
    }

    pub fn set_commands(&self, ext_id: impl Into<ExtensionId>, cmds: Vec<CommandInfo>) {
        self.commands.write().unwrap().insert(ext_id.into(), cmds);
    }

    pub fn set_ui_locale(&self, locale: impl Into<String>) {
        *self.ui_locale.write().unwrap() = locale.into();
    }

    pub fn set_auto_approve_permissions(&self, approve: bool) {
        self.auto_approve_permissions.store(approve, Ordering::Relaxed);
    }

    pub fn add_extension_asset(
        &self,
        ext_id: impl Into<ExtensionId>,
        rel_path: impl Into<String>,
        contents: impl Into<String>,
    ) {
        self.assets
            .write()
            .unwrap()
            .insert((ext_id.into(), rel_path.into()), contents.into());
    }

    pub fn seed_managed_storage(
        &self,
        ext_id: impl Into<ExtensionId>,
        items: HashMap<String, Value>,
    ) {
        self.storage
            .write()
            .unwrap()
            .insert((ext_id.into(), StorageAreaName::Managed), items);
    }

    pub fn take_events(&self) -> Vec<EventPacket> {
        std::mem::take(&mut *self.dispatched_events.write().unwrap())
    }

    pub fn web_request_listener_count(&self) -> usize {
        self.web_request_listeners.read().unwrap().len()
    }

    fn populate_window(&self, mut win: Window, populate: bool) -> Window {
        if populate {
            let mut win_tabs: Vec<Tab> = self
                .tabs
                .read()
                .unwrap()
                .values()
                .filter(|t| t.window_id == win.id)
                .cloned()
                .collect();
            win_tabs.sort_by_key(|t| t.index);
            win.tabs = Some(win_tabs);
        }
        win
    }

    fn build_bookmark_subtree(&self, id: &BookmarkId) -> WebExtResult<BookmarkTreeNode> {
        let map = self.bookmarks.read().unwrap();
        let mut node = map
            .get(id)
            .cloned()
            .ok_or_else(|| WebExtError::NotFound(format!("bookmark '{}'", id.0)))?;
        let mut children: Vec<BookmarkTreeNode> = map
            .values()
            .filter(|n| n.parent_id.as_ref() == Some(id))
            .cloned()
            .collect();
        children.sort_by_key(|n| n.index.unwrap_or(0));
        drop(map);
        if node.node_type == Some(BookmarkNodeType::Folder) {
            let mut built = Vec::with_capacity(children.len());
            for child in children {
                built.push(self.build_bookmark_subtree(&child.id)?);
            }
            node.children = Some(built);
        }
        Ok(node)
    }
}

impl BrowserHost for MockBrowser {
    fn runtime(&self) -> &dyn RuntimeHost {
        self
    }

    fn event_sink(&self) -> &dyn EventSink {
        self
    }

    fn assets(&self) -> Option<&dyn ExtensionAssetLoader> {
        Some(self)
    }

    fn tabs(&self) -> Option<&dyn TabsHost> {
        Some(self)
    }

    fn windows(&self) -> Option<&dyn WindowsHost> {
        Some(self)
    }

    fn storage(&self) -> Option<&dyn StorageHost> {
        Some(self)
    }

    fn action(&self) -> Option<&dyn ActionHost> {
        Some(self)
    }

    fn menus(&self) -> Option<&dyn MenusHost> {
        Some(self)
    }

    fn bookmarks(&self) -> Option<&dyn BookmarksHost> {
        Some(self)
    }

    fn history(&self) -> Option<&dyn HistoryHost> {
        Some(self)
    }

    fn scripting(&self) -> Option<&dyn ScriptingHost> {
        Some(self)
    }

    fn web_request(&self) -> Option<&dyn WebRequestHost> {
        Some(self)
    }

    fn cookies(&self) -> Option<&dyn CookiesHost> {
        Some(self)
    }

    fn alarms(&self) -> Option<&dyn AlarmsHost> {
        Some(self)
    }

    fn permissions(&self) -> Option<&dyn PermissionsHost> {
        Some(self)
    }

    fn web_navigation(&self) -> Option<&dyn WebNavigationHost> {
        Some(self)
    }

    fn commands(&self) -> Option<&dyn CommandsHost> {
        Some(self)
    }

    fn notifications(&self) -> Option<&dyn NotificationsHost> {
        Some(self)
    }

    fn downloads(&self) -> Option<&dyn DownloadsHost> {
        Some(self)
    }

    fn side_panel(&self) -> Option<&dyn SidePanelHost> {
        Some(self)
    }

    fn offscreen(&self) -> Option<&dyn OffscreenHost> {
        Some(self)
    }
}

#[async_trait(?Send)]
impl RuntimeHost for MockBrowser {
    fn ui_locale(&self) -> String {
        self.ui_locale.read().unwrap().clone()
    }

    async fn browser_info(&self) -> WebExtResult<BrowserInfo> {
        Ok(BrowserInfo {
            name: "MockBrowser".into(),
            vendor: "webext-rs".into(),
            version: "0.1.0".into(),
            build_id: "20261220".into(),
        })
    }

    async fn open_options_page(
        &self,
        extension_id: &ExtensionId,
        options_url: &str,
        open_in_tab: bool,
    ) -> WebExtResult<()> {
        self.opened_options_pages.write().unwrap().push((
            extension_id.clone(),
            options_url.to_owned(),
            open_in_tab,
        ));
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        self.clock_ms.load(Ordering::Relaxed)
    }
}

#[async_trait(?Send)]
impl ExtensionAssetLoader for MockBrowser {
    async fn read_text(&self, extension_id: &ExtensionId, rel_path: &str) -> WebExtResult<String> {
        self.assets
            .read()
            .unwrap()
            .get(&(extension_id.clone(), rel_path.to_owned()))
            .cloned()
            .ok_or_else(|| WebExtError::NotFound(format!("asset '{rel_path}'")))
    }
}

#[async_trait(?Send)]
impl EventSink for MockBrowser {
    async fn dispatch_event(&self, event: EventPacket) -> WebExtResult<()> {
        self.dispatched_events.write().unwrap().push(event);
        Ok(())
    }
}

#[async_trait(?Send)]
impl TabsHost for MockBrowser {
    async fn get(&self, tab_id: TabId) -> WebExtResult<Tab> {
        self.tabs
            .read()
            .unwrap()
            .get(&tab_id)
            .cloned()
            .ok_or_else(|| WebExtError::NotFound(format!("tab {tab_id}")))
    }

    async fn query(&self, query: TabQueryInfo) -> WebExtResult<Vec<Tab>> {
        let tabs = self.tabs.read().unwrap();
        let url_patterns: Option<Vec<MatchPattern>> = match &query.url {
            Some(TabUrlQuery::Single(s)) => Some(vec![MatchPattern::parse(s)?]),
            Some(TabUrlQuery::Multiple(list)) => {
                let mut pats = Vec::with_capacity(list.len());
                for item in list {
                    pats.push(MatchPattern::parse(item)?);
                }
                Some(pats)
            }
            None => None,
        };

        let mut results: Vec<Tab> = tabs
            .values()
            .filter(|t| {
                if let Some(a) = query.active {
                    if t.active != a {
                        return false;
                    }
                }
                if let Some(p) = query.pinned {
                    if t.pinned != p {
                        return false;
                    }
                }
                if let Some(d) = query.discarded {
                    if t.discarded != d {
                        return false;
                    }
                }
                if let Some(w) = query.window_id {
                    if t.window_id != w {
                        return false;
                    }
                }
                if let Some(s) = query.status {
                    if t.status != Some(s) {
                        return false;
                    }
                }
                if let Some(title) = &query.title {
                    if t.title.as_deref() != Some(title.as_str()) {
                        return false;
                    }
                }
                if let Some(pats) = &url_patterns {
                    let Some(u) = t.url.as_deref() else {
                        return false;
                    };
                    if !pats.iter().any(|p| p.matches_str(u)) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();
        results.sort_by_key(|t| (t.window_id, t.index));
        Ok(results)
    }

    async fn create(&self, props: CreateTabProperties) -> WebExtResult<Tab> {
        let win_id = props.window_id.unwrap_or(WindowId(1));
        if !self.windows.read().unwrap().contains_key(&win_id) {
            return Err(WebExtError::NotFound(format!("window {win_id}")));
        }
        let id = TabId(self.next_tab_id.fetch_add(1, Ordering::Relaxed));
        let active = props.active.unwrap_or(true);
        let mut tabs = self.tabs.write().unwrap();
        if active {
            for t in tabs.values_mut().filter(|t| t.window_id == win_id) {
                t.active = false;
            }
        }
        let index = props.index.unwrap_or_else(|| {
            tabs.values().filter(|t| t.window_id == win_id).count()
        });
        let url = props.url.unwrap_or_else(|| "about:blank".into());
        let tab = Tab {
            id,
            index,
            window_id: win_id,
            opener_tab_id: props.opener_tab_id,
            highlighted: active,
            active,
            pinned: props.pinned.unwrap_or(false),
            audible: false,
            discarded: false,
            incognito: false,
            muted_info: Some(MutedInfo::default()),
            title: Some(url.clone()),
            url: Some(url),
            pending_url: None,
            fav_icon_url: None,
            status: Some(TabStatus::Complete),
            width: Some(1280),
            height: Some(720),
        };
        tabs.insert(id, tab.clone());
        Ok(tab)
    }

    async fn update(&self, tab_id: TabId, props: UpdateTabProperties) -> WebExtResult<Tab> {
        let mut tabs = self.tabs.write().unwrap();
        let win_id = tabs
            .get(&tab_id)
            .ok_or_else(|| WebExtError::NotFound(format!("tab {tab_id}")))?
            .window_id;
        if props.active == Some(true) {
            for t in tabs.values_mut().filter(|t| t.window_id == win_id) {
                t.active = false;
            }
        }
        let tab = tabs.get_mut(&tab_id).unwrap();
        if let Some(u) = props.url {
            tab.url = Some(u.clone());
            tab.title = Some(u);
        }
        if let Some(a) = props.active {
            tab.active = a;
        }
        if let Some(h) = props.highlighted {
            tab.highlighted = h;
        }
        if let Some(p) = props.pinned {
            tab.pinned = p;
        }
        if let Some(m) = props.muted {
            tab.muted_info = Some(MutedInfo {
                muted: m,
                reason: Some("extension".into()),
                extension_id: None,
            });
        }
        Ok(tab.clone())
    }

    async fn remove(&self, tab_ids: Vec<TabId>) -> WebExtResult<()> {
        let mut tabs = self.tabs.write().unwrap();
        for id in tab_ids {
            if tabs.remove(&id).is_none() {
                return Err(WebExtError::NotFound(format!("tab {id}")));
            }
        }
        Ok(())
    }

    async fn reload(&self, tab_id: TabId, _props: ReloadTabProperties) -> WebExtResult<()> {
        if !self.tabs.read().unwrap().contains_key(&tab_id) {
            return Err(WebExtError::NotFound(format!("tab {tab_id}")));
        }
        Ok(())
    }

    async fn duplicate(&self, tab_id: TabId) -> WebExtResult<Tab> {
        let existing = TabsHost::get(self, tab_id).await?;
        TabsHost::create(
            self,
            CreateTabProperties {
                window_id: Some(existing.window_id),
                index: Some(existing.index + 1),
                url: existing.url,
                active: Some(true),
                pinned: Some(existing.pinned),
                opener_tab_id: Some(tab_id),
            },
        )
        .await
    }

    async fn discard(&self, tab_id: Option<TabId>) -> WebExtResult<Option<Tab>> {
        let mut tabs = self.tabs.write().unwrap();
        let target_id = match tab_id {
            Some(id) => id,
            None => match tabs.values().find(|t| !t.active && !t.discarded).map(|t| t.id) {
                Some(id) => id,
                None => return Ok(None),
            },
        };
        let tab = tabs
            .get_mut(&target_id)
            .ok_or_else(|| WebExtError::NotFound(format!("tab {target_id}")))?;
        tab.discarded = true;
        tab.status = Some(TabStatus::Unloaded);
        Ok(Some(tab.clone()))
    }

    async fn move_tabs(
        &self,
        tab_ids: Vec<TabId>,
        props: MoveTabProperties,
    ) -> WebExtResult<Vec<Tab>> {
        let mut tabs = self.tabs.write().unwrap();
        let mut moved = Vec::with_capacity(tab_ids.len());
        let base_idx = props.index.max(0) as usize;
        for (offset, id) in tab_ids.into_iter().enumerate() {
            let tab = tabs
                .get_mut(&id)
                .ok_or_else(|| WebExtError::NotFound(format!("tab {id}")))?;
            if let Some(win_id) = props.window_id {
                tab.window_id = win_id;
            }
            tab.index = base_idx + offset;
            moved.push(tab.clone());
        }
        Ok(moved)
    }

    async fn capture_visible_tab(
        &self,
        _window_id: Option<WindowId>,
        options: CaptureVisibleTabOptions,
    ) -> WebExtResult<String> {
        let mime = match options.format.as_deref() {
            Some("jpeg") => "image/jpeg",
            _ => "image/png",
        };
        Ok(format!("data:{mime};base64,iVBORw0KGgo="))
    }
}

#[async_trait(?Send)]
impl WindowsHost for MockBrowser {
    async fn get(&self, window_id: WindowId, info: WindowGetInfo) -> WebExtResult<Window> {
        let win = self
            .windows
            .read()
            .unwrap()
            .get(&window_id)
            .cloned()
            .ok_or_else(|| WebExtError::NotFound(format!("window {window_id}")))?;
        Ok(self.populate_window(win, info.populate))
    }

    async fn get_current(&self, info: WindowGetInfo) -> WebExtResult<Window> {
        self.get_last_focused(info).await
    }

    async fn get_last_focused(&self, info: WindowGetInfo) -> WebExtResult<Window> {
        let win = {
            let map = self.windows.read().unwrap();
            map.values()
                .find(|w| w.focused)
                .or_else(|| map.values().next())
                .cloned()
                .ok_or_else(|| WebExtError::NotFound("no browser windows".into()))?
        };
        Ok(self.populate_window(win, info.populate))
    }

    async fn get_all(&self, info: WindowGetInfo) -> WebExtResult<Vec<Window>> {
        let wins: Vec<Window> = self
            .windows
            .read()
            .unwrap()
            .values()
            .filter(|w| {
                info.window_types
                    .as_ref()
                    .is_none_or(|types| types.contains(&w.window_type))
            })
            .cloned()
            .collect();
        Ok(wins
            .into_iter()
            .map(|w| self.populate_window(w, info.populate))
            .collect())
    }

    async fn create(&self, data: CreateWindowData) -> WebExtResult<Window> {
        let id = WindowId(self.next_window_id.fetch_add(1, Ordering::Relaxed));
        let focused = data.focused.unwrap_or(true);
        let win = Window {
            id,
            focused,
            top: data.top,
            left: data.left,
            width: data.width.or(Some(1024)),
            height: data.height.or(Some(768)),
            tabs: None,
            incognito: data.incognito.unwrap_or(false),
            window_type: data.window_type.unwrap_or_default(),
            state: data.state.unwrap_or_default(),
            always_on_top: false,
            title: Some("MockBrowser".into()),
        };
        {
            let mut map = self.windows.write().unwrap();
            if focused {
                for w in map.values_mut() {
                    w.focused = false;
                }
            }
            map.insert(id, win.clone());
        }
        let urls = match data.url {
            Some(WindowUrlSpec::Single(u)) => vec![u],
            Some(WindowUrlSpec::Multiple(list)) => list,
            None => vec!["about:blank".into()],
        };
        for u in urls {
            TabsHost::create(
                self,
                CreateTabProperties {
                    window_id: Some(id),
                    url: Some(u),
                    ..Default::default()
                },
            )
            .await?;
        }
        Ok(self.populate_window(win, true))
    }

    async fn update(&self, window_id: WindowId, info: UpdateWindowInfo) -> WebExtResult<Window> {
        let mut map = self.windows.write().unwrap();
        if info.focused == Some(true) {
            for w in map.values_mut() {
                w.focused = false;
            }
        }
        let win = map
            .get_mut(&window_id)
            .ok_or_else(|| WebExtError::NotFound(format!("window {window_id}")))?;
        if let Some(l) = info.left {
            win.left = Some(l);
        }
        if let Some(t) = info.top {
            win.top = Some(t);
        }
        if let Some(w) = info.width {
            win.width = Some(w);
        }
        if let Some(h) = info.height {
            win.height = Some(h);
        }
        if let Some(f) = info.focused {
            win.focused = f;
        }
        if let Some(s) = info.state {
            win.state = s;
        }
        Ok(win.clone())
    }

    async fn remove(&self, window_id: WindowId) -> WebExtResult<()> {
        if self.windows.write().unwrap().remove(&window_id).is_none() {
            return Err(WebExtError::NotFound(format!("window {window_id}")));
        }
        self.tabs
            .write()
            .unwrap()
            .retain(|_, t| t.window_id != window_id);
        Ok(())
    }
}

#[async_trait(?Send)]
impl StorageHost for MockBrowser {
    async fn get(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        keys: StorageKeys,
    ) -> WebExtResult<HashMap<String, Value>> {
        let store = self.storage.read().unwrap();
        let area_map = store.get(&(extension_id.clone(), area));
        let mut out = HashMap::new();
        match keys {
            StorageKeys::All => {
                if let Some(m) = area_map {
                    out = m.clone();
                }
            }
            StorageKeys::Single(k) => {
                if let Some(v) = area_map.and_then(|m| m.get(&k)) {
                    out.insert(k, v.clone());
                }
            }
            StorageKeys::List(list) => {
                for k in list {
                    if let Some(v) = area_map.and_then(|m| m.get(&k)) {
                        out.insert(k, v.clone());
                    }
                }
            }
            StorageKeys::Defaults(defaults) => {
                for (k, def) in defaults {
                    let val = area_map
                        .and_then(|m| m.get(&k))
                        .cloned()
                        .unwrap_or(def);
                    out.insert(k, val);
                }
            }
        }
        Ok(out)
    }

    async fn set(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        items: HashMap<String, Value>,
    ) -> WebExtResult<HashMap<String, StorageChange>> {
        let mut store = self.storage.write().unwrap();
        let area_map = store.entry((extension_id.clone(), area)).or_default();
        let mut changes = HashMap::new();
        for (k, new_val) in items {
            let old_val = area_map.insert(k.clone(), new_val.clone());
            if old_val.as_ref() != Some(&new_val) {
                changes.insert(
                    k,
                    StorageChange {
                        old_value: old_val,
                        new_value: Some(new_val),
                    },
                );
            }
        }
        Ok(changes)
    }

    async fn remove(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        keys: Vec<String>,
    ) -> WebExtResult<HashMap<String, StorageChange>> {
        let mut store = self.storage.write().unwrap();
        let mut changes = HashMap::new();
        if let Some(area_map) = store.get_mut(&(extension_id.clone(), area)) {
            for k in keys {
                if let Some(old) = area_map.remove(&k) {
                    changes.insert(
                        k,
                        StorageChange {
                            old_value: Some(old),
                            new_value: None,
                        },
                    );
                }
            }
        }
        Ok(changes)
    }

    async fn clear(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
    ) -> WebExtResult<HashMap<String, StorageChange>> {
        let mut store = self.storage.write().unwrap();
        let mut changes = HashMap::new();
        if let Some(area_map) = store.remove(&(extension_id.clone(), area)) {
            for (k, old) in area_map {
                changes.insert(
                    k,
                    StorageChange {
                        old_value: Some(old),
                        new_value: None,
                    },
                );
            }
        }
        Ok(changes)
    }

    async fn get_bytes_in_use(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        keys: Option<Vec<String>>,
    ) -> WebExtResult<usize> {
        let store = self.storage.read().unwrap();
        let Some(area_map) = store.get(&(extension_id.clone(), area)) else {
            return Ok(0);
        };
        let total = match keys {
            None => area_map
                .iter()
                .map(|(k, v)| k.len() + serde_json::to_string(v).map(|s| s.len()).unwrap_or(0))
                .sum(),
            Some(list) => list
                .iter()
                .filter_map(|k| area_map.get(k).map(|v| (k, v)))
                .map(|(k, v)| k.len() + serde_json::to_string(v).map(|s| s.len()).unwrap_or(0))
                .sum(),
        };
        Ok(total)
    }
}

#[async_trait(?Send)]
impl ActionHost for MockBrowser {
    async fn set_title(
        &self,
        extension_id: &ExtensionId,
        details: SetTitleDetails,
    ) -> WebExtResult<()> {
        let mut map = self.actions.write().unwrap();
        let entry = map
            .entry((extension_id.clone(), details.tab_id))
            .or_insert_with(|| ActionState {
                enabled: true,
                ..Default::default()
            });
        entry.title = details.title;
        Ok(())
    }

    async fn get_title(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<String> {
        let map = self.actions.read().unwrap();
        let val = map
            .get(&(extension_id.clone(), details.tab_id))
            .or_else(|| map.get(&(extension_id.clone(), None)))
            .map(|s| s.title.clone())
            .unwrap_or_default();
        Ok(val)
    }

    async fn set_popup(
        &self,
        extension_id: &ExtensionId,
        details: SetPopupDetails,
    ) -> WebExtResult<()> {
        let mut map = self.actions.write().unwrap();
        let entry = map
            .entry((extension_id.clone(), details.tab_id))
            .or_insert_with(|| ActionState {
                enabled: true,
                ..Default::default()
            });
        entry.popup = details.popup;
        Ok(())
    }

    async fn get_popup(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<String> {
        let map = self.actions.read().unwrap();
        let val = map
            .get(&(extension_id.clone(), details.tab_id))
            .or_else(|| map.get(&(extension_id.clone(), None)))
            .map(|s| s.popup.clone())
            .unwrap_or_default();
        Ok(val)
    }

    async fn set_badge_text(
        &self,
        extension_id: &ExtensionId,
        details: SetBadgeTextDetails,
    ) -> WebExtResult<()> {
        let mut map = self.actions.write().unwrap();
        let entry = map
            .entry((extension_id.clone(), details.tab_id))
            .or_insert_with(|| ActionState {
                enabled: true,
                ..Default::default()
            });
        entry.badge_text = details.text.unwrap_or_default();
        Ok(())
    }

    async fn get_badge_text(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<String> {
        let map = self.actions.read().unwrap();
        let val = map
            .get(&(extension_id.clone(), details.tab_id))
            .or_else(|| map.get(&(extension_id.clone(), None)))
            .map(|s| s.badge_text.clone())
            .unwrap_or_default();
        Ok(val)
    }

    async fn set_badge_background_color(
        &self,
        extension_id: &ExtensionId,
        details: SetBadgeColorDetails,
    ) -> WebExtResult<()> {
        let mut map = self.actions.write().unwrap();
        let entry = map
            .entry((extension_id.clone(), details.tab_id))
            .or_insert_with(|| ActionState {
                enabled: true,
                ..Default::default()
            });
        entry.badge_color = Some(details.color);
        Ok(())
    }

    async fn get_badge_background_color(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<ColorValue> {
        let map = self.actions.read().unwrap();
        let val = map
            .get(&(extension_id.clone(), details.tab_id))
            .or_else(|| map.get(&(extension_id.clone(), None)))
            .and_then(|s| s.badge_color.clone())
            .unwrap_or(ColorValue::Rgba([0, 0, 0, 0]));
        Ok(val)
    }

    async fn set_icon(
        &self,
        _extension_id: &ExtensionId,
        _details: SetIconDetails,
    ) -> WebExtResult<()> {
        Ok(())
    }

    async fn enable(&self, extension_id: &ExtensionId, tab_id: Option<TabId>) -> WebExtResult<()> {
        let mut map = self.actions.write().unwrap();
        map.entry((extension_id.clone(), tab_id))
            .or_default()
            .enabled = true;
        Ok(())
    }

    async fn disable(&self, extension_id: &ExtensionId, tab_id: Option<TabId>) -> WebExtResult<()> {
        let mut map = self.actions.write().unwrap();
        map.entry((extension_id.clone(), tab_id))
            .or_default()
            .enabled = false;
        Ok(())
    }

    async fn is_enabled(
        &self,
        extension_id: &ExtensionId,
        tab_id: Option<TabId>,
    ) -> WebExtResult<bool> {
        let map = self.actions.read().unwrap();
        Ok(map
            .get(&(extension_id.clone(), tab_id))
            .or_else(|| map.get(&(extension_id.clone(), None)))
            .map(|s| s.enabled)
            .unwrap_or(true))
    }
}

#[async_trait(?Send)]
impl MenusHost for MockBrowser {
    async fn create(
        &self,
        extension_id: &ExtensionId,
        props: CreateMenuProperties,
    ) -> WebExtResult<MenuItemId> {
        let id = props.id.clone().unwrap_or_else(|| {
            MenuItemId::Integer(self.next_menu_id.fetch_add(1, Ordering::Relaxed))
        });
        self.menus
            .write()
            .unwrap()
            .insert((extension_id.clone(), id.clone()), props);
        Ok(id)
    }

    async fn update(
        &self,
        extension_id: &ExtensionId,
        id: MenuItemId,
        props: UpdateMenuProperties,
    ) -> WebExtResult<()> {
        let mut map = self.menus.write().unwrap();
        let entry = map
            .get_mut(&(extension_id.clone(), id.clone()))
            .ok_or_else(|| WebExtError::NotFound(format!("menu item '{id}'")))?;
        if let Some(t) = props.title {
            entry.title = Some(t);
        }
        if let Some(c) = props.checked {
            entry.checked = Some(c);
        }
        if let Some(e) = props.enabled {
            entry.enabled = e;
        }
        if let Some(v) = props.visible {
            entry.visible = v;
        }
        Ok(())
    }

    async fn remove(&self, extension_id: &ExtensionId, id: MenuItemId) -> WebExtResult<()> {
        self.menus
            .write()
            .unwrap()
            .remove(&(extension_id.clone(), id.clone()))
            .ok_or_else(|| WebExtError::NotFound(format!("menu item '{id}'")))?;
        Ok(())
    }

    async fn remove_all(&self, extension_id: &ExtensionId) -> WebExtResult<()> {
        self.menus
            .write()
            .unwrap()
            .retain(|(ext, _), _| ext != extension_id);
        Ok(())
    }
}

#[async_trait(?Send)]
impl BookmarksHost for MockBrowser {
    async fn get(&self, ids: Vec<BookmarkId>) -> WebExtResult<Vec<BookmarkTreeNode>> {
        let map = self.bookmarks.read().unwrap();
        let mut out = Vec::new();
        for id in ids {
            let node = map
                .get(&id)
                .cloned()
                .ok_or_else(|| WebExtError::NotFound(format!("bookmark '{}'", id.0)))?;
            out.push(node);
        }
        Ok(out)
    }

    async fn get_children(&self, id: &BookmarkId) -> WebExtResult<Vec<BookmarkTreeNode>> {
        let map = self.bookmarks.read().unwrap();
        let mut out: Vec<_> = map
            .values()
            .filter(|n| n.parent_id.as_ref() == Some(id))
            .cloned()
            .collect();
        out.sort_by_key(|n| n.index.unwrap_or(0));
        Ok(out)
    }

    async fn get_tree(&self) -> WebExtResult<Vec<BookmarkTreeNode>> {
        Ok(vec![self.build_bookmark_subtree(&BookmarkId("0".into()))?])
    }

    async fn get_sub_tree(&self, id: &BookmarkId) -> WebExtResult<Vec<BookmarkTreeNode>> {
        Ok(vec![self.build_bookmark_subtree(id)?])
    }

    async fn search(&self, query: BookmarkSearchQuery) -> WebExtResult<Vec<BookmarkTreeNode>> {
        let map = self.bookmarks.read().unwrap();
        let results = map
            .values()
            .filter(|n| match &query {
                BookmarkSearchQuery::Text(q) => {
                    let ql = q.to_ascii_lowercase();
                    n.title.to_ascii_lowercase().contains(&ql)
                        || n.url
                            .as_deref()
                            .is_some_and(|u| u.to_ascii_lowercase().contains(&ql))
                }
                BookmarkSearchQuery::Filter { query, url, title } => {
                    let q_ok = query.as_deref().is_none_or(|q| {
                        let ql = q.to_ascii_lowercase();
                        n.title.to_ascii_lowercase().contains(&ql)
                            || n.url
                                .as_deref()
                                .is_some_and(|u| u.to_ascii_lowercase().contains(&ql))
                    });
                    let u_ok = url.as_deref().is_none_or(|u| n.url.as_deref() == Some(u));
                    let t_ok = title.as_deref().is_none_or(|t| n.title == t);
                    q_ok && u_ok && t_ok
                }
            })
            .cloned()
            .collect();
        Ok(results)
    }

    async fn create(&self, details: CreateBookmarkDetails) -> WebExtResult<BookmarkTreeNode> {
        let parent_id = details.parent_id.unwrap_or_else(|| BookmarkId("1".into()));
        let mut map = self.bookmarks.write().unwrap();
        if !map.contains_key(&parent_id) {
            return Err(WebExtError::NotFound(format!(
                "parent bookmark '{}'",
                parent_id.0
            )));
        }
        let id = BookmarkId(
            self.next_bookmark_id
                .fetch_add(1, Ordering::Relaxed)
                .to_string(),
        );
        let sibling_count = map
            .values()
            .filter(|n| n.parent_id.as_ref() == Some(&parent_id))
            .count();
        let node_type = details.node_type.unwrap_or_else(|| {
            if details.url.is_some() {
                BookmarkNodeType::Bookmark
            } else {
                BookmarkNodeType::Folder
            }
        });
        let node = BookmarkTreeNode {
            id: id.clone(),
            parent_id: Some(parent_id),
            index: Some(details.index.unwrap_or(sibling_count)),
            url: details.url,
            title: details.title.unwrap_or_default(),
            date_added: Some(self.now_ms()),
            date_group_modified: None,
            node_type: Some(node_type),
            children: None,
        };
        map.insert(id, node.clone());
        Ok(node)
    }

    async fn update(
        &self,
        id: &BookmarkId,
        changes: UpdateBookmarkDetails,
    ) -> WebExtResult<BookmarkTreeNode> {
        let mut map = self.bookmarks.write().unwrap();
        let node = map
            .get_mut(id)
            .ok_or_else(|| WebExtError::NotFound(format!("bookmark '{}'", id.0)))?;
        if let Some(t) = changes.title {
            node.title = t;
        }
        if let Some(u) = changes.url {
            node.url = Some(u);
        }
        Ok(node.clone())
    }

    async fn move_bookmark(
        &self,
        id: &BookmarkId,
        destination: MoveBookmarkDestination,
    ) -> WebExtResult<BookmarkTreeNode> {
        let mut map = self.bookmarks.write().unwrap();
        let node = map
            .get_mut(id)
            .ok_or_else(|| WebExtError::NotFound(format!("bookmark '{}'", id.0)))?;
        if let Some(p) = destination.parent_id {
            node.parent_id = Some(p);
        }
        if let Some(i) = destination.index {
            node.index = Some(i);
        }
        Ok(node.clone())
    }

    async fn remove(&self, id: &BookmarkId) -> WebExtResult<()> {
        let mut map = self.bookmarks.write().unwrap();
        if map.values().any(|n| n.parent_id.as_ref() == Some(id)) {
            return Err(WebExtError::invalid_args(
                "bookmarks.remove",
                "cannot remove non-empty folder; use removeTree",
            ));
        }
        map.remove(id)
            .ok_or_else(|| WebExtError::NotFound(format!("bookmark '{}'", id.0)))?;
        Ok(())
    }

    async fn remove_tree(&self, id: &BookmarkId) -> WebExtResult<()> {
        let mut map = self.bookmarks.write().unwrap();
        let mut to_remove = vec![id.clone()];
        let mut idx = 0;
        while idx < to_remove.len() {
            let curr = to_remove[idx].clone();
            for n in map.values() {
                if n.parent_id.as_ref() == Some(&curr) {
                    to_remove.push(n.id.clone());
                }
            }
            idx += 1;
        }
        for rem in to_remove {
            map.remove(&rem);
        }
        Ok(())
    }
}

#[async_trait(?Send)]
impl HistoryHost for MockBrowser {
    async fn search(&self, query: HistorySearchQuery) -> WebExtResult<Vec<HistoryItem>> {
        let map = self.history.read().unwrap();
        let ql = query.text.to_ascii_lowercase();
        let mut items: Vec<HistoryItem> = map
            .values()
            .map(|(item, _)| item)
            .filter(|item| {
                let text_ok = ql.is_empty()
                    || item
                        .url
                        .as_deref()
                        .is_some_and(|u| u.to_ascii_lowercase().contains(&ql))
                    || item
                        .title
                        .as_deref()
                        .is_some_and(|t| t.to_ascii_lowercase().contains(&ql));
                let start_ok = query
                    .start_time
                    .is_none_or(|st| item.last_visit_time.unwrap_or(0) >= st);
                let end_ok = query
                    .end_time
                    .is_none_or(|et| item.last_visit_time.unwrap_or(0) <= et);
                text_ok && start_ok && end_ok
            })
            .cloned()
            .collect();
        items.sort_by(|a, b| b.last_visit_time.cmp(&a.last_visit_time));
        if let Some(max) = query.max_results {
            items.truncate(max);
        }
        Ok(items)
    }

    async fn get_visits(&self, url: &str) -> WebExtResult<Vec<VisitItem>> {
        Ok(self
            .history
            .read()
            .unwrap()
            .get(url)
            .map(|(_, visits)| visits.clone())
            .unwrap_or_default())
    }

    async fn add_url(&self, details: AddHistoryUrlDetails) -> WebExtResult<()> {
        let now = details.visit_time.unwrap_or_else(|| self.now_ms());
        let mut map = self.history.write().unwrap();
        let seq = self.next_history_id.fetch_add(1, Ordering::Relaxed);
        let entry = map.entry(details.url.clone()).or_insert_with(|| {
            (
                HistoryItem {
                    id: seq.to_string(),
                    url: Some(details.url.clone()),
                    title: details.title.clone(),
                    last_visit_time: Some(now),
                    visit_count: 0,
                    typed_count: 0,
                },
                Vec::new(),
            )
        });
        entry.0.visit_count += 1;
        entry.0.last_visit_time = Some(now);
        if let Some(t) = details.title {
            entry.0.title = Some(t);
        }
        entry.1.push(VisitItem {
            id: entry.0.id.clone(),
            visit_id: format!("v-{seq}"),
            visit_time: Some(now),
            referring_visit_id: String::new(),
            transition: details.transition.unwrap_or(TransitionType::Link),
        });
        Ok(())
    }

    async fn delete_url(&self, url: &str) -> WebExtResult<()> {
        self.history.write().unwrap().remove(url);
        Ok(())
    }

    async fn delete_range(&self, range: HistoryDeleteRange) -> WebExtResult<()> {
        self.history.write().unwrap().retain(|_, (item, _)| {
            let t = item.last_visit_time.unwrap_or(0);
            t < range.start_time || t > range.end_time
        });
        Ok(())
    }

    async fn delete_all(&self) -> WebExtResult<()> {
        self.history.write().unwrap().clear();
        Ok(())
    }
}

#[async_trait(?Send)]
impl ScriptingHost for MockBrowser {
    async fn execute_script(
        &self,
        extension_id: &ExtensionId,
        injection: ScriptInjection,
    ) -> WebExtResult<Vec<InjectionResult>> {
        self.executed_scripts
            .write()
            .unwrap()
            .push(ExecutedScriptRecord {
                extension_id: extension_id.clone(),
                injection: injection.clone(),
            });
        Ok(vec![InjectionResult {
            frame_id: FrameId::TOP_LEVEL,
            document_id: Some("doc-1".into()),
            result: json!({
                "injected": true,
                "files": injection.files,
                "code": injection.code,
                "func": injection.func,
            }),
            error: None,
        }])
    }

    async fn insert_css(
        &self,
        extension_id: &ExtensionId,
        injection: CssInjection,
    ) -> WebExtResult<()> {
        self.injected_css.write().unwrap().push(InjectedCssRecord {
            extension_id: extension_id.clone(),
            injection,
        });
        Ok(())
    }

    async fn remove_css(
        &self,
        extension_id: &ExtensionId,
        injection: CssInjection,
    ) -> WebExtResult<()> {
        self.injected_css.write().unwrap().retain(|r| {
            !(&r.extension_id == extension_id
                && r.injection.target.tab_id == injection.target.tab_id
                && r.injection.css == injection.css
                && r.injection.files == injection.files)
        });
        Ok(())
    }

    async fn register_content_scripts(
        &self,
        extension_id: &ExtensionId,
        scripts: Vec<RegisteredContentScript>,
    ) -> WebExtResult<()> {
        let mut map = self.registered_scripts.write().unwrap();
        let list = map.entry(extension_id.clone()).or_default();
        for s in scripts {
            if list.iter().any(|existing| existing.id == s.id) {
                return Err(WebExtError::invalid_args(
                    "scripting.registerContentScripts",
                    format!("duplicate content script id '{}'", s.id),
                ));
            }
            list.push(s);
        }
        Ok(())
    }

    async fn update_content_scripts(
        &self,
        extension_id: &ExtensionId,
        scripts: Vec<RegisteredContentScript>,
    ) -> WebExtResult<()> {
        let mut map = self.registered_scripts.write().unwrap();
        let list = map.entry(extension_id.clone()).or_default();
        for s in scripts {
            let slot = list
                .iter_mut()
                .find(|existing| existing.id == s.id)
                .ok_or_else(|| WebExtError::NotFound(format!("content script '{}'", s.id)))?;
            *slot = s;
        }
        Ok(())
    }

    async fn unregister_content_scripts(
        &self,
        extension_id: &ExtensionId,
        filter: ContentScriptFilter,
    ) -> WebExtResult<()> {
        let mut map = self.registered_scripts.write().unwrap();
        if let Some(list) = map.get_mut(extension_id) {
            match filter.ids {
                Some(ids) => list.retain(|s| !ids.contains(&s.id)),
                None => list.clear(),
            }
        }
        Ok(())
    }

    async fn get_registered_content_scripts(
        &self,
        extension_id: &ExtensionId,
        filter: ContentScriptFilter,
    ) -> WebExtResult<Vec<RegisteredContentScript>> {
        let map = self.registered_scripts.read().unwrap();
        let Some(list) = map.get(extension_id) else {
            return Ok(Vec::new());
        };
        Ok(match filter.ids {
            Some(ids) => list
                .iter()
                .filter(|s| ids.contains(&s.id))
                .cloned()
                .collect(),
            None => list.clone(),
        })
    }
}

#[async_trait(?Send)]
impl WebRequestHost for MockBrowser {
    async fn add_listener(
        &self,
        extension_id: &ExtensionId,
        spec: WebRequestListenerSpec,
    ) -> WebExtResult<()> {
        self.web_request_listeners
            .write()
            .unwrap()
            .insert((extension_id.clone(), spec.listener_id.clone()), spec);
        Ok(())
    }

    async fn remove_listener(
        &self,
        extension_id: &ExtensionId,
        listener_id: &str,
    ) -> WebExtResult<()> {
        self.web_request_listeners
            .write()
            .unwrap()
            .remove(&(extension_id.clone(), listener_id.to_owned()));
        Ok(())
    }
}

#[async_trait(?Send)]
impl CookiesHost for MockBrowser {
    async fn get(&self, details: CookieDetails) -> WebExtResult<Option<Cookie>> {
        let parsed = Url::parse(&details.url)
            .map_err(|e| WebExtError::invalid_args("cookies.get", e.to_string()))?;
        let host = parsed.host_str().unwrap_or("");
        let store_id = details.store_id.unwrap_or_default();
        Ok(self
            .cookies
            .read()
            .unwrap()
            .iter()
            .find(|c| {
                c.name == details.name
                    && c.store_id == store_id
                    && domain_matches_cookie(host, &c.domain)
                    && parsed.path().starts_with(&c.path)
            })
            .cloned())
    }

    async fn get_all(&self, filter: CookieFilter) -> WebExtResult<Vec<Cookie>> {
        let parsed_url = match filter.url.as_deref() {
            Some(u) => Some(
                Url::parse(u)
                    .map_err(|e| WebExtError::invalid_args("cookies.getAll", e.to_string()))?,
            ),
            None => None,
        };
        Ok(self
            .cookies
            .read()
            .unwrap()
            .iter()
            .filter(|c| {
                if let Some(name) = &filter.name {
                    if &c.name != name {
                        return false;
                    }
                }
                if let Some(dom) = &filter.domain {
                    if !domain_matches_cookie(dom, &c.domain) {
                        return false;
                    }
                }
                if let Some(path) = &filter.path {
                    if &c.path != path {
                        return false;
                    }
                }
                if let Some(sec) = filter.secure {
                    if c.secure != sec {
                        return false;
                    }
                }
                if let Some(u) = &parsed_url {
                    let host = u.host_str().unwrap_or("");
                    if !domain_matches_cookie(host, &c.domain) || !u.path().starts_with(&c.path) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect())
    }

    async fn set(&self, details: SetCookieDetails) -> WebExtResult<Cookie> {
        let parsed = Url::parse(&details.url)
            .map_err(|e| WebExtError::invalid_args("cookies.set", e.to_string()))?;
        let host = parsed
            .host_str()
            .ok_or_else(|| WebExtError::invalid_args("cookies.set", "URL missing host"))?;
        let domain = details.domain.unwrap_or_else(|| host.to_owned());
        let path = details.path.unwrap_or_else(|| "/".to_owned());
        let store_id = details.store_id.unwrap_or_else(CookieStoreId::default);
        let cookie = Cookie {
            name: details.name.unwrap_or_default(),
            value: details.value.unwrap_or_default(),
            host_only: !domain.starts_with('.'),
            domain,
            path,
            secure: details.secure.unwrap_or(parsed.scheme() == "https"),
            http_only: details.http_only.unwrap_or(false),
            same_site: details.same_site.unwrap_or(SameSiteStatus::Unspecified),
            session: details.expiration_date.is_none(),
            expiration_date: details.expiration_date,
            store_id,
        };
        let mut list = self.cookies.write().unwrap();
        list.retain(|c| {
            !(c.name == cookie.name
                && c.domain == cookie.domain
                && c.path == cookie.path
                && c.store_id == cookie.store_id)
        });
        list.push(cookie.clone());
        Ok(cookie)
    }

    async fn remove(&self, details: CookieDetails) -> WebExtResult<Option<CookieDetails>> {
        let parsed = Url::parse(&details.url)
            .map_err(|e| WebExtError::invalid_args("cookies.remove", e.to_string()))?;
        let host = parsed.host_str().unwrap_or("");
        let store_id = details.store_id.clone().unwrap_or_default();
        let mut list = self.cookies.write().unwrap();
        let before = list.len();
        list.retain(|c| {
            !(c.name == details.name
                && c.store_id == store_id
                && domain_matches_cookie(host, &c.domain))
        });
        if list.len() < before {
            Ok(Some(details))
        } else {
            Ok(None)
        }
    }
}

fn domain_matches_cookie(host: &str, cookie_domain: &str) -> bool {
    let h = host.to_ascii_lowercase();
    let d = cookie_domain.trim_start_matches('.').to_ascii_lowercase();
    h == d || (h.len() > d.len() && h.ends_with(&d) && h.as_bytes()[h.len() - d.len() - 1] == b'.')
}

#[async_trait(?Send)]
impl AlarmsHost for MockBrowser {
    async fn create(
        &self,
        extension_id: &ExtensionId,
        name: String,
        info: AlarmCreateInfo,
    ) -> WebExtResult<Alarm> {
        let now = self.now_ms() as f64;
        let scheduled_time = info
            .when
            .or_else(|| info.delay_in_minutes.map(|m| now + m * 60_000.0))
            .or_else(|| info.period_in_minutes.map(|m| now + m * 60_000.0))
            .unwrap_or(now);
        let alarm = Alarm {
            name: name.clone(),
            scheduled_time,
            period_in_minutes: info.period_in_minutes,
        };
        self.alarms
            .write()
            .unwrap()
            .insert((extension_id.clone(), name), alarm.clone());
        Ok(alarm)
    }

    async fn get(&self, extension_id: &ExtensionId, name: &str) -> WebExtResult<Option<Alarm>> {
        Ok(self
            .alarms
            .read()
            .unwrap()
            .get(&(extension_id.clone(), name.to_owned()))
            .cloned())
    }

    async fn get_all(&self, extension_id: &ExtensionId) -> WebExtResult<Vec<Alarm>> {
        Ok(self
            .alarms
            .read()
            .unwrap()
            .iter()
            .filter(|((ext, _), _)| ext == extension_id)
            .map(|(_, a)| a.clone())
            .collect())
    }

    async fn clear(&self, extension_id: &ExtensionId, name: &str) -> WebExtResult<bool> {
        Ok(self
            .alarms
            .write()
            .unwrap()
            .remove(&(extension_id.clone(), name.to_owned()))
            .is_some())
    }

    async fn clear_all(&self, extension_id: &ExtensionId) -> WebExtResult<bool> {
        let mut map = self.alarms.write().unwrap();
        let before = map.len();
        map.retain(|(ext, _), _| ext != extension_id);
        Ok(map.len() < before)
    }
}

#[async_trait(?Send)]
impl PermissionsHost for MockBrowser {
    async fn prompt_optional_permissions(
        &self,
        _extension_id: &ExtensionId,
        _extension_name: &str,
        _requested: &PermissionSet,
    ) -> WebExtResult<bool> {
        Ok(self.auto_approve_permissions.load(Ordering::Relaxed))
    }
}

#[async_trait(?Send)]
impl WebNavigationHost for MockBrowser {
    async fn get_frame(&self, tab_id: TabId, frame_id: FrameId) -> WebExtResult<Option<FrameDetails>> {
        let all = self.get_all_frames(tab_id).await?;
        Ok(all.into_iter().find(|f| f.frame_id == frame_id))
    }

    async fn get_all_frames(&self, tab_id: TabId) -> WebExtResult<Vec<FrameDetails>> {
        if let Some(frames) = self.frames.read().unwrap().get(&tab_id) {
            return Ok(frames.clone());
        }
        let tab = TabsHost::get(self, tab_id).await?;
        Ok(vec![FrameDetails {
            frame_id: FrameId::TOP_LEVEL,
            parent_frame_id: FrameId(-1),
            url: tab.url.unwrap_or_else(|| "about:blank".into()),
            error_occurred: false,
            document_id: Some(format!("doc-{}", tab_id.0)),
        }])
    }
}

#[async_trait(?Send)]
impl CommandsHost for MockBrowser {
    async fn get_all(&self, extension_id: &ExtensionId) -> WebExtResult<Vec<CommandInfo>> {
        Ok(self
            .commands
            .read()
            .unwrap()
            .get(extension_id)
            .cloned()
            .unwrap_or_default())
    }
}

#[async_trait(?Send)]
impl NotificationsHost for MockBrowser {
    async fn create(
        &self,
        extension_id: &ExtensionId,
        notification_id: Option<String>,
        options: NotificationOptions,
    ) -> WebExtResult<String> {
        let id = notification_id.unwrap_or_else(|| {
            format!(
                "notif-{}",
                self.next_notification_id.fetch_add(1, Ordering::Relaxed)
            )
        });
        self.notifications
            .write()
            .unwrap()
            .insert((extension_id.clone(), id.clone()), options);
        Ok(id)
    }

    async fn update(
        &self,
        extension_id: &ExtensionId,
        notification_id: &str,
        options: NotificationOptions,
    ) -> WebExtResult<bool> {
        let mut map = self.notifications.write().unwrap();
        let key = (extension_id.clone(), notification_id.to_owned());
        if map.contains_key(&key) {
            map.insert(key, options);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn clear(
        &self,
        extension_id: &ExtensionId,
        notification_id: &str,
    ) -> WebExtResult<bool> {
        Ok(self
            .notifications
            .write()
            .unwrap()
            .remove(&(extension_id.clone(), notification_id.to_owned()))
            .is_some())
    }

    async fn get_all(&self, extension_id: &ExtensionId) -> WebExtResult<Vec<String>> {
        let mut ids: Vec<String> = self
            .notifications
            .read()
            .unwrap()
            .keys()
            .filter(|(ext, _)| ext == extension_id)
            .map(|(_, id)| id.clone())
            .collect();
        ids.sort();
        Ok(ids)
    }
}

#[async_trait(?Send)]
impl DownloadsHost for MockBrowser {
    async fn download(&self, options: DownloadOptions) -> WebExtResult<i64> {
        let id = self.next_download_id.fetch_add(1, Ordering::Relaxed);
        let filename = options.filename.unwrap_or_else(|| {
            options
                .url
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("download.bin")
                .to_owned()
        });
        let item = DownloadItem {
            id,
            url: options.url.clone(),
            final_url: Some(options.url),
            filename,
            mime: Some("application/octet-stream".into()),
            start_time: self.now_ms().to_string(),
            end_time: None,
            state: DownloadState::InProgress,
            paused: false,
            bytes_received: 0,
            total_bytes: 1024,
            incognito: options.incognito,
            error: None,
        };
        self.downloads.write().unwrap().insert(id, item);
        Ok(id)
    }

    async fn search(&self, query: DownloadQuery) -> WebExtResult<Vec<DownloadItem>> {
        let map = self.downloads.read().unwrap();
        let mut out: Vec<DownloadItem> = map
            .values()
            .filter(|d| {
                query.id.is_none_or(|id| d.id == id)
                    && query.url.as_deref().is_none_or(|u| d.url == u)
                    && query.filename.as_deref().is_none_or(|f| d.filename == f)
                    && query.state.is_none_or(|s| d.state == s)
                    && query.paused.is_none_or(|p| d.paused == p)
            })
            .cloned()
            .collect();
        out.sort_by_key(|d| d.id);
        if let Some(lim) = query.limit {
            out.truncate(lim);
        }
        Ok(out)
    }

    async fn pause(&self, download_id: i64) -> WebExtResult<()> {
        let mut map = self.downloads.write().unwrap();
        let item = map
            .get_mut(&download_id)
            .ok_or_else(|| WebExtError::NotFound(format!("download {download_id}")))?;
        item.paused = true;
        Ok(())
    }

    async fn resume(&self, download_id: i64) -> WebExtResult<()> {
        let mut map = self.downloads.write().unwrap();
        let item = map
            .get_mut(&download_id)
            .ok_or_else(|| WebExtError::NotFound(format!("download {download_id}")))?;
        item.paused = false;
        Ok(())
    }

    async fn cancel(&self, download_id: i64) -> WebExtResult<()> {
        let mut map = self.downloads.write().unwrap();
        let item = map
            .get_mut(&download_id)
            .ok_or_else(|| WebExtError::NotFound(format!("download {download_id}")))?;
        item.state = DownloadState::Interrupted;
        item.error = Some("USER_CANCELED".into());
        Ok(())
    }

    async fn erase(&self, query: DownloadQuery) -> WebExtResult<Vec<i64>> {
        let matching = DownloadsHost::search(self, query).await?;
        let ids: Vec<i64> = matching.into_iter().map(|d| d.id).collect();
        let mut map = self.downloads.write().unwrap();
        for id in &ids {
            map.remove(id);
        }
        Ok(ids)
    }

    async fn open(&self, download_id: i64) -> WebExtResult<()> {
        if !self.downloads.read().unwrap().contains_key(&download_id) {
            return Err(WebExtError::NotFound(format!("download {download_id}")));
        }
        Ok(())
    }

    async fn show(&self, download_id: i64) -> WebExtResult<()> {
        if !self.downloads.read().unwrap().contains_key(&download_id) {
            return Err(WebExtError::NotFound(format!("download {download_id}")));
        }
        Ok(())
    }
}

#[async_trait(?Send)]
impl SidePanelHost for MockBrowser {
    async fn set_options(
        &self,
        extension_id: &ExtensionId,
        options: SidePanelOptions,
    ) -> WebExtResult<()> {
        self.side_panel_options
            .write()
            .unwrap()
            .insert((extension_id.clone(), options.tab_id), options);
        Ok(())
    }

    async fn get_options(
        &self,
        extension_id: &ExtensionId,
        tab_id: Option<TabId>,
    ) -> WebExtResult<SidePanelOptions> {
        let map = self.side_panel_options.read().unwrap();
        Ok(map
            .get(&(extension_id.clone(), tab_id))
            .or_else(|| map.get(&(extension_id.clone(), None)))
            .cloned()
            .unwrap_or_default())
    }

    async fn set_panel_behavior(
        &self,
        extension_id: &ExtensionId,
        behavior: SidePanelBehavior,
    ) -> WebExtResult<()> {
        self.side_panel_behaviors
            .write()
            .unwrap()
            .insert(extension_id.clone(), behavior);
        Ok(())
    }

    async fn get_panel_behavior(
        &self,
        extension_id: &ExtensionId,
    ) -> WebExtResult<SidePanelBehavior> {
        Ok(self
            .side_panel_behaviors
            .read()
            .unwrap()
            .get(extension_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn open(
        &self,
        extension_id: &ExtensionId,
        options: OpenSidePanelOptions,
    ) -> WebExtResult<()> {
        self.opened_side_panels
            .write()
            .unwrap()
            .push((extension_id.clone(), options));
        Ok(())
    }
}

#[async_trait(?Send)]
impl OffscreenHost for MockBrowser {
    async fn create_document(
        &self,
        extension_id: &ExtensionId,
        params: CreateOffscreenDocumentParams,
    ) -> WebExtResult<()> {
        let mut map = self.offscreen_docs.write().unwrap();
        if map.contains_key(extension_id) {
            return Err(WebExtError::invalid_args(
                "offscreen.createDocument",
                "only a single offscreen document may be open per extension",
            ));
        }
        map.insert(extension_id.clone(), params);
        Ok(())
    }

    async fn close_document(&self, extension_id: &ExtensionId) -> WebExtResult<()> {
        self.offscreen_docs
            .write()
            .unwrap()
            .remove(extension_id)
            .ok_or_else(|| WebExtError::NotFound("no open offscreen document".into()))?;
        Ok(())
    }

    async fn has_document(&self, extension_id: &ExtensionId) -> WebExtResult<bool> {
        Ok(self.offscreen_docs.read().unwrap().contains_key(extension_id))
    }
}
