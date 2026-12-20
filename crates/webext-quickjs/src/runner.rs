use crate::realm::{block_on_reentrant, QuickJsRealm, RpcBridgeFn};
use async_trait::async_trait;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use webext_core::api::scripting::RunAt;
use webext_core::{
    BackgroundSpec, CallerContext, ContextId, EventPacket, ExtensionId, ExtensionPackage, FrameId,
    TabId, WebExtError, WebExtResult,
};
use webext_host::{
    ActionHost, AlarmsHost, BookmarksHost, BrowserHost, CommandsHost, CookiesHost, DownloadsHost,
    EventSink, ExtensionAssetLoader, HistoryHost, MenusHost, NotificationsHost, OffscreenHost,
    PermissionsHost, RuntimeHost, ScriptingHost, SidePanelHost, StorageHost, TabsHost,
    WebNavigationHost, WebRequestHost, WindowsHost,
};
use webext_runtime::{ExtensionManager, InstallOptions};

/// Shared single-threaded realm registry and background-worker suspension tracker.
struct RealmTable<B: BrowserHost + 'static> {
    realms: HashMap<ContextId, Rc<QuickJsRealm>>,
    /// Extensions whose background script/service worker was suspended and should auto-wake on events.
    suspended_backgrounds: HashSet<ExtensionId>,
    /// Back-reference to the owning `ExtensionManager` (set right after manager creation).
    manager: Option<Rc<ExtensionManager<QuickJsBrowserHost<B>>>>,
}

impl<B: BrowserHost + 'static> RealmTable<B> {
    fn new() -> Self {
        Self {
            realms: HashMap::new(),
            suspended_backgrounds: HashSet::new(),
            manager: None,
        }
    }
}

/// A [`BrowserHost`] adapter wrapping any inner browser engine `B` (including `!Send` / `!Sync`
/// single-threaded hosts) and routing [`EventSink`] deliveries into live [`QuickJsRealm`]s,
/// with automatic MV3 service-worker wake-on-event support.
pub struct QuickJsBrowserHost<B: BrowserHost + 'static> {
    inner: B,
    table: Rc<RefCell<RealmTable<B>>>,
}

impl<B: BrowserHost + 'static> QuickJsBrowserHost<B> {
    pub fn inner(&self) -> &B {
        &self.inner
    }

    fn wake_suspended_background_if_needed(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
        let should_wake = self
            .table
            .borrow()
            .suspended_backgrounds
            .contains(ext_id);
        if !should_wake {
            return Ok(());
        }
        let mgr = self.table.borrow().manager.clone();
        if let Some(mgr) = mgr {
            start_background_realm(&self.table, &mgr, ext_id)?;
        }
        Ok(())
    }
}

#[async_trait(?Send)]
impl<B: BrowserHost + 'static> EventSink for QuickJsBrowserHost<B> {
    async fn dispatch_event(&self, event: EventPacket) -> WebExtResult<()> {
        let _ = self.dispatch_event_with_reply(event).await?;
        Ok(())
    }

    async fn dispatch_event_with_reply(&self, event: EventPacket) -> WebExtResult<Option<Value>> {
        // Forward to inner browser sink for observability/logging first.
        let _ = self.inner.event_sink().dispatch_event(event.clone()).await;

        // Auto-wake suspended MV3 background worker on incoming events!
        self.wake_suspended_background_if_needed(&event.extension_id)?;

        // Collect target realms (cloning Rc handles and dropping RefCell borrow before entering JS!)
        let targets: Vec<Rc<QuickJsRealm>> = {
            let table = self.table.borrow();
            if let Some(target_ctx) = &event.target_context {
                table
                    .realms
                    .get(target_ctx)
                    .cloned()
                    .into_iter()
                    .collect()
            } else {
                table
                    .realms
                    .values()
                    .filter(|r| {
                        r.caller.extension_id == event.extension_id
                            && event
                                .exclude_context
                                .as_ref()
                                .is_none_or(|ex| &r.caller.context_id != ex)
                    })
                    .cloned()
                    .collect()
            }
        };

        let mut best_reply: Option<Value> = None;
        for realm in targets {
            if let Some(reply) = realm.dispatch_event(&event)? {
                let is_authoritative = reply.get("__webext_reply").is_some()
                    || reply.get("__webext_error").is_some()
                    || reply.get("cancel").is_some()
                    || reply.get("redirectUrl").is_some()
                    || reply.get("requestHeaders").is_some()
                    || reply.get("responseHeaders").is_some();
                if best_reply.is_none() || is_authoritative {
                    best_reply = Some(reply);
                }
            }
        }
        Ok(best_reply)
    }
}

