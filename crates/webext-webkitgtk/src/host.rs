use crate::bridge::{webkit_isolated_world_name, WebKitLoadEvent, WebKitViewCommand};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use webext_core::api::action::{
    ActionTabDetails, ColorValue, SetBadgeColorDetails, SetBadgeTextDetails, SetIconDetails,
    SetPopupDetails, SetTitleDetails,
};
use webext_core::api::alarms::{Alarm, AlarmCreateInfo};
use webext_core::api::menus::{CreateMenuProperties, UpdateMenuProperties};
use webext_core::api::runtime::BrowserInfo;
use webext_core::api::scripting::{
    ContentScriptFilter, CssInjection, ExecutionWorld, InjectionResult, RegisteredContentScript,
    ScriptInjection,
};
use webext_core::api::tabs::{
    CreateTabProperties, ReloadTabProperties, Tab, TabQueryInfo, TabStatus, UpdateTabProperties,
};
use webext_core::api::web_navigation::{FrameDetails, NavigationDetails, NavigationEventType};
use webext_core::api::web_request::WebRequestListenerSpec;
use webext_core::api::windows::{
    CreateWindowData, UpdateWindowInfo, Window, WindowGetInfo, WindowState, WindowType,
};
use webext_core::{
    EventPacket, ExtensionId, FrameId, MenuItemId, PermissionSet, TabId, WebExtError, WebExtResult,
    WindowId,
};
use webext_host::{
    ActionHost, AlarmsHost, BrowserHost, EventSink, MenusHost, PermissionsHost, RuntimeHost,
    ScriptingHost, StorageHost, TabsHost, WebNavigationHost, WebRequestHost, WindowsHost,
};
use webext_runtime::{ExtensionManager, FileStorageHost};

/// Single-threaded (`!Send`, `Rc<RefCell<...>>`) WebKitGTK browser state store.
///
/// Designed specifically to live on the GTK4 / GLib main thread without locks or `Send + Sync`
/// boilerplate, recording [`WebKitViewCommand`]s for the live `webkit6::WebView` widgets and
/// persisting extension storage via [`FileStorageHost`].
pub struct WebKitBrowserHost {
    storage: FileStorageHost,
    state: Rc<RefCell<WebKitState>>,
}

#[derive(Default)]
struct WebKitState {
    next_window_id: i64,
    next_tab_id: i64,
    next_menu_id: i64,
    windows: HashMap<WindowId, Window>,
    tabs: HashMap<TabId, Tab>,
    badges: HashMap<(ExtensionId, Option<TabId>), String>,
    titles: HashMap<(ExtensionId, Option<TabId>), String>,
    popups: HashMap<(ExtensionId, Option<TabId>), String>,
    badge_colors: HashMap<(ExtensionId, Option<TabId>), ColorValue>,
    action_enabled: HashMap<(ExtensionId, Option<TabId>), bool>,
    menus: HashMap<(ExtensionId, MenuItemId), CreateMenuProperties>,
    registered_scripts: HashMap<ExtensionId, Vec<RegisteredContentScript>>,
    web_request_listeners: HashMap<(ExtensionId, String), WebRequestListenerSpec>,
    alarms: HashMap<(ExtensionId, String), Alarm>,
    pending_commands: Vec<WebKitViewCommand>,
    dispatched_events: Vec<EventPacket>,
    auto_approve_permissions: bool,
}

impl WebKitBrowserHost {
    /// Opens a persistent WebKitGTK browser profile at `profile_dir`.
    pub fn open(profile_dir: impl AsRef<Path>) -> WebExtResult<Self> {
        let storage = FileStorageHost::open(profile_dir)?;
        let mut st = WebKitState {
            next_window_id: 2,
            next_tab_id: 1,
            next_menu_id: 1,
            auto_approve_permissions: true,
            ..Default::default()
        };
        st.windows.insert(
            WindowId(1),
            Window {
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
                title: Some("WebExt WebKitGTK".into()),
            },
        );
        Ok(Self {
            storage,
            state: Rc::new(RefCell::new(st)),
        })
    }

    pub fn storage_host(&self) -> &FileStorageHost {
        &self.storage
    }

    /// Drains queued [`WebKitViewCommand`]s for the GTK4/WebKit6 widget loop to execute.
    pub fn drain_view_commands(&self) -> Vec<WebKitViewCommand> {
        std::mem::take(&mut self.state.borrow_mut().pending_commands)
    }

