use async_trait::async_trait;
use futures_executor::block_on;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use webext_core::api::alarms::Alarm;
use webext_core::api::cookies::{Cookie, CookieChangeCause, CookieChangeInfo, SameSiteStatus};
use webext_core::api::dnr::RuleActionType;
use webext_core::api::menus::MenuOnClickData;
use webext_core::api::runtime::BrowserInfo;
use webext_core::api::web_request::{ResourceType, WebRequestDetails};
use webext_core::{
    CallerContext, CookieStoreId, ErrorCode, EventPacket, ExtensionId, FrameId, MenuItemId,
    NormalizedManifest, RpcRequest, TabId, WebExtResult, WindowId,
};
use webext_host::{BrowserHost, EventSink, RuntimeHost};
use webext_mock::MockBrowser;
use webext_runtime::{ExtensionManager, InstallOptions};

fn rpc(
    mgr: &ExtensionManager<MockBrowser>,
    caller: &CallerContext,
    method: &str,
    args: Value,
) -> webext_core::RpcResponse {
    block_on(mgr.dispatch_rpc(RpcRequest::new(1, method, args, caller.clone())))
}

#[test]
fn lifecycle_i18n_storage_and_messaging() {
    let browser = Arc::new(MockBrowser::new());
    browser.add_extension_asset(
        "demo@webext.test",
        "_locales/en/messages.json",
        r#"{
            "extTitle": { "message": "Demo Extension" },
            "hello": {
                "message": "Hello $NAME$!",
                "placeholders": { "name": { "content": "$1" } }
            }
        }"#,
    );
    let mgr = ExtensionManager::new(browser.clone());

    let manifest = r#"{
        "manifest_version": 3,
        "name": "__MSG_extTitle__",
        "version": "1.0.0",
        "default_locale": "en",
        "permissions": ["storage"],
        "options_ui": { "page": "options.html", "open_in_tab": true },
        "browser_specific_settings": { "gecko": { "id": "demo@webext.test" } }
    }"#;

    let ext_id = block_on(mgr.install_from_json(manifest, InstallOptions::default())).unwrap();
    assert_eq!(ext_id.as_str(), "demo@webext.test");

    // Verify runtime.onInstalled event fired
    let events = browser.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event, "runtime.onInstalled");
    assert_eq!(events[0].args[0]["reason"], "install");

    let bg = CallerContext::background(ext_id.clone());

    // runtime.*
    let url_resp = rpc(&mgr, &bg, "runtime.getURL", json!("popup.html"));
    assert_eq!(url_resp.result.unwrap(), "webext://demo@webext.test/popup.html");

    let info_resp = rpc(&mgr, &bg, "runtime.getBrowserInfo", Value::Null);
    assert_eq!(info_resp.result.unwrap()["name"], "MockBrowser");

    assert!(rpc(&mgr, &bg, "runtime.openOptionsPage", Value::Null).is_ok());
    assert_eq!(browser.opened_options_pages.read().unwrap().len(), 1);

    // i18n.*
    let msg_resp = rpc(
        &mgr,
        &bg,
        "i18n.getMessage",
        json!({ "messageName": "hello", "substitutions": ["Rust"] }),
    );
    assert_eq!(msg_resp.result.unwrap(), "Hello Rust!");

    let id_msg = rpc(
        &mgr,
        &bg,
        "i18n.getMessage",
        json!({ "messageName": "@@extension_id" }),
    );
    assert_eq!(id_msg.result.unwrap(), "demo@webext.test");

    // storage.* (local, sync, managed read-only, onChanged)
    assert!(rpc(
        &mgr,
        &bg,
        "storage.local.set",
        json!({ "theme": "dark", "count": 3 })
    )
    .is_ok());
    let storage_events = browser.take_events();
    assert_eq!(storage_events.len(), 1);
    assert_eq!(storage_events[0].event, "storage.onChanged");
    assert_eq!(storage_events[0].args[1], "local");

    let got = rpc(&mgr, &bg, "storage.local.get", json!({ "theme": "light", "missing": 42 }));
    let obj = got.result.unwrap();
    assert_eq!(obj["theme"], "dark");
    assert_eq!(obj["missing"], 42);

    let bytes = rpc(&mgr, &bg, "storage.local.getBytesInUse", Value::Null);
    assert!(bytes.result.unwrap().as_u64().unwrap() > 0);

    // Managed storage is read-only
    let mut managed = HashMap::new();
    managed.insert("enterprisePolicy".into(), json!(true));
    browser.seed_managed_storage(ext_id.clone(), managed);
    assert_eq!(
        rpc(&mgr, &bg, "storage.managed.get", json!("enterprisePolicy"))
            .result
            .unwrap()["enterprisePolicy"],
        true
    );
    let managed_err = rpc(&mgr, &bg, "storage.managed.set", json!({ "a": 1 }));
    assert_eq!(managed_err.error.unwrap().code, ErrorCode::PermissionDenied);

    // Long-lived runtime Port messaging
    let cs = CallerContext::content_script(
        ext_id.clone(),
        TabId(1),
        FrameId::TOP_LEVEL,
        "https://example.com/page",
    );
    let port_resp = rpc(
        &mgr,
        &cs,
        "runtime.connect",
        json!({ "connectInfo": { "name": "content-channel" } }),
    );
    let port_id = port_resp.result.unwrap()["portId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(rpc(
        &mgr,
        &cs,
        "runtime.portPostMessage",
        json!({ "portId": port_id, "message": { "ping": true } })
    )
    .is_ok());
    assert!(rpc(
        &mgr,
        &cs,
        "runtime.portDisconnect",
        json!({ "portId": port_id })
    )
    .is_ok());
    let port_events = browser.take_events();
    assert!(port_events.iter().any(|e| e.event == "runtime.onConnect"));
    assert!(port_events.iter().any(|e| e.event == "runtime.onPortMessage"));
    assert!(port_events.iter().any(|e| e.event == "runtime.onPortDisconnect"));

    // Disable rejects RPCs; enable restores; update bumps version
    mgr.disable(&ext_id).unwrap();
    let disabled_resp = rpc(&mgr, &bg, "runtime.getManifest", Value::Null);
    assert_eq!(disabled_resp.error.unwrap().code, ErrorCode::ExtensionDisabled);

    mgr.enable(&ext_id).unwrap();
    let v2 = NormalizedManifest::parse_json(
        r#"{
            "manifest_version": 3,
            "name": "Demo",
            "version": "2.0.0",
            "permissions": ["storage"]
        }"#,
    )
    .unwrap();
    block_on(mgr.update(&ext_id, v2)).unwrap();
    let update_events = browser.take_events();
    assert_eq!(update_events[0].args[0]["reason"], "update");
    assert_eq!(update_events[0].args[0]["previousVersion"], "1.0.0");

    block_on(mgr.uninstall(&ext_id)).unwrap();
    assert!(mgr.get_extension(&ext_id).is_none());
}

