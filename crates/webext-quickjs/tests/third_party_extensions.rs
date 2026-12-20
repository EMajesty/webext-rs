use futures_executor::block_on;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use webext_core::api::alarms::Alarm;
use webext_core::api::scripting::RunAt;
use webext_core::api::web_request::ResourceType;
use webext_core::{CallerContext, ExtensionPackage, FrameId, TabId};
use webext_host::ActionHost;
use webext_mock::MockBrowser;
use webext_quickjs::{DomDocument, PageMainWorld, QuickJsExtensionRunner};
use webext_runtime::{
    ExtensionRegistry, FileStorageHost, HttpFetchOutcome, HttpNetworkPipeline, HttpRequest,
};

/// Spawns a real single-request-per-connection HTTP/1.1 origin server on `127.0.0.1:0`
/// recording every `(path, lowercase_headers)` that actually reached the TCP wire.
fn spawn_local_http_server(
    expected_requests: usize,
) -> (
    u16,
    Arc<Mutex<Vec<(String, HashMap<String, String>)>>>,
    std::thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let rec_clone = recorded.clone();

    let handle = std::thread::spawn(move || {
        for _ in 0..expected_requests {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            let _ = reader.read_line(&mut req_line);
            let path = req_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .to_owned();
            let mut headers = HashMap::new();
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap_or(0);
                if n == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some((k, v)) = line.trim_end().split_once(':') {
                    headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                }
            }
            rec_clone.lock().unwrap().push((path.clone(), headers));

            let body = format!("origin-ok:{path}");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    (port, recorded, handle)
}

#[test]
fn ublock_style_mv2_adblocker_over_real_http1_wire() {
    let (port, recorded, server_handle) = spawn_local_http_server(1);

    let mut files = HashMap::new();
    files.insert(
        "manifest.json".into(),
        br#"{
            "manifest_version": 2,
            "name": "MiniBlock MV2",
            "version": "1.0.0",
            "permissions": ["webRequest", "webRequestBlocking", "storage", "<all_urls>"],
            "browser_action": { "default_title": "MiniBlock" },
            "background": { "scripts": ["background.js"] },
            "browser_specific_settings": { "gecko": { "id": "miniblock@thirdparty.test" } }
        }"#
        .to_vec(),
    );
    files.insert(
        "background.js".into(),
        br#"
            const blockedPerTab = {};
            chrome.webRequest.onBeforeRequest.addListener(
                function (details) {
                    if (details.url.includes("/ads/")) {
                        const count = (blockedPerTab[details.tabId] || 0) + 1;
                        blockedPerTab[details.tabId] = count;
                        chrome.browserAction.setBadgeText({ tabId: details.tabId, text: String(count) });
                        chrome.storage.local.set({ totalBlocked: count });
                        return { cancel: true };
                    }
                    if (details.url.includes("/legacy/old.js")) {
                        return { redirectUrl: details.url.replace("/legacy/old.js", "/modern/new.js") };
                    }
                    return {};
                },
                { urls: ["<all_urls>"] },
                ["blocking"]
            );
            chrome.webRequest.onBeforeSendHeaders.addListener(
                function (details) {
                    const hdrs = (details.requestHeaders || []).filter(
                        (h) => h.name.toLowerCase() !== "x-tracking-id"
                    );
                    hdrs.push({ name: "DNT", value: "1" });
                    return { requestHeaders: hdrs };
                },
                { urls: ["<all_urls>"] },
                ["blocking", "requestHeaders"]
            );
        "#
        .to_vec(),
    );

    let pkg = ExtensionPackage::from_files(files, None).unwrap();
    let runner = QuickJsExtensionRunner::new(MockBrowser::new());
    let ext_id = block_on(runner.install_and_start_package(pkg, false)).unwrap();

    // 1. Ad script blocked BEFORE touching TCP!
    let ad_url = format!("http://127.0.0.1:{port}/ads/tracker.js");
    let ad_out = block_on(HttpNetworkPipeline::execute_http1_request(
        runner.manager(),
        HttpRequest::get(ad_url, ResourceType::Script).with_tab(TabId(7)),
    ))
    .unwrap();
    assert!(matches!(ad_out, HttpFetchOutcome::Blocked { .. }));
    block_on(runner.pump_async()).unwrap();

    // Verify per-tab badge incremented to "1"
    let badge = block_on(ActionHost::get_badge_text(
        runner.browser(),
        &ext_id,
        webext_core::api::action::ActionTabDetails {
            tab_id: Some(TabId(7)),
        },
    ))
    .unwrap();
    assert_eq!(badge, "1");

    // 2. Legacy script redirected cleanly
    let legacy_url = format!("http://127.0.0.1:{port}/legacy/old.js");
    let redir_out = block_on(HttpNetworkPipeline::execute_http1_request(
        runner.manager(),
        HttpRequest::get(legacy_url, ResourceType::Script).with_tab(TabId(7)),
    ))
    .unwrap();
    assert!(matches!(
        redir_out,
        HttpFetchOutcome::Redirected { ref url } if url.ends_with("/modern/new.js")
    ));

    // 3. Allowed script reaches real TCP origin server with X-Tracking-Id stripped & DNT: 1 injected!
    let app_url = format!("http://127.0.0.1:{port}/app/main.js");
    let ok_out = block_on(HttpNetworkPipeline::execute_http1_request(
        runner.manager(),
        HttpRequest::get(app_url, ResourceType::Script)
            .with_tab(TabId(7))
            .with_header("X-Tracking-Id", "secret-user-fingerprint"),
    ))
    .unwrap();
    match ok_out {
        HttpFetchOutcome::Response(resp) => {
            assert_eq!(resp.status_code, 200);
            assert_eq!(String::from_utf8_lossy(&resp.body), "origin-ok:/app/main.js");
        }
        other => panic!("expected HTTP 200 response, got {other:?}"),
    }

    server_handle.join().unwrap();
    let seen = recorded.lock().unwrap();
    // Origin server ONLY received `/app/main.js`, NEVER `/ads/tracker.js`!
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "/app/main.js");
    assert!(!seen[0].1.contains_key("x-tracking-id"));
    assert_eq!(seen[0].1.get("dnt").map(String::as_str), Some("1"));
}