impl<B: BrowserHost + 'static> BrowserHost for QuickJsBrowserHost<B> {
    fn runtime(&self) -> &dyn RuntimeHost {
        self.inner.runtime()
    }
    fn event_sink(&self) -> &dyn EventSink {
        self
    }
    fn assets(&self) -> Option<&dyn ExtensionAssetLoader> {
        self.inner.assets()
    }
    fn tabs(&self) -> Option<&dyn TabsHost> {
        self.inner.tabs()
    }
    fn windows(&self) -> Option<&dyn WindowsHost> {
        self.inner.windows()
    }
    fn storage(&self) -> Option<&dyn StorageHost> {
        self.inner.storage()
    }
    fn action(&self) -> Option<&dyn ActionHost> {
        self.inner.action()
    }
    fn menus(&self) -> Option<&dyn MenusHost> {
        self.inner.menus()
    }
    fn bookmarks(&self) -> Option<&dyn BookmarksHost> {
        self.inner.bookmarks()
    }
    fn history(&self) -> Option<&dyn HistoryHost> {
        self.inner.history()
    }
    fn scripting(&self) -> Option<&dyn ScriptingHost> {
        self.inner.scripting()
    }
    fn web_request(&self) -> Option<&dyn WebRequestHost> {
        self.inner.web_request()
    }
    fn cookies(&self) -> Option<&dyn CookiesHost> {
        self.inner.cookies()
    }
    fn alarms(&self) -> Option<&dyn AlarmsHost> {
        self.inner.alarms()
    }
    fn permissions(&self) -> Option<&dyn PermissionsHost> {
        self.inner.permissions()
    }
    fn web_navigation(&self) -> Option<&dyn WebNavigationHost> {
        self.inner.web_navigation()
    }
    fn commands(&self) -> Option<&dyn CommandsHost> {
        self.inner.commands()
    }
    fn notifications(&self) -> Option<&dyn NotificationsHost> {
        self.inner.notifications()
    }
    fn downloads(&self) -> Option<&dyn DownloadsHost> {
        self.inner.downloads()
    }
    fn side_panel(&self) -> Option<&dyn SidePanelHost> {
        self.inner.side_panel()
    }
    fn offscreen(&self) -> Option<&dyn OffscreenHost> {
        self.inner.offscreen()
    }
}

/// High-level QuickJS extension runner managing real JS realms, background scripts/service workers,
/// worker suspension & auto-wake, and content-script injection for any [`BrowserHost`].
pub struct QuickJsExtensionRunner<B: BrowserHost + 'static> {
    manager: Rc<ExtensionManager<QuickJsBrowserHost<B>>>,
    table: Rc<RefCell<RealmTable<B>>>,
}