#[test]
fn security_context_restrictions_permissions_and_active_tab() {
    let browser = Arc::new(MockBrowser::new());
    let mgr = ExtensionManager::new(browser.clone());

    let manifest = r#"{
        "manifest_version": 3,
        "name": "Secure Ext",
        "version": "1.0.0",
        "permissions": ["storage", "activeTab", "scripting"],
        "optional_permissions": ["bookmarks"],
        "optional_host_permissions": ["https://*.rust-lang.org/*"]
    }"#;
    let ext_id = block_on(mgr.install_from_json(manifest, InstallOptions::default())).unwrap();
    let bg = CallerContext::background(ext_id.clone());
    let cs = CallerContext::content_script(
        ext_id.clone(),
        TabId(1),
        FrameId::TOP_LEVEL,
        "https://example.org/",
    );

    // Content script cannot call privileged APIs
    let cs_err = rpc(&mgr, &cs, "tabs.query", json!({}));
    assert_eq!(cs_err.error.unwrap().code, ErrorCode::ContextNotAllowed);
    // But content script CAN call storage.*
    assert!(rpc(&mgr, &cs, "storage.local.get", Value::Null).is_ok());

    // Create a tab; extension lacks `tabs` and host permission -> url/title redacted!
    let created = rpc(
        &mgr,
        &bg,
        "tabs.create",
        json!({ "url": "https://example.org/secret" }),
    )
    .result
    .unwrap();
    let tab_id = TabId(created["id"].as_i64().unwrap());
    assert!(created.get("url").is_none());

    // scripting.executeScript fails before activeTab grant
    let exec_denied = rpc(
        &mgr,
        &bg,
        "scripting.executeScript",
        json!({
            "target": { "tabId": tab_id },
            "files": ["inject.js"]
        }),
    );
    assert_eq!(
        exec_denied.error.unwrap().code,
        ErrorCode::HostPermissionDenied
    );

    // Simulate user clicking the toolbar action -> grants activeTab for tab_id!
    let raw_tab = block_on(webext_host::TabsHost::get(browser.as_ref(), tab_id)).unwrap();
    block_on(mgr.notify_action_clicked(&ext_id, &raw_tab)).unwrap();

    // Now scripting.executeScript succeeds on that tab!
    let exec_ok = rpc(
        &mgr,
        &bg,
        "scripting.executeScript",
        json!({
            "target": { "tabId": tab_id },
            "files": ["inject.js"]
        }),
    );
    assert!(exec_ok.is_ok());
    assert_eq!(browser.executed_scripts.read().unwrap().len(), 1);

    // Optional permissions workflow: bookmarks initially denied
    assert_eq!(
        rpc(&mgr, &bg, "bookmarks.getTree", Value::Null)
            .error
            .unwrap()
            .code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        rpc(
            &mgr,
            &bg,
            "permissions.request",
            json!({ "permissions": ["bookmarks"], "origins": ["https://*.rust-lang.org/*"] })
        )
        .result
        .unwrap(),
        true
    );
    assert!(rpc(&mgr, &bg, "bookmarks.getTree", Value::Null).is_ok());

    // Undeclared optional permission cannot be requested
    let undeclared = rpc(
        &mgr,
        &bg,
        "permissions.request",
        json!({ "permissions": ["history"] }),
    );
    assert_eq!(undeclared.error.unwrap().code, ErrorCode::PermissionDenied);

    // Revoke optional permission -> bookmarks denied again
    assert_eq!(
        rpc(
            &mgr,
            &bg,
            "permissions.remove",
            json!({ "permissions": ["bookmarks"] })
        )
        .result
        .unwrap(),
        true
    );
    assert_eq!(
        rpc(&mgr, &bg, "bookmarks.getTree", Value::Null)
            .error
            .unwrap()
            .code,
        ErrorCode::PermissionDenied
    );
}