    /// Returns the currently displayed toolbar badge text for an extension (tab-specific or global).
    pub fn badge_text(&self, ext_id: &ExtensionId, tab_id: Option<TabId>) -> String {
        let st = self.state.borrow();
        st.badges
            .get(&(ext_id.clone(), tab_id))
            .or_else(|| st.badges.get(&(ext_id.clone(), None)))
            .cloned()
            .unwrap_or_default()
    }

    /// Processes a WebKit `WebView::load-changed` signal, updating tab state and firing both
    /// `tabs.onUpdated` and `webNavigation.on*` events through `manager`.
    pub async fn handle_webkit_load_changed<H: BrowserHost>(
        &self,
        manager: &ExtensionManager<H>,
        tab_id: TabId,
        url: &str,
        title: Option<&str>,
        load_event: WebKitLoadEvent,
    ) -> WebExtResult<()> {
        let (tab, change_info, nav_event) = {
            let mut st = self.state.borrow_mut();
            let tab = st
                .tabs
                .get_mut(&tab_id)
                .ok_or_else(|| WebExtError::NotFound(format!("tab {tab_id}")))?;
            tab.url = Some(url.to_owned());
            if let Some(t) = title {
                tab.title = Some(t.to_owned());
            }
            let (status, nav) = match load_event {
                WebKitLoadEvent::Started => {
                    (TabStatus::Loading, NavigationEventType::OnBeforeNavigate)
                }
                WebKitLoadEvent::Redirected => {
                    (TabStatus::Loading, NavigationEventType::OnBeforeNavigate)
                }
                WebKitLoadEvent::Committed => {
                    (TabStatus::Loading, NavigationEventType::OnCommitted)
                }
                WebKitLoadEvent::Finished => {
                    (TabStatus::Complete, NavigationEventType::OnCompleted)
                }
            };
            tab.status = Some(status);
            let change = json!({
                "status": status,
                "url": url,
            });
            (tab.clone(), change, nav)
        };

        manager.notify_tab_updated(tab_id, change_info, &tab).await?;
        manager
            .notify_navigation_event(
                nav_event,
                NavigationDetails {
                    tab_id,
                    url: url.to_owned(),
                    frame_id: FrameId::TOP_LEVEL,
                    parent_frame_id: FrameId(-1),
                    time_stamp: self.now_ms(),
                    transition_type: Some("link".into()),
                    error: None,
                },
            )
            .await
    }
}

impl BrowserHost for WebKitBrowserHost {
    fn runtime(&self) -> &dyn RuntimeHost {
        self
    }
    fn event_sink(&self) -> &dyn EventSink {
        self
    }
    fn tabs(&self) -> Option<&dyn TabsHost> {
        Some(self)
    }
    fn windows(&self) -> Option<&dyn WindowsHost> {
        Some(self)
    }
    fn storage(&self) -> Option<&dyn StorageHost> {
        Some(&self.storage)
    }
    fn action(&self) -> Option<&dyn ActionHost> {
        Some(self)
    }
    fn menus(&self) -> Option<&dyn MenusHost> {
        Some(self)
    }
    fn scripting(&self) -> Option<&dyn ScriptingHost> {
        Some(self)
    }
    fn web_navigation(&self) -> Option<&dyn WebNavigationHost> {
        Some(self)
    }
    fn web_request(&self) -> Option<&dyn WebRequestHost> {
        Some(self)
    }
    fn alarms(&self) -> Option<&dyn AlarmsHost> {
        Some(self)
    }
    fn permissions(&self) -> Option<&dyn PermissionsHost> {
        Some(self)
    }
}

#[async_trait(?Send)]
impl RuntimeHost for WebKitBrowserHost {
    async fn browser_info(&self) -> WebExtResult<BrowserInfo> {
        Ok(BrowserInfo {
            name: "WebExt-WebKitGTK".into(),
            vendor: "webext-rs".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            build_id: "webkitgtk-6.0".into(),
        })
    }

    async fn open_options_page(
        &self,
        _extension_id: &ExtensionId,
        options_url: &str,
        _open_in_tab: bool,
    ) -> WebExtResult<()> {
        let _ = TabsHost::create(
            self,
            CreateTabProperties {
                url: Some(options_url.to_owned()),
                active: Some(true),
                ..Default::default()
            },
        )
        .await?;
        Ok(())
    }
}

#[async_trait(?Send)]
impl EventSink for WebKitBrowserHost {
    async fn dispatch_event(&self, event: EventPacket) -> WebExtResult<()> {
        self.state.borrow_mut().dispatched_events.push(event);
        Ok(())
    }
}