#[test]
fn dark_reader_style_mv3_dom_isolation_main_vs_isolated_worlds() {
    let mut files = HashMap::new();
    files.insert(
        "manifest.json".into(),
        br#"{
            "manifest_version": 3,
            "name": "DarkStyler MV3",
            "version": "2.0.0",
            "permissions": ["storage"],
            "background": { "service_worker": "sw.js" },
            "content_scripts": [
                {
                    "matches": ["https://*.news.test/*"],
                    "js": ["content_isolated.js"],
                    "css": ["dark.css"],
                    "run_at": "document_end",
                    "world": "ISOLATED"
                },
                {
                    "matches": ["https://*.news.test/*"],
                    "js": ["content_main.js"],
                    "run_at": "document_end",
                    "world": "MAIN"
                }
            ],
            "browser_specific_settings": { "gecko": { "id": "darkstyler@thirdparty.test" } }
        }"#
        .to_vec(),
    );
    files.insert(
        "sw.js".into(),
        br#"
            browser.runtime.onInstalled.addListener(() => {
                browser.storage.sync.set({ darkEnabled: true });
            });
            browser.runtime.onConnect.addListener((port) => {
                port.onMessage.addListener((msg) => {
                    if (msg.type === "toggle") {
                        browser.storage.sync.set({ darkEnabled: msg.enabled });
                        port.postMessage({ ok: true, darkEnabled: msg.enabled });
                    }
                });
            });
        "#
        .to_vec(),
    );
    files.insert(
        "dark.css".into(),
        b"html[data-dark='on'] { background: #0d1117; color: #e6edf3; }".to_vec(),
    );
    files.insert(
        "content_isolated.js".into(),
        br#"
            window.extPrivateToken = "extension-only-secret";
            globalThis.sawPageSecret = (typeof window.pageSecret !== "undefined");
            const ad = document.getElementById("ad-banner");
            if (ad) ad.remove();
            document.documentElement.setAttribute("data-dark", "on");
            document.title = "[Dark] " + document.title;
        "#
        .to_vec(),
    );
    files.insert(
        "content_main.js".into(),
        br#"
            window.mainWorldSawPageSecret = window.pageSecret;
            window.mainWorldHasBrowserApi = (typeof browser !== "undefined");
        "#
        .to_vec(),
    );

    let pkg = ExtensionPackage::from_files(files, None).unwrap();
    let runner = QuickJsExtensionRunner::new(MockBrowser::new());
    let ext_id = block_on(runner.install_and_start_package(pkg, false)).unwrap();

    // Create a web page with SharedDom + MAIN JS world
    let mut doc = DomDocument::new("https://daily.news.test/story", "Daily News");
    doc.add_element("div", Some("ad-banner"), "Sponsored Ad");
    doc.add_element("article", Some("main"), "Hello readers");
    let shared_dom = Rc::new(RefCell::new(doc));
    let page = PageMainWorld::new(shared_dom.clone()).unwrap();

    // Page sets its own JS secret in MAIN world
    page.eval_json(r#"window.pageSecret = "page-only-42";"#)
        .unwrap();

    // Inject extension content scripts (both ISOLATED and MAIN worlds!)
    let cs_realms = block_on(runner.inject_content_scripts_with_page(
        TabId(1),
        FrameId::TOP_LEVEL,
        "https://daily.news.test/story",
        RunAt::DocumentEnd,
        Some(&page),
    ))
    .unwrap();
    assert_eq!(cs_realms.len(), 1);

    // 1. ISOLATED world mutated shared DOM & could NOT see pageSecret
    assert_eq!(cs_realms[0].eval_json("globalThis.sawPageSecret").unwrap(), false);
    assert!(shared_dom.borrow().find_by_id("ad-banner").is_none());
    assert_eq!(shared_dom.borrow().title, "[Dark] Daily News");
    assert_eq!(shared_dom.borrow().injected_css.len(), 1);

    // 2. Page MAIN world sees DOM mutations, CANNOT see extPrivateToken or `browser.*`,
    //    and MV3 `world: "MAIN"` script DID see `window.pageSecret` without `browser.*`!
    let page_check = page
        .eval_json(
            r#"({
                title: document.title,
                darkAttr: document.documentElement.getAttribute("data-dark"),
                adGone: document.getElementById("ad-banner") === null,
                canSeeExtSecret: typeof window.extPrivateToken !== "undefined",
                hasBrowserApi: typeof browser !== "undefined",
                mainScriptSawSecret: window.mainWorldSawPageSecret,
                mainScriptHasBrowser: window.mainWorldHasBrowserApi
            })"#,
        )
        .unwrap();
    assert_eq!(page_check["title"], "[Dark] Daily News");
    assert_eq!(page_check["darkAttr"], "on");
    assert_eq!(page_check["adGone"], true);
    assert_eq!(page_check["canSeeExtSecret"], false);
    assert_eq!(page_check["hasBrowserApi"], false);
    assert_eq!(page_check["mainScriptSawSecret"], "page-only-42");
    assert_eq!(page_check["mainScriptHasBrowser"], false);

    // 3. Popup toggles dark mode via synchronous Port to service worker
    let popup = runner
        .open_realm(CallerContext::popup(ext_id, None))
        .unwrap();
    popup
        .eval_file(
            "popup.js",
            r#"
                globalThis.ack = null;
                const p = browser.runtime.connect({ name: "popup" });
                p.onMessage.addListener((m) => { globalThis.ack = m; });
                p.postMessage({ type: "toggle", enabled: false });
            "#,
        )
        .unwrap();
    assert_eq!(popup.eval_json("globalThis.ack.darkEnabled").unwrap(), false);
}