#[test]
fn browser_ui_tabs_windows_action_menus_bookmarks_history() {
    let browser = Arc::new(MockBrowser::new());
    let mgr = ExtensionManager::new(browser.clone());

    // MV2 manifest using browser_action, contextMenus, tabs, bookmarks, history
    let mv2 = r#"{
        "manifest_version": 2,
        "name": "Power UI Ext",
        "version": "1.0.0",
        "permissions": ["tabs", "contextMenus", "bookmarks", "history", "<all_urls>"],
        "browser_action": { "default_title": "Power UI" }
    }"#;
    let ext_id = block_on(mgr.install_from_json(mv2, InstallOptions::default())).unwrap();
    let bg = CallerContext::background(ext_id.clone());

    // Windows & Tabs
    let win = rpc(
        &mgr,
        &bg,
        "windows.create",
        json!({ "url": ["https://a.example.com/", "https://b.example.com/"] }),
    )
    .result
    .unwrap();
    let win_id = WindowId(win["id"].as_i64().unwrap());
    assert_eq!(win["tabs"].as_array().unwrap().len(), 2);

    let tabs = rpc(&mgr, &bg, "tabs.query", json!({ "windowId": win_id }))
        .result
        .unwrap();
    assert_eq!(tabs.as_array().unwrap().len(), 2);
    let first_tab_id = TabId(tabs[0]["id"].as_i64().unwrap());
    assert_eq!(tabs[0]["url"], "https://a.example.com/");

    // MV2 tabs.executeScript + tabs.insertCSS bridge -> ScriptingHost
    let mv2_exec = rpc(
        &mgr,
        &bg,
        "tabs.executeScript",
        json!({ "tabId": first_tab_id, "details": { "code": "document.title" } }),
    );
    assert!(mv2_exec.is_ok());
    assert!(rpc(
        &mgr,
        &bg,
        "tabs.insertCSS",
        json!({ "tabId": first_tab_id, "details": { "code": "body { color: red; }" } })
    )
    .is_ok());
    assert_eq!(browser.injected_css.read().unwrap().len(), 1);

    // Unified browserAction (MV2) & action (MV3) share ActionHost
    assert!(rpc(
        &mgr,
        &bg,
        "browserAction.setBadgeText",
        json!({ "text": "99+" })
    )
    .is_ok());
    assert_eq!(
        rpc(&mgr, &bg, "action.getBadgeText", json!({}))
            .result
            .unwrap(),
        "99+"
    );

    // Menus / contextMenus
    let menu_id = rpc(
        &mgr,
        &bg,
        "contextMenus.create",
        json!({ "id": "search-sel", "title": "Search '%s'", "contexts": ["selection"] }),
    )
    .result
    .unwrap();
    assert_eq!(menu_id, "search-sel");
    block_on(mgr.notify_menu_clicked(
        &ext_id,
        MenuOnClickData {
            menu_item_id: MenuItemId::from("search-sel"),
            parent_menu_item_id: None,
            media_type: None,
            link_url: None,
            src_url: None,
            page_url: Some("https://a.example.com/".into()),
            frame_url: None,
            frame_id: Some(FrameId::TOP_LEVEL),
            selection_text: Some("webext".into()),
            editable: false,
            was_checked: None,
            checked: None,
        },
        None,
    ))
    .unwrap();
    let menu_events = browser.take_events();
    assert!(menu_events.iter().any(|e| e.event == "contextMenus.onClicked"));
    assert!(menu_events.iter().any(|e| e.event == "menus.onClicked"));

    // Bookmarks
    let folder = rpc(&mgr, &bg, "bookmarks.create", json!({ "title": "Rust Links" }))
        .result
        .unwrap();
    let folder_id = folder["id"].as_str().unwrap().to_owned();
    let bm = rpc(
        &mgr,
        &bg,
        "bookmarks.create",
        json!({ "parentId": folder_id, "title": "Rust Lang", "url": "https://www.rust-lang.org/" }),
    )
    .result
    .unwrap();
    assert_eq!(bm["title"], "Rust Lang");
    let found = rpc(&mgr, &bg, "bookmarks.search", json!("rust"))
        .result
        .unwrap();
    assert_eq!(found.as_array().unwrap().len(), 2);

    // History
    assert!(rpc(
        &mgr,
        &bg,
        "history.addUrl",
        json!({ "url": "https://crates.io/", "title": "crates.io" })
    )
    .is_ok());
    let hist = rpc(&mgr, &bg, "history.search", json!({ "text": "crates" }))
        .result
        .unwrap();
    assert_eq!(hist.as_array().unwrap().len(), 1);
    let visits = rpc(
        &mgr,
        &bg,
        "history.getVisits",
        json!({ "url": "https://crates.io/" }),
    )
    .result
    .unwrap();
    assert_eq!(visits.as_array().unwrap().len(), 1);
}