#[async_trait(?Send)]
impl TabsHost for WebKitBrowserHost {
    async fn get(&self, tab_id: TabId) -> WebExtResult<Tab> {
        self.state
            .borrow()
            .tabs
            .get(&tab_id)
            .cloned()
            .ok_or_else(|| WebExtError::NotFound(format!("tab {tab_id}")))
    }

    async fn query(&self, query: TabQueryInfo) -> WebExtResult<Vec<Tab>> {
        let st = self.state.borrow();
        let mut out: Vec<Tab> = st
            .tabs
            .values()
            .filter(|t| {
                query.active.is_none_or(|a| t.active == a)
                    && query.pinned.is_none_or(|p| t.pinned == p)
                    && query.window_id.is_none_or(|w| t.window_id == w)
                    && query.status.is_none_or(|s| t.status == Some(s))
            })
            .cloned()
            .collect();
        out.sort_by_key(|t| t.index);
        Ok(out)
    }

    async fn create(&self, props: CreateTabProperties) -> WebExtResult<Tab> {
        let mut st = self.state.borrow_mut();
        let win_id = props.window_id.unwrap_or(WindowId(1));
        let id = TabId(st.next_tab_id);
        st.next_tab_id += 1;
        let active = props.active.unwrap_or(true);
        if active {
            for t in st.tabs.values_mut().filter(|t| t.window_id == win_id) {
                t.active = false;
            }
        }
        let index = props
            .index
            .unwrap_or_else(|| st.tabs.values().filter(|t| t.window_id == win_id).count());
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
            muted_info: None,
            url: Some(url.clone()),
            pending_url: None,
            title: Some(url.clone()),
            fav_icon_url: None,
            status: Some(TabStatus::Loading),
            width: Some(1280),
            height: Some(720),
        };
        st.tabs.insert(id, tab.clone());
        st.pending_commands.push(WebKitViewCommand::NavigateTab {
            tab_id: id,
            url,
        });
        Ok(tab)
    }

    async fn update(&self, tab_id: TabId, props: UpdateTabProperties) -> WebExtResult<Tab> {
        let mut st = self.state.borrow_mut();
        let nav_url = props.url.clone();
        let tab = st
            .tabs
            .get_mut(&tab_id)
            .ok_or_else(|| WebExtError::NotFound(format!("tab {tab_id}")))?;
        if let Some(u) = props.url {
            tab.url = Some(u);
        }
        if let Some(a) = props.active {
            tab.active = a;
        }
        if let Some(p) = props.pinned {
            tab.pinned = p;
        }
        let cloned = tab.clone();
        if let Some(url) = nav_url {
            st.pending_commands
                .push(WebKitViewCommand::NavigateTab { tab_id, url });
        }
        Ok(cloned)
    }

    async fn remove(&self, tab_ids: Vec<TabId>) -> WebExtResult<()> {
        let mut st = self.state.borrow_mut();
        for id in tab_ids {
            st.tabs
                .remove(&id)
                .ok_or_else(|| WebExtError::NotFound(format!("tab {id}")))?;
        }
        Ok(())
    }

    async fn reload(&self, tab_id: TabId, props: ReloadTabProperties) -> WebExtResult<()> {
        let mut st = self.state.borrow_mut();
        if !st.tabs.contains_key(&tab_id) {
            return Err(WebExtError::NotFound(format!("tab {tab_id}")));
        }
        st.pending_commands.push(WebKitViewCommand::ReloadTab {
            tab_id,
            bypass_cache: props.bypass_cache,
        });
        Ok(())
    }

    async fn duplicate(&self, tab_id: TabId) -> WebExtResult<Tab> {
        let existing = TabsHost::get(self, tab_id).await?;
        TabsHost::create(
            self,
            CreateTabProperties {
                window_id: Some(existing.window_id),
                url: existing.url,
                pinned: Some(existing.pinned),
                opener_tab_id: Some(tab_id),
                ..Default::default()
            },
        )
        .await
    }
}

#[async_trait(?Send)]
impl WindowsHost for WebKitBrowserHost {
    async fn get(&self, window_id: WindowId, info: WindowGetInfo) -> WebExtResult<Window> {
        let st = self.state.borrow();
        let mut win = st
            .windows
            .get(&window_id)
            .cloned()
            .ok_or_else(|| WebExtError::NotFound(format!("window {window_id}")))?;
        if info.populate {
            win.tabs = Some(
                st.tabs
                    .values()
                    .filter(|t| t.window_id == window_id)
                    .cloned()
                    .collect(),
            );
        }
        Ok(win)
    }

