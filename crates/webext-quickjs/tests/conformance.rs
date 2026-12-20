use async_trait::async_trait;
use futures_executor::block_on;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use webext_core::api::alarms::Alarm;
use webext_core::api::runtime::BrowserInfo;
use webext_core::api::scripting::RunAt;
use webext_core::api::storage::{StorageAreaName, StorageChange, StorageKeys};
use webext_core::api::web_request::{ResourceType, WebRequestDetails, WebRequestStage};
use webext_core::{
    CallerContext, EventPacket, ExtensionId, ExtensionPackage, FrameId, TabId, WebExtResult,
};
use webext_host::{BrowserHost, EventSink, RuntimeHost, StorageHost};
use webext_mock::MockBrowser;
use webext_quickjs::QuickJsExtensionRunner;
use webext_runtime::InstallOptions;

#[test]
fn synchronous_apis_manifest_i18n_menus_and_ports() {
    let browser = MockBrowser::new();
    browser.add_extension_asset(
        "sync@conformance.test",
        "_locales/en/messages.json",
        r#"{
            "greet": {
                "message": "Hello, $WHO$!",
                "placeholders": { "who": { "content": "$1" } }
            }
        }"#,
    );
    let runner = QuickJsExtensionRunner::new(browser);

    let ext_id = block_on(runner.install_from_json(
        r#"{
            "manifest_version": 3,
            "name": "Sync Conformance",
            "version": "2.3.4",
            "default_locale": "en",
            "permissions": ["menus", "tabs"],
            "browser_specific_settings": { "gecko": { "id": "sync@conformance.test" } }
        }"#,
        InstallOptions::default(),
    ))
    .unwrap();

    // Create a tab so tabs.connect has a real target tab
    let tab = block_on(
        webext_host::TabsHost::create(
            runner.browser(),
            webext_core::api::tabs::CreateTabProperties {
                url: Some("https://example.com/".into()),
                ..Default::default()
            },
        ),
    )
    .unwrap();

    let realm = runner
        .open_realm(CallerContext::background(ext_id.clone()))
        .unwrap();

    let res = realm
        .eval_json(&format!(
            r#"(() => {{
                const m1 = browser.runtime.getManifest();
                const isManifestPromise = m1 && typeof m1.then === "function";
                m1.name = "MUTATED";
                const m2 = chrome.runtime.getManifest();

                const msg = browser.i18n.getMessage("greet", ["QuickJS"]);
                const lang = browser.i18n.getUILanguage();
                const menuId = browser.menus.create({{ id: "clip-1", title: "Clip selection" }});

                const rPort = browser.runtime.connect({{ name: "bg-channel" }});
                const tPort = browser.tabs.connect({tab_id}, {{ name: "tab-channel" }});

                return {{
                    isManifestPromise,
                    manifestVersion: m2.version,
                    manifestNameUnmutated: m2.name,
                    msg,
                    lang,
                    menuId,
                    rPortIsPromise: !!(rPort && typeof rPort.then === "function"),
                    rPortName: rPort.name,
                    rPortHasPost: typeof rPort.postMessage === "function",
                    tPortIsPromise: !!(tPort && typeof tPort.then === "function"),
                    tPortName: tPort.name,
                    tPortHasPost: typeof tPort.postMessage === "function"
                }};
            }})()"#,
            tab_id = tab.id.0
        ))
        .unwrap();

    assert_eq!(res["isManifestPromise"], false);
    assert_eq!(res["manifestVersion"], "2.3.4");
    assert_eq!(res["manifestNameUnmutated"], "Sync Conformance");
    assert_eq!(res["msg"], "Hello, QuickJS!");
    assert_eq!(res["lang"], "en-US");
    assert_eq!(res["menuId"], "clip-1");
    assert_eq!(res["rPortIsPromise"], false);
    assert_eq!(res["rPortName"], "bg-channel");
    assert_eq!(res["rPortHasPost"], true);
    assert_eq!(res["tPortIsPromise"], false);
    assert_eq!(res["tPortName"], "tab-channel");
    assert_eq!(res["tPortHasPost"], true);
}