#[test]
fn privacy_dnr_mv3_header_stripper_over_real_http1_wire() {
    let (port, recorded, server_handle) = spawn_local_http_server(1);

    let mut files = HashMap::new();
    files.insert(
        "manifest.json".into(),
        br#"{
            "manifest_version": 3,
            "name": "PrivacyDNR MV3",
            "version": "1.0.0",
            "permissions": ["declarativeNetRequest"],
            "host_permissions": ["<all_urls>"],
            "declarative_net_request": {
                "rule_resources": [
                    { "id": "privacy", "enabled": true, "path": "rules.json" }
                ]
            },
            "browser_specific_settings": { "gecko": { "id": "privacydnr@thirdparty.test" } }
        }"#
        .to_vec(),
    );
    files.insert(
        "rules.json".into(),
        br#"[
            {
                "id": 1,
                "priority": 2,
                "action": { "type": "block" },
                "condition": { "urlFilter": "/telemetry/beacon" }
            },
            {
                "id": 2,
                "priority": 1,
                "action": {
                    "type": "modifyHeaders",
                    "requestHeaders": [
                        { "header": "Referer", "operation": "remove" },
                        { "header": "X-Privacy-Shield", "operation": "set", "value": "enabled" }
                    ],
                    "responseHeaders": [
                        { "header": "X-Protected-By", "operation": "set", "value": "webext-dnr" }
                    ]
                },
                "condition": { "urlFilter": "/api/" }
            }
        ]"#
        .to_vec(),
    );

    let pkg = ExtensionPackage::from_files(files, None).unwrap();
    let runner = QuickJsExtensionRunner::new(MockBrowser::new());
    let _ext_id = block_on(runner.install_and_start_package(pkg, false)).unwrap();

    // 1. Telemetry beacon blocked by static DNR rule before hitting TCP
    let blocked = block_on(HttpNetworkPipeline::execute_http1_request(
        runner.manager(),
        HttpRequest::get(
            format!("http://127.0.0.1:{port}/telemetry/beacon"),
            ResourceType::Ping,
        ),
    ))
    .unwrap();
    assert!(matches!(blocked, HttpFetchOutcome::Blocked { .. }));

    // 2. API call has Referer stripped + X-Privacy-Shield added on wire, and X-Protected-By on response!
    let outcome = block_on(HttpNetworkPipeline::execute_http1_request(
        runner.manager(),
        HttpRequest::get(
            format!("http://127.0.0.1:{port}/api/profile"),
            ResourceType::Xmlhttprequest,
        )
        .with_header("Referer", "https://sensitive.bank.test/account"),
    ))
    .unwrap();
    match outcome {
        HttpFetchOutcome::Response(resp) => {
            assert_eq!(resp.status_code, 200);
            assert_eq!(resp.header("X-Protected-By"), Some("webext-dnr"));
        }
        other => panic!("expected response, got {other:?}"),
    }

    server_handle.join().unwrap();
    let seen = recorded.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(!seen[0].1.contains_key("referer"));
    assert_eq!(
        seen[0].1.get("x-privacy-shield").map(String::as_str),
        Some("enabled")
    );
}