    async fn get_current(&self, info: WindowGetInfo) -> WebExtResult<Window> {
        WindowsHost::get(self, WindowId(1), info).await
    }

    async fn get_last_focused(&self, info: WindowGetInfo) -> WebExtResult<Window> {
        WindowsHost::get(self, WindowId(1), info).await
    }

    async fn get_all(&self, info: WindowGetInfo) -> WebExtResult<Vec<Window>> {
        let ids: Vec<WindowId> = self.state.borrow().windows.keys().copied().collect();
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(WindowsHost::get(self, id, info.clone()).await?);
        }
        Ok(out)
    }

    async fn create(&self, data: CreateWindowData) -> WebExtResult<Window> {
        let mut st = self.state.borrow_mut();
        let id = WindowId(st.next_window_id);
        st.next_window_id += 1;
        let win = Window {
            id,
            focused: data.focused.unwrap_or(true),
            top: data.top,
            left: data.left,
            width: data.width.or(Some(1024)),
            height: data.height.or(Some(768)),
            tabs: Some(Vec::new()),
            incognito: data.incognito.unwrap_or(false),
            window_type: data.window_type.unwrap_or_default(),
            state: data.state.unwrap_or_default(),
            always_on_top: false,
            title: Some("WebExt WebKitGTK".into()),
        };
        st.windows.insert(id, win.clone());
        Ok(win)
    }

    async fn update(&self, window_id: WindowId, info: UpdateWindowInfo) -> WebExtResult<Window> {
        let mut st = self.state.borrow_mut();
        let win = st
            .windows
            .get_mut(&window_id)
            .ok_or_else(|| WebExtError::NotFound(format!("window {window_id}")))?;
        if let Some(f) = info.focused {
            win.focused = f;
        }
        if let Some(s) = info.state {
            win.state = s;
        }
        Ok(win.clone())
    }

    async fn remove(&self, window_id: WindowId) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .windows
            .remove(&window_id)
            .ok_or_else(|| WebExtError::NotFound(format!("window {window_id}")))?;
        Ok(())
    }
}

#[async_trait(?Send)]
impl ActionHost for WebKitBrowserHost {
    async fn set_title(
        &self,
        extension_id: &ExtensionId,
        details: SetTitleDetails,
    ) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .titles
            .insert((extension_id.clone(), details.tab_id), details.title);
        Ok(())
    }

    async fn get_title(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<String> {
        let st = self.state.borrow();
        Ok(st
            .titles
            .get(&(extension_id.clone(), details.tab_id))
            .or_else(|| st.titles.get(&(extension_id.clone(), None)))
            .cloned()
            .unwrap_or_default())
    }

    async fn set_popup(
        &self,
        extension_id: &ExtensionId,
        details: SetPopupDetails,
    ) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .popups
            .insert((extension_id.clone(), details.tab_id), details.popup);
        Ok(())
    }

    async fn get_popup(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<String> {
        let st = self.state.borrow();
        Ok(st
            .popups
            .get(&(extension_id.clone(), details.tab_id))
            .or_else(|| st.popups.get(&(extension_id.clone(), None)))
            .cloned()
            .unwrap_or_default())
    }

    async fn set_badge_text(
        &self,
        extension_id: &ExtensionId,
        details: SetBadgeTextDetails,
    ) -> WebExtResult<()> {
        self.state.borrow_mut().badges.insert(
            (extension_id.clone(), details.tab_id),
            details.text.unwrap_or_default(),
        );
        Ok(())
    }

    async fn get_badge_text(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<String> {
        Ok(self.badge_text(extension_id, details.tab_id))
    }

    async fn set_badge_background_color(
        &self,
        extension_id: &ExtensionId,
        details: SetBadgeColorDetails,
    ) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .badge_colors
            .insert((extension_id.clone(), details.tab_id), details.color);
        Ok(())
    }

    async fn get_badge_background_color(
        &self,
        extension_id: &ExtensionId,
        details: ActionTabDetails,
    ) -> WebExtResult<ColorValue> {
        let st = self.state.borrow();
        Ok(st
            .badge_colors
            .get(&(extension_id.clone(), details.tab_id))
            .or_else(|| st.badge_colors.get(&(extension_id.clone(), None)))
            .cloned()
            .unwrap_or(ColorValue::Rgba([0, 0, 0, 0])))
    }

    async fn set_icon(
        &self,
        _extension_id: &ExtensionId,
        _details: SetIconDetails,
    ) -> WebExtResult<()> {
        Ok(())
    }

    async fn enable(&self, extension_id: &ExtensionId, tab_id: Option<TabId>) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .action_enabled
            .insert((extension_id.clone(), tab_id), true);
        Ok(())
    }

    async fn disable(&self, extension_id: &ExtensionId, tab_id: Option<TabId>) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .action_enabled
            .insert((extension_id.clone(), tab_id), false);
        Ok(())
    }

    async fn is_enabled(
        &self,
        extension_id: &ExtensionId,
        tab_id: Option<TabId>,
    ) -> WebExtResult<bool> {
        let st = self.state.borrow();
        Ok(st
            .action_enabled
            .get(&(extension_id.clone(), tab_id))
            .or_else(|| st.action_enabled.get(&(extension_id.clone(), None)))
            .copied()
            .unwrap_or(true))
    }
}