#[test]
fn port_bidirectional_messaging_and_disconnect_across_realms() {
    let runner = QuickJsExtensionRunner::new(MockBrowser::new());
    let ext_id = block_on(runner.install_from_json(
        r#"{ "manifest_version": 3, "name": "Port Test", "version": "1.0" }"#,
        InstallOptions::default(),
    ))
    .unwrap();

    let bg = runner
        .open_realm(CallerContext::background(ext_id.clone()))
        .unwrap();
    bg.eval_file(
        "bg.js",
        r#"
            globalThis.bgState = { connected: null, received: [], disconnected: false };
            browser.runtime.onConnect.addListener((port) => {
                globalThis.bgState.connected = port.name;
                port.onMessage.addListener((msg) => {
                    globalThis.bgState.received.push(msg);
                    port.postMessage({ doubled: msg.n * 2 });
                });
                port.onDisconnect.addListener(() => {
                    globalThis.bgState.disconnected = true;
                });
            });
        "#,
    )
    .unwrap();

    let cs = runner
        .open_realm(CallerContext::content_script(
            ext_id,
            TabId(1),
            FrameId::TOP_LEVEL,
            "https://example.com/",
        ))
        .unwrap();
    cs.eval_file(
        "cs.js",
        r#"
            globalThis.csReplies = [];
            globalThis.csPort = browser.runtime.connect({ name: "math-pipe" });
            globalThis.csPort.onMessage.addListener((msg) => globalThis.csReplies.push(msg));
            globalThis.csPort.postMessage({ n: 21 });
        "#,
    )
    .unwrap();
    let cs_res = cs
        .eval_json(
            r#"(() => {
                globalThis.csPort.disconnect();
                return { portName: globalThis.csPort.name, replies: globalThis.csReplies };
            })()"#,
        )
        .unwrap();

    assert_eq!(cs_res["portName"], "math-pipe");
    assert_eq!(cs_res["replies"][0]["doubled"], 42);

    let bg_state = bg.eval_json("globalThis.bgState").unwrap();
    assert_eq!(bg_state["connected"], "math-pipe");
    assert_eq!(bg_state["received"][0]["n"], 21);
    assert_eq!(bg_state["disconnected"], true);
}

#[test]
fn send_message_sync_send_response_and_async_promise_return() {
    let runner = QuickJsExtensionRunner::new(MockBrowser::new());
    let ext_id = block_on(runner.install_from_json(
        r#"{ "manifest_version": 3, "name": "Msg Test", "version": "1.0", "permissions": ["storage"] }"#,
        InstallOptions::default(),
    ))
    .unwrap();

    let bg = runner
        .open_realm(CallerContext::background(ext_id.clone()))
        .unwrap();
    bg.eval_async_json(
        r#"
            await browser.storage.local.set({ secret: "rust-webext" });
            browser.runtime.onMessage.addListener((msg, sender, sendResponse) => {
                if (msg.kind === "sync") {
                    sendResponse({ via: "sendResponse", fromUrl: sender.url });
                    return;
                }
                if (msg.kind === "async") {
                    return (async () => {
                        const data = await browser.storage.local.get("secret");
                        return { via: "promise", secret: data.secret };
                    })();
                }
            });
        "#,
    )
    .unwrap();

    let cs = runner
        .open_realm(CallerContext::content_script(
            ext_id,
            TabId(1),
            FrameId::TOP_LEVEL,
            "https://page.test/article",
        ))
        .unwrap();
    let res = cs
        .eval_async_json(
            r#"
                const r1 = await browser.runtime.sendMessage({ kind: "sync" });
                const r2 = await browser.runtime.sendMessage({ kind: "async" });
                const r3 = await browser.runtime.sendMessage({ kind: "unhandled" });
                return { r1, r2, r3 };
            "#,
        )
        .unwrap();

    assert_eq!(res["r1"]["via"], "sendResponse");
    assert_eq!(res["r1"]["fromUrl"], "https://page.test/article");
    assert_eq!(res["r2"]["via"], "promise");
    assert_eq!(res["r2"]["secret"], "rust-webext");
    assert!(res["r3"].is_null());
}

