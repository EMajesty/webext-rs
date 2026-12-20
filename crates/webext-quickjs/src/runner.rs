use crate::realm::{QuickJsRealm, RpcBridgeFn};
use crate::scheduler::{poll_future_once, LocalTaskQueue, LocalTaskSpawner};
use async_trait::async_trait;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::task::Poll;
use webext_core::api::scripting::RunAt;
use webext_core::{
    BackgroundSpec, CallerContext, ContextId, EventPacket, ExtensionId, ExtensionPackage, FrameId,
    TabId, UntrustedRpcCall, WebExtError, WebExtResult,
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
    suspended_backgrounds: HashSet<ExtensionId>,
    manager: Option<Rc<ExtensionManager<QuickJsBrowserHost<B>>>>,
    spawner: Rc<dyn LocalTaskSpawner>,
}

impl<B: BrowserHost + 'static> RealmTable<B> {
    fn new(spawner: Rc<dyn LocalTaskSpawner>) -> Self {
        Self {
            realms: HashMap::new(),
            suspended_backgrounds: HashSet::new(),
            manager: None,
            spawner,
        }
    }
}

/// A [`BrowserHost`] adapter wrapping any inner browser engine `B` (including `!Send` / `!Sync`
/// single-threaded hosts) and routing [`EventSink`] deliveries into live [`QuickJsRealm`]s,
/// with automatic MV3 service-worker wake-on-event support and non-blocking async task spawning.
pub struct QuickJsBrowserHost<B: BrowserHost + 'static> {
    inner: B,
    table: Rc<RefCell<RealmTable<B>>>,
}

impl<B: BrowserHost + 'static> QuickJsBrowserHost<B> {
    pub fn inner(&self) -> &B {
        &self.inner
    }

    async fn wake_suspended_background_if_needed(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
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
            start_background_realm(&self.table, &mgr, ext_id).await?;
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
        let _ = self.inner.event_sink().dispatch_event(event.clone()).await;

        self.wake_suspended_background_if_needed(&event.extension_id)
            .await?;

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
/// worker suspension & auto-wake, content-script injection, and completely non-blocking async
/// host RPC scheduling for any [`BrowserHost`].
pub struct QuickJsExtensionRunner<B: BrowserHost + 'static> {
    manager: Rc<ExtensionManager<QuickJsBrowserHost<B>>>,
    table: Rc<RefCell<RealmTable<B>>>,
    default_queue: Option<LocalTaskQueue>,
}