impl<B: BrowserHost + 'static> QuickJsExtensionRunner<B> {
    /// Creates a new QuickJS extension runner backed by `browser_host`.
    pub fn new(browser_host: B) -> Self {
        let table = Rc::new(RefCell::new(RealmTable::new()));
        let wrapped = Arc::new(QuickJsBrowserHost {
            inner: browser_host,
            table: table.clone(),
        });
        let manager = Rc::new(ExtensionManager::new(wrapped));
        table.borrow_mut().manager = Some(manager.clone());
        Self { manager, table }
    }

    pub fn manager(&self) -> &ExtensionManager<QuickJsBrowserHost<B>> {
        &self.manager
    }

    pub fn browser(&self) -> &B {
        self.manager.host().inner()
    }

    /// Installs an [`ExtensionPackage`] and immediately starts its background script / service worker
    /// (if declared) BEFORE firing `runtime.onInstalled` into the live JS realm!
    pub async fn install_and_start_package(
        &self,
        package: ExtensionPackage,
        temporary: bool,
    ) -> WebExtResult<ExtensionId> {
        let ext_id = self.manager.install_package(package, temporary).await?;
        self.start_background(&ext_id)?;
        // Re-deliver runtime.onInstalled now that the background script's listeners are registered.
        let details = webext_core::api::runtime::InstalledDetails {
            reason: webext_core::api::runtime::OnInstalledReason::Install,
            previous_version: None,
            temporary,
        };
        let pkt = EventPacket::for_context(
            ext_id.clone(),
            CallerContext::background(ext_id.clone()).context_id,
            "runtime.onInstalled",
            vec![serde_json::json!(details)],
        );
        self.manager.host().event_sink().dispatch_event(pkt).await?;
        Ok(ext_id)
    }

    /// Installs an extension from raw `manifest.json` without starting background scripts yet.
    pub async fn install_from_json(
        &self,
        manifest_json: &str,
        options: InstallOptions,
    ) -> WebExtResult<ExtensionId> {
        self.manager.install_from_json(manifest_json, options).await
    }

    /// Opens a new isolated QuickJS realm bound to the host-trusted `caller` context.
    pub fn open_realm(&self, caller: CallerContext) -> WebExtResult<Rc<QuickJsRealm>> {
        create_and_register_realm(&self.table, &self.manager, caller)
    }

    /// Returns a live QuickJS realm by its [`ContextId`].
    pub fn get_realm(&self, context_id: &ContextId) -> Option<Rc<QuickJsRealm>> {
        self.table.borrow().realms.get(context_id).cloned()
    }

    /// Closes a JS realm and tears down all its subscriptions, `webRequest` listeners, and `Port`s.
    pub async fn close_realm(
        &self,
        ext_id: &ExtensionId,
        context_id: &ContextId,
    ) -> WebExtResult<()> {
        self.table.borrow_mut().realms.remove(context_id);
        self.manager.teardown_context(ext_id, context_id).await
    }

    /// Starts (or wakes) an extension's background script / MV3 service worker from its package/assets.
    pub fn start_background(&self, ext_id: &ExtensionId) -> WebExtResult<Option<Rc<QuickJsRealm>>> {
        start_background_realm(&self.table, &self.manager, ext_id)
    }

    /// Suspends an extension's background realm (simulating MV3 idle service worker termination).
    /// Incoming events will automatically wake the worker and re-execute its service worker script.
    pub async fn suspend_background(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
        let bg_ctx_id = CallerContext::background(ext_id.clone()).context_id;
        self.table.borrow_mut().realms.remove(&bg_ctx_id);
        self.table
            .borrow_mut()
            .suspended_backgrounds
            .insert(ext_id.clone());
        self.manager.teardown_context(ext_id, &bg_ctx_id).await
    }

    /// Returns true if the extension's background realm is currently live in memory.
    pub fn is_background_running(&self, ext_id: &ExtensionId) -> bool {
        let bg_ctx_id = CallerContext::background(ext_id.clone()).context_id;
        self.table.borrow().realms.contains_key(&bg_ctx_id)
    }

    /// Evaluates matching declarative `content_scripts` for `(tab_id, frame_id, url, run_at)`
    /// inside isolated content-script QuickJS realms and returns the spawned realms.
    pub fn inject_content_scripts(
        &self,
        tab_id: TabId,
        frame_id: FrameId,
        url: &str,
        run_at: RunAt,
    ) -> WebExtResult<Vec<Rc<QuickJsRealm>>> {
        let matches = self.manager.matching_content_scripts(url);
        let mut spawned = Vec::new();

        for (ext_id, cs) in matches {
            if cs.run_at != run_at {
                continue;
            }
            if frame_id != FrameId::TOP_LEVEL && !cs.all_frames {
                continue;
            }
            let caller = CallerContext::content_script(ext_id.clone(), tab_id, frame_id, url);
            let realm = self.open_realm(caller)?;
            for js_path in &cs.js {
                let source = load_extension_script(&self.manager, &ext_id, js_path)?;
                realm.eval_file(js_path, &source)?;
            }
            spawned.push(realm);
        }
        Ok(spawned)
    }
}