#[test]
fn web_request_host_registration_blocking_cancel_redirect_and_removal() {
    let runner = QuickJsExtensionRunner::new(MockBrowser::new());
    let ext_id = block_on(runner.install_from_json(
        r#"{
            "manifest_version": 2,
            "name": "Blocker",
            "version": "1.0",
            "permissions": ["webRequest", "webRequestBlocking", "<all_urls>"]
        }"#,
        InstallOptions::default(),
    ))
    .unwrap();

    let bg = runner
        .open_realm(CallerContext::background(ext_id))
        .unwrap();

    bg.eval_file(
        "blocker.js",
        r#"
            globalThis.adBlocker = function (details) {
                if (details.url.includes("evil.js")) {
                    return { cancel: true };
                }
                if (details.url.includes("old.js")) {
                    return { redirectUrl: "https://cdn.safe.test/new.js" };
                }
                return {};
            };
            browser.webRequest.onBeforeRequest.addListener(
                globalThis.adBlocker,
                { urls: ["*://*.ads.test/*"], types: ["script"] },
                ["blocking"]
            );
        "#,
    )
    .unwrap();

    // Must be registered with the browser's WebRequestHost!
    assert_eq!(runner.browser().web_request_listener_count(), 1);

    let make_req = |url: &str| WebRequestDetails {
        request_id: "r1".into(),
        url: url.into(),
        method: "GET".into(),
        frame_id: FrameId::TOP_LEVEL,
        parent_frame_id: FrameId(-1),
        tab_id: TabId(1),
        resource_type: ResourceType::Script,
        time_stamp: 100,
        initiator: Some("https://site.test".into()),
        status_code: None,
        request_headers: None,
        response_headers: None,
    };

    // Blocking `{ cancel: true }` propagates back to Rust!
    let blocked = block_on(
        runner
            .manager()
            .dispatch_web_request(WebRequestStage::OnBeforeRequest, &make_req("https://sub.ads.test/evil.js")),
    )
    .unwrap();
    assert!(blocked.cancel);

    // Blocking `{ redirectUrl }` propagates back to Rust!
    let redirected = block_on(
        runner
            .manager()
            .dispatch_web_request(WebRequestStage::OnBeforeRequest, &make_req("https://sub.ads.test/old.js")),
    )
    .unwrap();
    assert!(!redirected.cancel);
    assert_eq!(
        redirected.redirect_url.as_deref(),
        Some("https://cdn.safe.test/new.js")
    );

    // Non-matching domain is unaffected
    let clean = block_on(
        runner
            .manager()
            .dispatch_web_request(WebRequestStage::OnBeforeRequest, &make_req("https://good.org/evil.js")),
    )
    .unwrap();
    assert!(!clean.cancel);

    // Removing the listener unregisters it from the host!
    bg.eval_file(
        "remove.js",
        "browser.webRequest.onBeforeRequest.removeListener(globalThis.adBlocker);",
    )
    .unwrap();
    assert_eq!(runner.browser().web_request_listener_count(), 0);

    let after_remove = block_on(
        runner
            .manager()
            .dispatch_web_request(WebRequestStage::OnBeforeRequest, &make_req("https://sub.ads.test/evil.js")),
    )
    .unwrap();
    assert!(!after_remove.cancel);
}

#[test]
fn trusted_caller_identity_cannot_be_spoofed_from_js() {
    let runner = QuickJsExtensionRunner::new(MockBrowser::new());
    let ext_id = block_on(runner.install_from_json(
        r#"{
            "manifest_version": 3,
            "name": "Spoof Target",
            "version": "1.0",
            "permissions": ["bookmarks", "storage"]
        }"#,
        InstallOptions::default(),
    ))
    .unwrap();

    // Open a restricted content-script realm
    let cs = runner
        .open_realm(CallerContext::content_script(
            ext_id.clone(),
            TabId(1),
            FrameId::TOP_LEVEL,
            "https://untrusted.test/",
        ))
        .unwrap();

    // Malicious JS tries to call __webext_invoke directly with a forged background caller!
    let raw_resp = cs
        .eval_json(&format!(
            r#"JSON.parse(globalThis.__webext_invoke(JSON.stringify({{
                request_id: 42,
                method: "bookmarks.getTree",
                args: null,
                caller: {{
                    extension_id: "{ext_id}",
                    context_id: "{ext_id}:background",
                    context_type: "background",
                    incognito: false
                }}
            }})))"#
        ))
        .unwrap();

    assert_eq!(raw_resp["error"]["code"], "CONTEXT_NOT_ALLOWED");
}