impl<B: BrowserHost + 'static> QuickJsExtensionRunner<B> {
    /// Creates a new QuickJS extension runner backed by `browser_host` and the built-in
    /// cooperative [`LocalTaskQueue`].
    pub fn new(browser_host: B) -> Self {
        let queue = LocalTaskQueue::new();
        let spawner: Rc<dyn LocalTaskSpawner> = Rc::new(queue.clone());
        let mut runner = Self::with_spawner(browser_host, spawner);
        runner.default_queue = Some(queue);
        runner
    }

    /// Creates a new QuickJS extension runner using a custom host [`LocalTaskSpawner`]
    /// (for example, wrapping `glib::MainContext::default().spawn_local(fut)` in WebKitGTK
    /// or `tokio::task::LocalSet::spawn_local` in Tokio).
    pub fn with_spawner(browser_host: B, spawner: Rc<dyn LocalTaskSpawner>) -> Self {
        let table = Rc::new(RefCell::new(RealmTable::new(spawner)));
        let wrapped = Arc::new(QuickJsBrowserHost {
            inner: browser_host,
            table: table.clone(),
        });
        let manager = Rc::new(ExtensionManager::new(wrapped));
        table.borrow_mut().manager = Some(manager.clone());
        Self {
            manager,
            table,
            default_queue: None,
        }
    }

    pub fn manager(&self) -> &ExtensionManager<QuickJsBrowserHost<B>> {
        &self.manager
    }

    pub fn browser(&self) -> &B {
        self.manager.host().inner()
    }

    /// Performs a single non-blocking poll of any pending async RPC tasks in the built-in
    /// [`LocalTaskQueue`] and pumps all active JS realms. Never blocks or parks the thread.
    pub fn poll_pending(&self) -> WebExtResult<()> {
        if let Some(q) = &self.default_queue {
            q.poll_until_stalled();
        }
        self.pump_all_realms()
    }

    /// Returns true if the built-in [`LocalTaskQueue`] still has in-flight async host RPC tasks.
    pub fn has_pending_tasks(&self) -> bool {
        self.default_queue
            .as_ref()
            .is_some_and(LocalTaskQueue::has_pending)
    }

    /// Cooperatively drives all pending async host RPC tasks until complete on the caller's
    /// outer async executor (e.g. `LocalPool`, `LocalSet`, or `glib::MainContext`), pumping
    /// JS realms as each task settles.
    pub async fn pump_async(&self) -> WebExtResult<()> {
        if let Some(q) = &self.default_queue {
            q.drive_pending().await;
        }
        self.pump_all_realms()
    }

    /// Evaluates an async JS block inside `realm` and cooperatively awaits all pending host RPCs
    /// (including operations that return `Poll::Pending` on the same thread!) until settled.
    pub async fn eval_async(&self, realm: &QuickJsRealm, source: &str) -> WebExtResult<Value> {
        realm.start_eval_async(source)?;
        loop {
            if let Some(val) = realm.poll_eval_async_result()? {
                return Ok(val);
            }
            if let Some(q) = &self.default_queue {
                if q.has_pending() {
                    q.drive_pending().await;
                    self.pump_all_realms()?;
                    continue;
                }
            }
            realm.pump()?;
            if let Some(val) = realm.poll_eval_async_result()? {
                return Ok(val);
            }
            return Err(WebExtError::Internal(
                "async JS evaluation did not settle and no host tasks remain pending".into(),
            ));
        }
    }

    fn pump_all_realms(&self) -> WebExtResult<()> {
        let realms: Vec<Rc<QuickJsRealm>> =
            self.table.borrow().realms.values().cloned().collect();
        for realm in realms {
            realm.pump()?;
        }
        Ok(())
    }

    /// Installs an [`ExtensionPackage`], starts its background script / service worker,
    /// and delivers `runtime.onInstalled` into the live JS realm.
    pub async fn install_and_start_package(
        &self,
        package: ExtensionPackage,
        temporary: bool,
    ) -> WebExtResult<ExtensionId> {
        let ext_id = self.manager.install_package(package, temporary).await?;
        self.start_background(&ext_id).await?;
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
        self.pump_async().await?;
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
    pub async fn start_background(
        &self,
        ext_id: &ExtensionId,
    ) -> WebExtResult<Option<Rc<QuickJsRealm>>> {
        start_background_realm(&self.table, &self.manager, ext_id).await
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
    /// inside isolated content-script QuickJS realms (optionally attached to a [`crate::dom::SharedDom`]
    /// and [`crate::dom::PageMainWorld`] for `world: "MAIN"` scripts) and returns the spawned realms.
    pub async fn inject_content_scripts(
        &self,
        tab_id: TabId,
        frame_id: FrameId,
        url: &str,
        run_at: RunAt,
    ) -> WebExtResult<Vec<Rc<QuickJsRealm>>> {
        self.inject_content_scripts_with_page(tab_id, frame_id, url, run_at, None)
            .await
    }

    /// Like [`Self::inject_content_scripts`], also binding a live [`crate::dom::PageMainWorld`]
    /// so `ISOLATED` content scripts share the page's [`crate::dom::SharedDom`] without sharing JS
    /// globals, while MV3 `world: "MAIN"` scripts execute inside the page's `MAIN` JS world.
    pub async fn inject_content_scripts_with_page(
        &self,
        tab_id: TabId,
        frame_id: FrameId,
        url: &str,
        run_at: RunAt,
        page: Option<&crate::dom::PageMainWorld>,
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
            // Inject declarative CSS into shared DOM if present
            if let Some(p) = page {
                for css_path in &cs.css {
                    if let Ok(css_src) = load_extension_script(&self.manager, &ext_id, css_path).await {
                        p.dom.borrow_mut().injected_css.push(css_src);
                    }
                }
            }
            if cs.world == webext_core::api::scripting::ExecutionWorld::Main {
                if let Some(p) = page {
                    for js_path in &cs.js {
                        let source = load_extension_script(&self.manager, &ext_id, js_path).await?;
                        let _ = p.eval_json(&source)?;
                    }
                }
                continue;
            }

            let caller = CallerContext::content_script(ext_id.clone(), tab_id, frame_id, url);
            let realm = self.open_realm(caller)?;
            if let Some(p) = page {
                crate::dom::attach_shared_dom(&realm, p.dom.clone())?;
            }
            for js_path in &cs.js {
                let source = load_extension_script(&self.manager, &ext_id, js_path).await?;
                realm.eval_file(js_path, &source)?;
            }
            spawned.push(realm);
        }
        self.pump_async().await?;
        Ok(spawned)
    }
}