#[async_trait(?Send)]
impl MenusHost for WebKitBrowserHost {
    async fn create(
        &self,
        extension_id: &ExtensionId,
        props: CreateMenuProperties,
    ) -> WebExtResult<MenuItemId> {
        let mut st = self.state.borrow_mut();
        let id = props.id.clone().unwrap_or_else(|| {
            let n = st.next_menu_id;
            st.next_menu_id += 1;
            MenuItemId::Integer(n)
        });
        st.menus.insert((extension_id.clone(), id.clone()), props);
        Ok(id)
    }

    async fn update(
        &self,
        extension_id: &ExtensionId,
        id: MenuItemId,
        props: UpdateMenuProperties,
    ) -> WebExtResult<()> {
        let mut st = self.state.borrow_mut();
        let item = st
            .menus
            .get_mut(&(extension_id.clone(), id.clone()))
            .ok_or_else(|| WebExtError::NotFound(format!("menu '{id}'")))?;
        if let Some(t) = props.title {
            item.title = Some(t);
        }
        Ok(())
    }

    async fn remove(&self, extension_id: &ExtensionId, id: MenuItemId) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .menus
            .remove(&(extension_id.clone(), id.clone()))
            .ok_or_else(|| WebExtError::NotFound(format!("menu '{id}'")))?;
        Ok(())
    }

    async fn remove_all(&self, extension_id: &ExtensionId) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .menus
            .retain(|(ext, _), _| ext != extension_id);
        Ok(())
    }
}

#[async_trait(?Send)]
impl ScriptingHost for WebKitBrowserHost {
    async fn execute_script(
        &self,
        extension_id: &ExtensionId,
        injection: ScriptInjection,
    ) -> WebExtResult<Vec<InjectionResult>> {
        let world_name = match injection.world {
            ExecutionWorld::Isolated => Some(webkit_isolated_world_name(extension_id)),
            ExecutionWorld::Main => None,
        };
        let source = injection
            .code
            .or(injection.func)
            .or_else(|| injection.files.map(|f| format!("/* files: {} */", f.join(", "))))
            .unwrap_or_default();
        self.state
            .borrow_mut()
            .pending_commands
            .push(WebKitViewCommand::EvaluateJavaScript {
                tab_id: injection.target.tab_id,
                extension_id: extension_id.clone(),
                world_name,
                source,
            });
        Ok(vec![InjectionResult {
            frame_id: FrameId::TOP_LEVEL,
            document_id: None,
            result: Value::Bool(true),
            error: None,
        }])
    }

    async fn insert_css(
        &self,
        extension_id: &ExtensionId,
        injection: CssInjection,
    ) -> WebExtResult<()> {
        let css = injection.css.unwrap_or_default();
        self.state
            .borrow_mut()
            .pending_commands
            .push(WebKitViewCommand::InsertStyleSheet {
                tab_id: injection.target.tab_id,
                extension_id: extension_id.clone(),
                css,
            });
        Ok(())
    }

    async fn remove_css(
        &self,
        extension_id: &ExtensionId,
        injection: CssInjection,
    ) -> WebExtResult<()> {
        let css = injection.css.unwrap_or_default();
        self.state
            .borrow_mut()
            .pending_commands
            .push(WebKitViewCommand::RemoveStyleSheet {
                tab_id: injection.target.tab_id,
                extension_id: extension_id.clone(),
                css,
            });
        Ok(())
    }