#[test]
fn chrome_callback_api_and_last_error() {
    let runner = QuickJsExtensionRunner::new(MockBrowser::new());
    let ext_id = block_on(runner.install_from_json(
        r#"{ "manifest_version": 2, "name": "Chrome Compat", "version": "1.0", "permissions": ["storage"] }"#,
        InstallOptions::default(),
    ))
    .unwrap();

    let bg = runner
        .open_realm(CallerContext::background(ext_id))
        .unwrap();

    let res = bg
        .eval_async_json(
            r#"
                const stored = await new Promise((resolve) => {
                    chrome.storage.local.set({ theme: "solarized" }, () => {
                        chrome.storage.local.get("theme", (items) => {
                            resolve({ theme: items.theme, err: chrome.runtime.lastError });
                        });
                    });
                });
                const deniedErr = await new Promise((resolve) => {
                    chrome.bookmarks.getTree((nodes) => {
                        resolve({
                            nodesIsUndefined: nodes === undefined,
                            hasLastError: !!(chrome.runtime.lastError && chrome.runtime.lastError.message)
                        });
                    });
                });
                return { stored, deniedErr };
            "#,
        )
        .unwrap();

    assert_eq!(res["stored"]["theme"], "solarized");
    assert!(res["stored"]["err"].is_null());
    assert_eq!(res["deniedErr"]["nodesIsUndefined"], true);
    assert_eq!(res["deniedErr"]["hasLastError"], true);
}

#[test]
fn real_extension_lifecycle_install_content_scripts_suspend_and_auto_wake() {
    let mut files = HashMap::new();
    files.insert(
        "manifest.json".into(),
        br#"{
            "manifest_version": 3,
            "name": "__MSG_title__",
            "version": "1.0.0",
            "default_locale": "en",
            "permissions": ["storage", "alarms"],
            "background": { "service_worker": "sw.js" },
            "content_scripts": [
                {
                    "matches": ["https://*.example.test/*"],
                    "js": ["content.js"],
                    "run_at": "document_end"
                }
            ],
            "browser_specific_settings": { "gecko": { "id": "lifecycle@conformance.test" } }
        }"#
        .to_vec(),
    );
    files.insert(
        "_locales/en/messages.json".into(),
        br#"{ "title": { "message": "Lifecycle Ext" } }"#.to_vec(),
    );
    files.insert(
        "sw.js".into(),
        br#"
            browser.runtime.onInstalled.addListener((details) => {
                browser.storage.local.set({ installedReason: details.reason, alarmsCount: 0 });
            });
            browser.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
                if (msg.hello) {
                    sendResponse({ reply: "hi from sw (" + browser.runtime.getManifest().name + ")" });
                }
            });
            browser.alarms.onAlarm.addListener((alarm) => {
                browser.storage.local.get("alarmsCount").then((cur) => {
                    const next = (cur.alarmsCount || 0) + 1;
                    browser.storage.local.set({ alarmsCount: next, lastAlarm: alarm.name });
                });
            });
        "#
        .to_vec(),
    );
    files.insert(
        "content.js".into(),
        br#"
            globalThis.csReply = null;
            browser.runtime.sendMessage({ hello: true }).then((r) => {
                globalThis.csReply = r;
            });
        "#
        .to_vec(),
    );

    let pkg = ExtensionPackage::from_files(files, None).unwrap();
    let runner = QuickJsExtensionRunner::new(MockBrowser::new());

    // 1. Install & start real service worker (`sw.js`)
    let ext_id = block_on(runner.install_and_start_package(pkg, false)).unwrap();
    assert!(runner.is_background_running(&ext_id));

    // Verify `runtime.onInstalled` executed inside `sw.js` and wrote to storage!
    let installed_state = block_on(
        runner
            .browser()
            .get(&ext_id, StorageAreaName::Local, StorageKeys::All),
    )
    .unwrap();
    assert_eq!(installed_state["installedReason"], "install");

    // 2. Inject matching declarative content script into a tab
    let cs_realms = runner
        .inject_content_scripts(
            TabId(1),
            FrameId::TOP_LEVEL,
            "https://docs.example.test/start",
            RunAt::DocumentEnd,
        )
        .unwrap();
    assert_eq!(cs_realms.len(), 1);
    let reply = cs_realms[0].eval_json("globalThis.csReply").unwrap();
    assert_eq!(reply["reply"], "hi from sw (Lifecycle Ext)");

    // 3. Suspend MV3 service worker (simulating idle termination)
    block_on(runner.suspend_background(&ext_id)).unwrap();
    assert!(!runner.is_background_running(&ext_id));

    // 4. Fire an alarm -> automatically wakes `sw.js` and runs its `alarms.onAlarm` handler!
    block_on(runner.manager().notify_alarm_fired(
        &ext_id,
        Alarm {
            name: "heartbeat".into(),
            scheduled_time: 1_700_000_060_000.0,
            period_in_minutes: Some(1.0),
        },
    ))
    .unwrap();
    assert!(runner.is_background_running(&ext_id));

    let after_wake = block_on(
        runner
            .browser()
            .get(&ext_id, StorageAreaName::Local, StorageKeys::All),
    )
    .unwrap();
    assert_eq!(after_wake["alarmsCount"], 1);
    assert_eq!(after_wake["lastAlarm"], "heartbeat");
}