fn create_and_register_realm<B: BrowserHost + 'static>(
    table: &Rc<RefCell<RealmTable<B>>>,
    manager: &Rc<ExtensionManager<QuickJsBrowserHost<B>>>,
    caller: CallerContext,
) -> WebExtResult<Rc<QuickJsRealm>> {
    let shim_js = manager.generate_js_shim(caller.clone());
    let spawner = table.borrow().spawner.clone();

    // Non-blocking async RPC bridge (`__webext_invoke`):
    // 1. Try pure synchronous fast-path if applicable.
    // 2. Poll the async RPC future ONCE non-blockingly.
    // 3. If `Poll::Pending`, spawn onto `LocalTaskSpawner` and resolve via `realm.resolve_rpc` later!
    let mgr_async = manager.clone();
    let table_async = table.clone();
    let spawner_async = spawner.clone();
    let async_bridge: RpcBridgeFn = Rc::new(move |trusted_caller, req_json| {
        if let Ok(call) = serde_json::from_str::<UntrustedRpcCall>(req_json) {
            if let Some(resp) = mgr_async.try_dispatch_sync_untrusted(trusted_caller, &call) {
                return serde_json::to_string(&resp).ok();
            }
        }
        let mgr = mgr_async.clone();
        let caller_owned = trusted_caller.clone();
        let req_owned = req_json.to_owned();
        let mut fut =
            Box::pin(async move { mgr.dispatch_untrusted_json(&caller_owned, &req_owned).await });

        match poll_future_once(fut.as_mut()) {
            Poll::Ready(resp_json) => Some(resp_json),
            Poll::Pending => {
                let ctx_id = trusted_caller.context_id.clone();
                let tbl = table_async.clone();
                spawner_async.spawn_local(Box::pin(async move {
                    let resp_json = fut.await;
                    let realm_opt = tbl.borrow().realms.get(&ctx_id).cloned();
                    if let Some(realm) = realm_opt {
                        let _ = realm.resolve_rpc(&resp_json);
                    }
                }));
                None
            }
        }
    });

    // Non-blocking synchronous RPC bridge (`__webext_invoke_sync`):
    // Never calls `std::thread::park()`. Uses pure synchronous fast-path first; otherwise polls
    // once non-blockingly and if `Poll::Pending`, spawns the host task onto `LocalTaskSpawner`
    // and returns `{"__webext_deferred":true}` so JS returns its synchronous Port/menuId immediately.
    let mgr_sync = manager.clone();
    let spawner_sync = spawner;
    let sync_bridge: RpcBridgeFn = Rc::new(move |trusted_caller, req_json| {
        if let Ok(call) = serde_json::from_str::<UntrustedRpcCall>(req_json) {
            if let Some(resp) = mgr_sync.try_dispatch_sync_untrusted(trusted_caller, &call) {
                return serde_json::to_string(&resp).ok();
            }
        }
        let mgr = mgr_sync.clone();
        let caller_owned = trusted_caller.clone();
        let req_owned = req_json.to_owned();
        let mut fut =
            Box::pin(async move { mgr.dispatch_untrusted_json(&caller_owned, &req_owned).await });

        match poll_future_once(fut.as_mut()) {
            Poll::Ready(resp_json) => Some(resp_json),
            Poll::Pending => {
                spawner_sync.spawn_local(Box::pin(async move {
                    let _ = fut.await;
                }));
                Some(r#"{"__webext_deferred":true}"#.to_owned())
            }
        }
    });

    let ctx_id = caller.context_id.clone();
    let realm = Rc::new(QuickJsRealm::new(
        caller,
        &shim_js,
        async_bridge,
        sync_bridge,
    )?);
    table.borrow_mut().realms.insert(ctx_id, realm.clone());
    Ok(realm)
}

async fn start_background_realm<B: BrowserHost + 'static>(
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
            let src = load_extension_script(manager, ext_id, &service_worker).await?;
            realm.eval_file(&service_worker, &src)?;
        }
        BackgroundSpec::Scripts { scripts, .. } => {
            for script in &scripts {
                let src = load_extension_script(manager, ext_id, script).await?;
                realm.eval_file(script, &src)?;
            }
        }
        BackgroundSpec::Page { .. } => {}
    }

    Ok(Some(realm))
}

async fn load_extension_script<B: BrowserHost + 'static>(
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
        return assets.read_text(ext_id, rel_path).await;
    }
    Err(WebExtError::NotFound(format!(
        "script '{rel_path}' not found for extension '{ext_id}'"
    )))
}