#[test]
fn content_scripts_dnr_webrequest_cookies_and_alarms() {
    let browser = Arc::new(MockBrowser::new());
    browser.add_extension_asset(
        "net@webext.test",
        "rules/ads.json",
        r#"[
            {
                "id": 1,
                "priority": 1,
                "action": { "type": "block" },
                "condition": { "urlFilter": "||tracker.example^", "resourceTypes": ["script"] }
            }
        ]"#,
    );
    let mgr = ExtensionManager::new(browser.clone());

    let manifest = r#"{
        "manifest_version": 3,
        "name": "Net Guard",
        "version": "1.0.0",
        "browser_specific_settings": { "gecko": { "id": "net@webext.test" } },
        "permissions": ["declarativeNetRequest", "webRequest", "webRequestBlocking", "cookies", "alarms", "scripting"],
        "host_permissions": ["https://*.allowed.test/*"],
        "content_scripts": [
            {
                "matches": ["https://*.allowed.test/*"],
                "exclude_matches": ["https://admin.allowed.test/*"],
                "js": ["content.js"],
                "run_at": "document_end"
            }
        ],
        "web_accessible_resources": [
            {
                "resources": ["injected/*.js"],
                "matches": ["https://*.allowed.test/*"]
            }
        ],
        "declarative_net_request": {
            "rule_resources": [
                { "id": "ads", "enabled": true, "path": "rules/ads.json" }
            ]
        }
    }"#;
    let ext_id = block_on(mgr.install_from_json(manifest, InstallOptions::default())).unwrap();
    let bg = CallerContext::background(ext_id.clone());

    // Content script matching & web_accessible_resources
    assert_eq!(
        mgr.matching_content_scripts("https://app.allowed.test/home")
            .len(),
        1
    );
    assert_eq!(
        mgr.matching_content_scripts("https://admin.allowed.test/panel")
            .len(),
        0
    );
    assert!(mgr.is_web_accessible(
        &ext_id,
        "injected/helper.js",
        "https://app.allowed.test/home"
    ));
    assert!(!mgr.is_web_accessible(
        &ext_id,
        "injected/helper.js",
        "https://evil.other.test/"
    ));

    // Static DNR rule auto-loaded from assets + dynamic rule added via RPC
    let req_blocked = WebRequestDetails {
        request_id: "req-1".into(),
        url: "https://cdn.tracker.example/pixel.js".into(),
        method: "GET".into(),
        frame_id: FrameId::TOP_LEVEL,
        parent_frame_id: FrameId(-1),
        tab_id: TabId(1),
        resource_type: ResourceType::Script,
        time_stamp: 100,
        initiator: Some("https://app.allowed.test".into()),
        status_code: None,
        request_headers: None,
        response_headers: None,
    };
    let outcome = mgr.evaluate_dnr(&req_blocked).unwrap();
    assert_eq!(outcome.action.action_type, RuleActionType::Block);

    // Add higher-priority dynamic redirect rule
    assert!(rpc(
        &mgr,
        &bg,
        "declarativeNetRequest.updateDynamicRules",
        json!({
            "addRules": [{
                "id": 10,
                "priority": 5,
                "action": { "type": "redirect", "redirect": { "url": "https://safe.local/noop.js" } },
                "condition": { "urlFilter": "||cdn.tracker.example/pixel.js" }
            }]
        })
    )
    .is_ok());
    let redirected = mgr.evaluate_dnr(&req_blocked).unwrap();
    assert_eq!(redirected.action.action_type, RuleActionType::Redirect);
    assert_eq!(
        redirected.resolved_redirect_url.as_deref(),
        Some("https://safe.local/noop.js")
    );

    // webRequest listener registration
    assert!(rpc(
        &mgr,
        &bg,
        "webRequest.addListener",
        json!({
            "listenerId": "l1",
            "stage": "onBeforeRequest",
            "filter": { "urls": ["<all_urls>"] },
            "extraInfoSpec": ["blocking"]
        })
    )
    .is_ok());
    assert_eq!(browser.web_request_listener_count(), 1);

    // Cookies with host-permission enforcement
    assert!(rpc(
        &mgr,
        &bg,
        "cookies.set",
        json!({ "url": "https://app.allowed.test/", "name": "sid", "value": "abc123" })
    )
    .is_ok());
    let denied_cookie = rpc(
        &mgr,
        &bg,
        "cookies.set",
        json!({ "url": "https://forbidden.other.test/", "name": "sid", "value": "x" }),
    );
    assert_eq!(
        denied_cookie.error.unwrap().code,
        ErrorCode::HostPermissionDenied
    );
    let got_cookie = rpc(
        &mgr,
        &bg,
        "cookies.get",
        json!({ "url": "https://app.allowed.test/", "name": "sid" }),
    )
    .result
    .unwrap();
    assert_eq!(got_cookie["value"], "abc123");

    // Cookie change notification filtered by host permissions
    browser.take_events();
    block_on(mgr.notify_cookie_changed(CookieChangeInfo {
        removed: false,
        cause: CookieChangeCause::Explicit,
        cookie: Cookie {
            name: "sid".into(),
            value: "xyz".into(),
            domain: "app.allowed.test".into(),
            host_only: true,
            path: "/".into(),
            secure: true,
            http_only: false,
            same_site: SameSiteStatus::Lax,
            session: true,
            expiration_date: None,
            store_id: CookieStoreId::default(),
        },
    }))
    .unwrap();
    assert_eq!(browser.take_events().len(), 1);

    // Alarms
    let alarm = rpc(
        &mgr,
        &bg,
        "alarms.create",
        json!({ "name": "sync-rules", "alarmInfo": { "delayInMinutes": 5.0, "periodInMinutes": 30.0 } }),
    )
    .result
    .unwrap();
    assert_eq!(alarm["name"], "sync-rules");
    block_on(mgr.notify_alarm_fired(
        &ext_id,
        Alarm {
            name: "sync-rules".into(),
            scheduled_time: 1_700_000_300_000.0,
            period_in_minutes: Some(30.0),
        },
    ))
    .unwrap();
    assert!(browser
        .take_events()
        .iter()
        .any(|e| e.event == "alarms.onAlarm"));
}