    async fn register_content_scripts(
        &self,
        extension_id: &ExtensionId,
        scripts: Vec<RegisteredContentScript>,
    ) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .registered_scripts
            .entry(extension_id.clone())
            .or_default()
            .extend(scripts);
        Ok(())
    }

    async fn update_content_scripts(
        &self,
        extension_id: &ExtensionId,
        scripts: Vec<RegisteredContentScript>,
    ) -> WebExtResult<()> {
        let mut st = self.state.borrow_mut();
        let list = st
            .registered_scripts
            .entry(extension_id.clone())
            .or_default();
        for s in scripts {
            if let Some(slot) = list.iter_mut().find(|e| e.id == s.id) {
                *slot = s;
            }
        }
        Ok(())
    }

    async fn unregister_content_scripts(
        &self,
        extension_id: &ExtensionId,
        filter: ContentScriptFilter,
    ) -> WebExtResult<()> {
        let mut st = self.state.borrow_mut();
        if let Some(list) = st.registered_scripts.get_mut(extension_id) {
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
        let st = self.state.borrow();
        let Some(list) = st.registered_scripts.get(extension_id) else {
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
impl WebNavigationHost for WebKitBrowserHost {
    async fn get_frame(
        &self,
        tab_id: TabId,
        frame_id: FrameId,
    ) -> WebExtResult<Option<FrameDetails>> {
        if frame_id != FrameId::TOP_LEVEL {
            return Ok(None);
        }
        let tab = TabsHost::get(self, tab_id).await?;
        Ok(Some(FrameDetails {
            frame_id: FrameId::TOP_LEVEL,
            parent_frame_id: FrameId(-1),
            url: tab.url.unwrap_or_else(|| "about:blank".into()),
            error_occurred: false,
            document_id: None,
        }))
    }

    async fn get_all_frames(&self, tab_id: TabId) -> WebExtResult<Vec<FrameDetails>> {
        Ok(self
            .get_frame(tab_id, FrameId::TOP_LEVEL)
            .await?
            .into_iter()
            .collect())
    }
}

#[async_trait(?Send)]
impl WebRequestHost for WebKitBrowserHost {
    async fn add_listener(
        &self,
        extension_id: &ExtensionId,
        spec: WebRequestListenerSpec,
    ) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .web_request_listeners
            .insert((extension_id.clone(), spec.listener_id.clone()), spec);
        Ok(())
    }

    async fn remove_listener(
        &self,
        extension_id: &ExtensionId,
        listener_id: &str,
    ) -> WebExtResult<()> {
        self.state
            .borrow_mut()
            .web_request_listeners
            .remove(&(extension_id.clone(), listener_id.to_owned()));
        Ok(())
    }
}

#[async_trait(?Send)]
impl AlarmsHost for WebKitBrowserHost {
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
            .unwrap_or(now);
        let alarm = Alarm {
            name: name.clone(),
            scheduled_time,
            period_in_minutes: info.period_in_minutes,
        };
        self.state
            .borrow_mut()
            .alarms
            .insert((extension_id.clone(), name), alarm.clone());
        Ok(alarm)
    }

    async fn get(&self, extension_id: &ExtensionId, name: &str) -> WebExtResult<Option<Alarm>> {
        Ok(self
            .state
            .borrow()
            .alarms
            .get(&(extension_id.clone(), name.to_owned()))
            .cloned())
    }

    async fn get_all(&self, extension_id: &ExtensionId) -> WebExtResult<Vec<Alarm>> {
        Ok(self
            .state
            .borrow()
            .alarms
            .iter()
            .filter(|((e, _), _)| e == extension_id)
            .map(|(_, a)| a.clone())
            .collect())
    }

    async fn clear(&self, extension_id: &ExtensionId, name: &str) -> WebExtResult<bool> {
        Ok(self
            .state
            .borrow_mut()
            .alarms
            .remove(&(extension_id.clone(), name.to_owned()))
            .is_some())
    }

    async fn clear_all(&self, extension_id: &ExtensionId) -> WebExtResult<bool> {
        let mut st = self.state.borrow_mut();
        let before = st.alarms.len();
        st.alarms.retain(|(e, _), _| e != extension_id);
        Ok(st.alarms.len() < before)
    }
}

#[async_trait(?Send)]
impl PermissionsHost for WebKitBrowserHost {
    async fn prompt_optional_permissions(
        &self,
        _extension_id: &ExtensionId,
        _extension_name: &str,
        _requested: &PermissionSet,
    ) -> WebExtResult<bool> {
        Ok(self.state.borrow().auto_approve_permissions)
    }
}