fn create_and_register_realm<B: BrowserHost + 'static>(
    table: &Rc<RefCell<RealmTable<B>>>,
    manager: &Rc<ExtensionManager<QuickJsBrowserHost<B>>>,
    caller: CallerContext,
) -> WebExtResult<Rc<QuickJsRealm>> {
    let shim_js = manager.generate_js_shim(caller.clone());
    let mgr_for_bridge = manager.clone();
    let bridge: RpcBridgeFn = Rc::new(move |trusted_caller, req_json| {
        block_on_reentrant(mgr_for_bridge.dispatch_untrusted_json(trusted_caller, req_json))
    });
    let ctx_id = caller.context_id.clone();
    let realm = Rc::new(QuickJsRealm::new(caller, &shim_js, bridge)?);
    table.borrow_mut().realms.insert(ctx_id, realm.clone());
    Ok(realm)
}

fn start_background_realm<B: BrowserHost + 'static>(
    table: &Rc<RefCell<RealmTable<B>>>,
    manager: &Rc<ExtensionManager<QuickJsBrowserHost<B>>>,
    ext_id: &ExtensionId,
) -> WebExtResult<Option<Rc<QuickJsRealm>>> {
    let ext = manager
        .get_extension(ext_id)
        .ok_or_else(|| WebExtError::ExtensionNotFound(ext_id.to_string()))?;
    if !ext.is_enabled() {
        return Err(WebExtError::ExtensionDisabled(ext_id.to_string()));
    }

    let Some(bg_spec) = ext.manifest.background.clone() else {
        return Ok(None);
    };

    table.borrow_mut().suspended_backgrounds.remove(ext_id);
    let caller = CallerContext::background(ext_id.clone());
    let realm = create_and_register_realm(table, manager, caller)?;

    match bg_spec {
        BackgroundSpec::ServiceWorker { service_worker, .. } => {
            let src = load_extension_script(manager, ext_id, &service_worker)?;
            realm.eval_file(&service_worker, &src)?;
        }
        BackgroundSpec::Scripts { scripts, .. } => {
            for script in &scripts {
                let src = load_extension_script(manager, ext_id, script)?;
                realm.eval_file(script, &src)?;
            }
        }
        BackgroundSpec::Page { .. } => {
            // Background HTML page parsing belongs to a DOM host; realm is ready for script injection.
        }
    }

    Ok(Some(realm))
}

fn load_extension_script<B: BrowserHost + 'static>(
    manager: &ExtensionManager<QuickJsBrowserHost<B>>,
    ext_id: &ExtensionId,
    rel_path: &str,
) -> WebExtResult<String> {
    if let Some(ext) = manager.get_extension(ext_id) {
        if let Some(pkg) = ext.package {
            return pkg.read_text(rel_path);
        }
    }
    if let Some(assets) = manager.host().assets() {
        return block_on_reentrant(assets.read_text(ext_id, rel_path));
    }
    Err(WebExtError::NotFound(format!(
        "script '{rel_path}' not found for extension '{ext_id}'"
    )))
}