#[test]
fn minimal_browser_host_and_js_bridge_shim() {
    /// Demonstrates the smallest possible browser engine integration: only `RuntimeHost` + `EventSink`!
    struct MinimalBrowser;

    #[async_trait(?Send)]
    impl RuntimeHost for MinimalBrowser {
        async fn browser_info(&self) -> WebExtResult<BrowserInfo> {
            Ok(BrowserInfo {
                name: "TinyEngine".into(),
                vendor: "Example".into(),
                version: "0.1".into(),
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
    impl EventSink for MinimalBrowser {
        async fn dispatch_event(&self, _event: EventPacket) -> WebExtResult<()> {
            Ok(())
        }
    }

    impl BrowserHost for MinimalBrowser {
        fn runtime(&self) -> &dyn RuntimeHost {
            self
        }

        fn event_sink(&self) -> &dyn EventSink {
            self
        }
    }

    let mgr = ExtensionManager::new(Arc::new(MinimalBrowser));
    let ext_id = block_on(mgr.install_from_json(
        r#"{ "manifest_version": 3, "name": "Mini", "version": "0.1", "permissions": ["bookmarks"] }"#,
        InstallOptions::default(),
    ))
    .unwrap();
    let bg = CallerContext::background(ext_id);

    // JSON-string RPC entry point works out of the box
    let req_json = serde_json::to_string(&RpcRequest::new(
        7,
        "runtime.getBrowserInfo",
        Value::Null,
        bg.clone(),
    ))
    .unwrap();
    let resp_json = block_on(mgr.dispatch_rpc_json(&req_json));
    let resp: webext_core::RpcResponse = serde_json::from_str(&resp_json).unwrap();
    assert_eq!(resp.request_id, 7);
    assert_eq!(resp.result.unwrap()["name"], "TinyEngine");

    // Unimplemented subsystem returns clean UnsupportedApi error
    let unsupported = block_on(mgr.dispatch_rpc(RpcRequest::new(
        8,
        "bookmarks.getTree",
        Value::Null,
        bg.clone(),
    )));
    assert_eq!(
        unsupported.error.unwrap().code,
        ErrorCode::UnsupportedApi
    );

    // JS bridge shim exposes both `browser` and `chrome` over `__webext_invoke`
    let shim = mgr.generate_js_shim(bg);
    assert!(shim.contains("global.browser = browserApi"));
    assert!(shim.contains("global.chrome = wrapChromeCallbackProxy"));
    assert!(shim.contains("__webext_invoke"));
    assert!(shim.contains("__webext_dispatch_event"));
}