#[test]
fn single_threaded_non_send_rc_refcell_browser_host() {
    /// Genuinely `!Send` and `!Sync` browser host backed by `Rc<RefCell<...>>`
    /// (demonstrates WebKitGTK / Gecko main-thread single-threaded integration!).
    struct LocalRcBrowser {
        kv: Rc<RefCell<HashMap<String, Value>>>,
    }

    #[async_trait(?Send)]
    impl RuntimeHost for LocalRcBrowser {
        async fn browser_info(&self) -> WebExtResult<BrowserInfo> {
            Ok(BrowserInfo {
                name: "SingleThreadedEngine".into(),
                vendor: "Local".into(),
                version: "1.0".into(),
                build_id: "1".into(),
            })
        }

        async fn open_options_page(
            &self,
            _extension_id: &ExtensionId,
            _options_url: &str,
            _open_in_tab: bool,
        ) -> WebExtResult<()> {
            Ok(())
        }
    }

    #[async_trait(?Send)]
    impl EventSink for LocalRcBrowser {
        async fn dispatch_event(&self, _event: EventPacket) -> WebExtResult<()> {
            Ok(())
        }
    }

    #[async_trait(?Send)]
    impl StorageHost for LocalRcBrowser {
        async fn get(
            &self,
            _extension_id: &ExtensionId,
            _area: StorageAreaName,
            _keys: StorageKeys,
        ) -> WebExtResult<HashMap<String, Value>> {
            Ok(self.kv.borrow().clone())
        }

        async fn set(
            &self,
            _extension_id: &ExtensionId,
            _area: StorageAreaName,
            items: HashMap<String, Value>,
        ) -> WebExtResult<HashMap<String, StorageChange>> {
            let mut map = self.kv.borrow_mut();
            let mut changes = HashMap::new();
            for (k, v) in items {
                let old = map.insert(k.clone(), v.clone());
                changes.insert(
                    k,
                    StorageChange {
                        old_value: old,
                        new_value: Some(v),
                    },
                );
            }
            Ok(changes)
        }

        async fn remove(
            &self,
            _extension_id: &ExtensionId,
            _area: StorageAreaName,
            keys: Vec<String>,
        ) -> WebExtResult<HashMap<String, StorageChange>> {
            let mut map = self.kv.borrow_mut();
            let mut changes = HashMap::new();
            for k in keys {
                if let Some(old) = map.remove(&k) {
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

        async fn clear(
            &self,
            _extension_id: &ExtensionId,
            _area: StorageAreaName,
        ) -> WebExtResult<HashMap<String, StorageChange>> {
            self.kv.borrow_mut().clear();
            Ok(HashMap::new())
        }

        async fn get_bytes_in_use(
            &self,
            _extension_id: &ExtensionId,
            _area: StorageAreaName,
            _keys: Option<Vec<String>>,
        ) -> WebExtResult<usize> {
            Ok(0)
        }
    }

    impl BrowserHost for LocalRcBrowser {
        fn runtime(&self) -> &dyn RuntimeHost {
            self
        }

        fn event_sink(&self) -> &dyn EventSink {
            self
        }

        fn storage(&self) -> Option<&dyn StorageHost> {
            Some(self)
        }
    }

    let local_host = LocalRcBrowser {
        kv: Rc::new(RefCell::new(HashMap::new())),
    };
    let runner = QuickJsExtensionRunner::new(local_host);
    let ext_id = block_on(runner.install_from_json(
        r#"{ "manifest_version": 3, "name": "Local", "version": "1.0", "permissions": ["storage"] }"#,
        InstallOptions::default(),
    ))
    .unwrap();

    let realm = runner
        .open_realm(CallerContext::background(ext_id))
        .unwrap();
    let res = realm
        .eval_async_json(
            r#"
                const info = await browser.runtime.getBrowserInfo();
                await browser.storage.local.set({ singleThread: true });
                const stored = await browser.storage.local.get(null);
                return { browserName: info.name, singleThread: stored.singleThread };
            "#,
        )
        .unwrap();

    assert_eq!(res["browserName"], "SingleThreadedEngine");
    assert_eq!(res["singleThread"], true);
}