#[test]
fn bitwarden_style_mv3_vault_session_clearing_and_restart_persistence() {
    let profile_dir = std::env::temp_dir().join(format!(
        "webext-rs-vault-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&profile_dir);

    let mut files = HashMap::new();
    files.insert(
        "manifest.json".into(),
        br#"{
            "manifest_version": 3,
            "name": "VaultPass MV3",
            "version": "1.0.0",
            "permissions": ["storage", "alarms", "contextMenus"],
            "background": { "service_worker": "sw.js" },
            "browser_specific_settings": { "gecko": { "id": "vaultpass@thirdparty.test" } }
        }"#
        .to_vec(),
    );
    files.insert(
        "sw.js".into(),
        br#"
            browser.runtime.onInstalled.addListener(() => {
                browser.contextMenus.create({ id: "autofill", title: "Autofill credentials" });
                browser.storage.local.set({ encryptedVault: "AES256:ciphertext" });
                browser.storage.session.set({ unlockedKey: "ephemeral-master-key" });
            });
            browser.alarms.onAlarm.addListener((alarm) => {
                if (alarm.name === "auto-lock") {
                    browser.storage.session.clear();
                }
            });
        "#
        .to_vec(),
    );

    let pkg = ExtensionPackage::from_files(files, None).unwrap();

    // Custom minimal single-threaded host using FileStorageHost directly!
    struct DiskHost {
        storage: FileStorageHost,
    }
    #[async_trait::async_trait(?Send)]
    impl webext_host::RuntimeHost for DiskHost {
        async fn browser_info(&self) -> webext_core::WebExtResult<webext_core::api::runtime::BrowserInfo> {
            Ok(webext_core::api::runtime::BrowserInfo {
                name: "DiskBrowser".into(),
                vendor: "webext-rs".into(),
                version: "1.0".into(),
                build_id: "1".into(),
            })
        }
        async fn open_options_page(
            &self,
            _: &webext_core::ExtensionId,
            _: &str,
            _: bool,
        ) -> webext_core::WebExtResult<()> {
            Ok(())
        }
    }
    #[async_trait::async_trait(?Send)]
    impl webext_host::EventSink for DiskHost {
        async fn dispatch_event(&self, _: webext_core::EventPacket) -> webext_core::WebExtResult<()> {
            Ok(())
        }
    }
    #[async_trait::async_trait(?Send)]
    impl webext_host::MenusHost for DiskHost {
        async fn create(
            &self,
            _: &webext_core::ExtensionId,
            props: webext_core::api::menus::CreateMenuProperties,
        ) -> webext_core::WebExtResult<webext_core::MenuItemId> {
            Ok(props.id.unwrap_or_else(|| webext_core::MenuItemId::from("m1")))
        }
        async fn update(
            &self,
            _: &webext_core::ExtensionId,
            _: webext_core::MenuItemId,
            _: webext_core::api::menus::UpdateMenuProperties,
        ) -> webext_core::WebExtResult<()> {
            Ok(())
        }
        async fn remove(
            &self,
            _: &webext_core::ExtensionId,
            _: webext_core::MenuItemId,
        ) -> webext_core::WebExtResult<()> {
            Ok(())
        }
        async fn remove_all(&self, _: &webext_core::ExtensionId) -> webext_core::WebExtResult<()> {
            Ok(())
        }
    }
    impl webext_host::BrowserHost for DiskHost {
        fn runtime(&self) -> &dyn webext_host::RuntimeHost {
            self
        }
        fn event_sink(&self) -> &dyn webext_host::EventSink {
            self
        }
        fn storage(&self) -> Option<&dyn webext_host::StorageHost> {
            Some(&self.storage)
        }
        fn menus(&self) -> Option<&dyn webext_host::MenusHost> {
            Some(self)
        }
    }

    // Session 1: Install, verify session key + local vault, suspend, wake via auto-lock alarm
    let ext_id = {
        let host = DiskHost {
            storage: FileStorageHost::open(&profile_dir).unwrap(),
        };
        let registry = ExtensionRegistry::open(&profile_dir).unwrap();
        let runner = QuickJsExtensionRunner::new(host);

        let ext_id = block_on(runner.install_and_start_package(pkg, false)).unwrap();
        registry.save_manager(runner.manager()).unwrap();

        let bg = runner
            .get_realm(&CallerContext::background(ext_id.clone()).context_id)
            .unwrap();
        let before = block_on(runner.eval_async(
            &bg,
            r#"
                const loc = await browser.storage.local.get("encryptedVault");
                const ses = await browser.storage.session.get("unlockedKey");
                return { loc, ses };
            "#,
        ))
        .unwrap();
        assert_eq!(before["loc"]["encryptedVault"], "AES256:ciphertext");
        assert_eq!(before["ses"]["unlockedKey"], "ephemeral-master-key");

        // Suspend worker, then trigger auto-lock alarm -> wakes worker and clears session key!
        block_on(runner.suspend_background(&ext_id)).unwrap();
        block_on(runner.manager().notify_alarm_fired(
            &ext_id,
            Alarm {
                name: "auto-lock".into(),
                scheduled_time: 1000.0,
                period_in_minutes: None,
            },
        ))
        .unwrap();
        block_on(runner.pump_async()).unwrap();

        let bg_woken = runner
            .get_realm(&CallerContext::background(ext_id.clone()).context_id)
            .unwrap();
        let after_lock = block_on(runner.eval_async(
            &bg_woken,
            "return await browser.storage.session.get(null);",
        ))
        .unwrap();
        assert_eq!(after_lock, serde_json::json!({}));

        // Re-set session key before simulating full browser restart
        block_on(runner.eval_async(
            &bg_woken,
            r#"await browser.storage.session.set({ unlockedKey: "temp" });"#,
        ))
        .unwrap();

        ext_id
    };

    // Session 2: Fresh browser restart -> local vault persists, session key cleared!
    {
        let host2 = DiskHost {
            storage: FileStorageHost::open(&profile_dir).unwrap(),
        };
        let registry2 = ExtensionRegistry::open(&profile_dir).unwrap();
        let runner2 = QuickJsExtensionRunner::new(host2);
        assert_eq!(
            block_on(registry2.restore_into(runner2.manager())).unwrap(),
            1
        );

        let bg2 = block_on(runner2.start_background(&ext_id))
            .unwrap()
            .unwrap();
        let restored = block_on(runner2.eval_async(
            &bg2,
            r#"
                const loc = await browser.storage.local.get("encryptedVault");
                const ses = await browser.storage.session.get("unlockedKey");
                return { loc, ses };
            "#,
        ))
        .unwrap();
        assert_eq!(restored["loc"]["encryptedVault"], "AES256:ciphertext");
        assert!(restored["ses"].get("unlockedKey").is_none());
    }

    let _ = std::fs::remove_dir_all(&profile_dir);
}
