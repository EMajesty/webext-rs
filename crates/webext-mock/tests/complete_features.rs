use async_trait::async_trait;
use futures_executor::block_on;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use webext_core::api::commands::CommandInfo;
use webext_core::api::dnr::DnrEngine;
use webext_core::api::downloads::{DownloadItem, DownloadState};
use webext_core::api::web_navigation::{FrameDetails, NavigationDetails, NavigationEventType};
use webext_core::api::web_request::{
    merge_blocking_responses, BlockingResponse, HttpHeader, ResourceType, WebRequestDetails,
    WebRequestStage,
};
use webext_core::{
    CallerContext, ErrorCode, EventPacket, ExtensionId, ExtensionPackage, FrameId, RpcRequest,
    TabId, WebExtResult,
};
use webext_host::{BrowserHost, EventSink, RuntimeHost};
use webext_mock::MockBrowser;
use webext_runtime::{ExtensionManager, ExtensionState, InstallOptions, RuntimeSnapshot};

fn rpc<H: BrowserHost>(
    mgr: &ExtensionManager<H>,
    caller: &CallerContext,
    method: &str,
    args: Value,
) -> webext_core::RpcResponse {
    block_on(mgr.dispatch_rpc(RpcRequest::new(1, method, args, caller.clone())))
}

#[test]
fn package_install_unpacked_dir_and_protocol_url_resolver() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "webext-rs-test-pkg-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(tmp_dir.join("_locales/en")).unwrap();
    std::fs::create_dir_all(tmp_dir.join("assets")).unwrap();

    std::fs::write(
        tmp_dir.join("manifest.json"),
        r#"{
            "manifest_version": 3,
            "name": "__MSG_appName__",
            "description": "__MSG_appDesc__",
            "version": "1.2.3",
            "default_locale": "en",
            "background": { "service_worker": "sw.js" },
            "web_accessible_resources": [
                {
                    "resources": ["assets/*.css"],
                    "matches": ["https://*.trusted.example/*"]
                }
            ],
            "browser_specific_settings": { "gecko": { "id": "pkg-test@webext.local" } }
        }"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("_locales/en/messages.json"),
        r#"{
            "appName": { "message": "Localized Pack" },
            "appDesc": { "message": "Loaded from disk" }
        }"#,
    )
    .unwrap();
    std::fs::write(tmp_dir.join("sw.js"), "self.addEventListener('install', () => {});").unwrap();
    std::fs::write(tmp_dir.join("assets/theme.css"), "body { background: #111; }").unwrap();
    std::fs::write(tmp_dir.join("assets/private.js"), "const secret = 1;").unwrap();

    let pkg = ExtensionPackage::from_dir(&tmp_dir).unwrap();
    assert!(pkg.validate_manifest_assets().is_empty());

    let browser = Arc::new(MockBrowser::new());
    let mgr = ExtensionManager::new(browser);
    let ext_id = block_on(mgr.install_package(pkg, false)).unwrap();

    // Manifest fields were auto-localized during install
    let loaded = mgr.get_extension(&ext_id).unwrap();
    assert_eq!(loaded.manifest.name, "Localized Pack");
    assert_eq!(
        loaded.manifest.description.as_deref(),
        Some("Loaded from disk")
    );

    // Same-origin extension page can fetch any asset
    let own_js = block_on(mgr.resolve_extension_url(
        "webext://pkg-test@webext.local/assets/private.js",
        Some("webext://pkg-test@webext.local/popup.html"),
    ))
    .unwrap();
    assert_eq!(own_js.mime_type, "application/javascript; charset=utf-8");
    assert_eq!(own_js.bytes, b"const secret = 1;");

    // Trusted web origin can fetch web-accessible CSS
    let css = block_on(mgr.resolve_extension_url(
        "webext://pkg-test@webext.local/assets/theme.css",
        Some("https://app.trusted.example/index.html"),
    ))
    .unwrap();
    assert_eq!(css.mime_type, "text/css; charset=utf-8");
    assert_eq!(css.bytes, b"body { background: #111; }");

    // Untrusted web origin is denied
    let denied_origin = block_on(mgr.resolve_extension_url(
        "webext://pkg-test@webext.local/assets/theme.css",
        Some("https://untrusted.other/page"),
    ));
    assert_eq!(
        denied_origin.unwrap_err().code(),
        ErrorCode::HostPermissionDenied
    );

    // Non-web-accessible asset denied even on trusted origin
    let denied_private = block_on(mgr.resolve_extension_url(
        "webext://pkg-test@webext.local/assets/private.js",
        Some("https://app.trusted.example/index.html"),
    ));
    assert_eq!(
        denied_private.unwrap_err().code(),
        ErrorCode::HostPermissionDenied
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn async_request_response_messaging_round_trip() {
    /// Custom BrowserHost whose EventSink simulates a live JS listener calling `sendResponse`.
    struct EchoResponderHost {
        manager: OnceLock<Arc<ExtensionManager<EchoResponderHost>>>,
    }

    #[async_trait(?Send)]
    impl RuntimeHost for EchoResponderHost {
        async fn browser_info(&self) -> WebExtResult<webext_core::api::runtime::BrowserInfo> {
            Ok(webext_core::api::runtime::BrowserInfo {
                name: "EchoHost".into(),
                vendor: "test".into(),
                version: "1".into(),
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
    impl EventSink for EchoResponderHost {
        async fn dispatch_event(&self, event: EventPacket) -> WebExtResult<()> {
            if event.event == "runtime.onMessage" && event.args.len() >= 3 {
                if let Some(msg_id) = event.args[2].get("messageId").and_then(Value::as_u64) {
                    let mgr = self.manager.get().unwrap().clone();
                    let ext_id = event.extension_id.clone();
                    let payload = event.args[0].clone();
                    // Simulate another JS realm replying asynchronously via `runtime.messageResponse`
                    std::thread::spawn(move || {
                        let responder = CallerContext::background(ext_id);
                        let reply = json!({ "echoed": payload, "status": "ok" });
                        let _ = block_on(mgr.dispatch_rpc(RpcRequest::new(
                            99,
                            "runtime.messageResponse",
                            json!({ "messageId": msg_id, "response": reply }),
                            responder,
                        )));
                    });
                }
            }
            Ok(())
        }
    }

    impl BrowserHost for EchoResponderHost {
        fn runtime(&self) -> &dyn RuntimeHost {
            self
        }

        fn event_sink(&self) -> &dyn EventSink {
            self
        }
    }

    let host = Arc::new(EchoResponderHost {
        manager: OnceLock::new(),
    });
    let mgr = Arc::new(ExtensionManager::new(host.clone()));
    let _ = host.manager.set(mgr.clone());

    let ext_id = block_on(mgr.install_from_json(
        r#"{ "manifest_version": 3, "name": "Echo", "version": "1.0" }"#,
        InstallOptions::default(),
    ))
    .unwrap();

    let cs = CallerContext::content_script(
        ext_id,
        TabId(1),
        FrameId::TOP_LEVEL,
        "https://example.com/",
    );
    let resp = rpc(
        &mgr,
        &cs,
        "runtime.sendMessage",
        json!({ "message": { "cmd": "ping", "n": 42 }, "expectResponse": true }),
    );
    let val = resp.result.unwrap();
    assert_eq!(val["status"], "ok");
    assert_eq!(val["echoed"]["cmd"], "ping");
    assert_eq!(val["echoed"]["n"], 42);
}

#[test]
fn storage_quota_enforcement() {
    let browser = Arc::new(MockBrowser::new());
    let mgr = ExtensionManager::new(browser);
    let ext_id = block_on(mgr.install_from_json(
        r#"{ "manifest_version": 3, "name": "QuotaTest", "version": "1.0", "permissions": ["storage"] }"#,
        InstallOptions::default(),
    ))
    .unwrap();
    let bg = CallerContext::background(ext_id);

    // sync per-item quota is 8192 bytes -> 9000-char string must fail with QuotaExceeded
    let big = "x".repeat(9000);
    let err = rpc(&mgr, &bg, "storage.sync.set", json!({ "bigKey": big }));
    assert_eq!(err.error.unwrap().code, ErrorCode::QuotaExceeded);

    // Smaller item succeeds
    assert!(rpc(&mgr, &bg, "storage.sync.set", json!({ "small": "ok" })).is_ok());
}

#[test]
fn dnr_header_modifications_and_web_request_pipeline() {
    let browser = Arc::new(MockBrowser::new());
    let mgr = ExtensionManager::new(browser);
    let ext_id = block_on(mgr.install_from_json(
        r#"{
            "manifest_version": 3,
            "name": "HeaderMod",
            "version": "1.0",
            "permissions": ["declarativeNetRequest", "webRequest", "webRequestBlocking"],
            "host_permissions": ["https://*.api.test/*"]
        }"#,
        InstallOptions::default(),
    ))
    .unwrap();
    let bg = CallerContext::background(ext_id);

    // Add two ModifyHeaders rules
    assert!(rpc(
        &mgr,
        &bg,
        "declarativeNetRequest.updateDynamicRules",
        json!({
            "addRules": [{
                "id": 1,
                "priority": 2,
                "action": {
                    "type": "modifyHeaders",
                    "requestHeaders": [
                        { "header": "X-Tracker", "operation": "remove" },
                        { "header": "X-Privacy", "operation": "set", "value": "strict" },
                        { "header": "X-Tag", "operation": "append", "value": "webext" }
                    ]
                },
                "condition": { "urlFilter": "||api.test/" }
            }]
        })
    )
    .is_ok());

    let req = WebRequestDetails {
        request_id: "r1".into(),
        url: "https://v1.api.test/data".into(),
        method: "GET".into(),
        frame_id: FrameId::TOP_LEVEL,
        parent_frame_id: FrameId(-1),
        tab_id: TabId(1),
        resource_type: ResourceType::Xmlhttprequest,
        time_stamp: 1,
        initiator: None,
        status_code: None,
        request_headers: None,
        response_headers: None,
    };

    let eval = mgr.evaluate_dnr_full(&req);
    assert!(eval.primary_action.is_none());
    assert_eq!(eval.request_headers.len(), 3);

    let mut headers = vec![
        HttpHeader {
            name: "x-tracker".into(),
            value: Some("123".into()),
            binary_value: None,
        },
        HttpHeader {
            name: "X-Privacy".into(),
            value: Some("loose".into()),
            binary_value: None,
        },
        HttpHeader {
            name: "X-Tag".into(),
            value: Some("orig".into()),
            binary_value: None,
        },
    ];
    DnrEngine::apply_header_modifications(&mut headers, &eval.request_headers);
    assert!(!headers.iter().any(|h| h.name.eq_ignore_ascii_case("x-tracker")));
    assert_eq!(
        headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("x-privacy"))
            .and_then(|h| h.value.as_deref()),
        Some("strict")
    );
    assert_eq!(
        headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case("x-tag"))
            .count(),
        2
    );

    // Register webRequest listener and match against request
    assert!(rpc(
        &mgr,
        &bg,
        "webRequest.addListener",
        json!({
            "listenerId": "req-1",
            "stage": "onBeforeRequest",
            "filter": { "urls": ["https://*.api.test/*"], "types": ["xmlhttprequest"] },
            "extraInfoSpec": ["blocking"]
        })
    )
    .is_ok());
    let matched = mgr.matching_web_request_listeners(WebRequestStage::OnBeforeRequest, &req);
    assert_eq!(matched.len(), 1);

    // BlockingResponse merge precedence: cancel beats redirect
    let merged = merge_blocking_responses(&[
        BlockingResponse {
            redirect_url: Some("https://other.test/".into()),
            ..Default::default()
        },
        BlockingResponse {
            cancel: true,
            ..Default::default()
        },
    ]);
    assert!(merged.cancel);
    assert!(merged.redirect_url.is_none());
}

#[test]
fn extended_apis_navigation_commands_notifications_downloads_sidepanel_offscreen_management() {
    let browser = Arc::new(MockBrowser::new());
    let mgr = ExtensionManager::new(browser.clone());

    let manifest = r#"{
        "manifest_version": 3,
        "name": "Full Featured",
        "version": "3.0.0",
        "permissions": [
            "webNavigation",
            "notifications",
            "downloads",
            "sidePanel",
            "offscreen",
            "management",
            "activeTab",
            "scripting"
        ],
        "commands": {
            "toggle-feature": {
                "suggested_key": { "default": "Ctrl+Shift+Y" },
                "description": "Toggle main feature"
            }
        }
    }"#;
    let ext_id = block_on(mgr.install_from_json(manifest, InstallOptions::default())).unwrap();
    browser.set_commands(
        ext_id.clone(),
        vec![CommandInfo {
            name: "toggle-feature".into(),
            description: Some("Toggle main feature".into()),
            shortcut: Some("Ctrl+Shift+Y".into()),
        }],
    );
    let bg = CallerContext::background(ext_id.clone());

    // webNavigation
    let tab = rpc(&mgr, &bg, "tabs.create", json!({ "url": "https://site.test/" }))
        .result
        .unwrap();
    let tab_id = TabId(tab["id"].as_i64().unwrap());
    browser.set_tab_frames(
        tab_id,
        vec![
            FrameDetails {
                frame_id: FrameId::TOP_LEVEL,
                parent_frame_id: FrameId(-1),
                url: "https://site.test/".into(),
                error_occurred: false,
                document_id: Some("d0".into()),
            },
            FrameDetails {
                frame_id: FrameId(2),
                parent_frame_id: FrameId::TOP_LEVEL,
                url: "https://embed.site.test/frame".into(),
                error_occurred: false,
                document_id: Some("d2".into()),
            },
        ],
    );
    let frames = rpc(&mgr, &bg, "webNavigation.getAllFrames", json!({ "tabId": tab_id }))
        .result
        .unwrap();
    assert_eq!(frames.as_array().unwrap().len(), 2);
    block_on(mgr.notify_navigation_event(
        NavigationEventType::OnCompleted,
        NavigationDetails {
            tab_id,
            url: "https://site.test/".into(),
            frame_id: FrameId::TOP_LEVEL,
            parent_frame_id: FrameId(-1),
            time_stamp: 1000,
            transition_type: Some("typed".into()),
            error: None,
        },
    ))
    .unwrap();
    assert!(browser
        .take_events()
        .iter()
        .any(|e| e.event == "webNavigation.onCompleted"));

    // commands + activeTab grant via shortcut
    let cmds = rpc(&mgr, &bg, "commands.getAll", Value::Null).result.unwrap();
    assert_eq!(cmds[0]["name"], "toggle-feature");
    let raw_tab = block_on(webext_host::TabsHost::get(browser.as_ref(), tab_id)).unwrap();
    block_on(mgr.notify_command(&ext_id, "toggle-feature", Some(&raw_tab))).unwrap();
    // Now scripting.executeScript succeeds thanks to activeTab grant from command!
    assert!(rpc(
        &mgr,
        &bg,
        "scripting.executeScript",
        json!({ "target": { "tabId": tab_id }, "files": ["run.js"] })
    )
    .is_ok());

    // notifications
    let nid = rpc(
        &mgr,
        &bg,
        "notifications.create",
        json!({ "options": { "type": "basic", "title": "Hi", "message": "Done!" } }),
    )
    .result
    .unwrap();
    let nid_str = nid.as_str().unwrap();
    assert_eq!(
        rpc(&mgr, &bg, "notifications.getAll", Value::Null)
            .result
            .unwrap()[nid_str],
        true
    );
    block_on(mgr.notify_notification_clicked(&ext_id, nid_str)).unwrap();
    assert!(browser
        .take_events()
        .iter()
        .any(|e| e.event == "notifications.onClicked"));
    assert_eq!(
        rpc(&mgr, &bg, "notifications.clear", json!(nid_str))
            .result
            .unwrap(),
        true
    );

    // downloads
    let dl_id = rpc(
        &mgr,
        &bg,
        "downloads.download",
        json!({ "url": "https://cdn.test/archive.tar.gz", "filename": "archive.tar.gz" }),
    )
    .result
    .unwrap()
    .as_i64()
    .unwrap();
    assert!(rpc(&mgr, &bg, "downloads.pause", json!(dl_id)).is_ok());
    let found_dl = rpc(&mgr, &bg, "downloads.search", json!({ "id": dl_id }))
        .result
        .unwrap();
    assert_eq!(found_dl[0]["paused"], true);
    assert!(rpc(&mgr, &bg, "downloads.cancel", json!(dl_id)).is_ok());
    block_on(mgr.notify_download_created(&DownloadItem {
        id: dl_id,
        url: "https://cdn.test/archive.tar.gz".into(),
        final_url: None,
        filename: "archive.tar.gz".into(),
        mime: None,
        start_time: "0".into(),
        end_time: None,
        state: DownloadState::InProgress,
        paused: false,
        bytes_received: 0,
        total_bytes: 100,
        incognito: false,
        error: None,
    }))
    .unwrap();
    assert!(browser
        .take_events()
        .iter()
        .any(|e| e.event == "downloads.onCreated"));

    // sidePanel
    assert!(rpc(
        &mgr,
        &bg,
        "sidePanel.setOptions",
        json!({ "path": "panel.html", "enabled": true })
    )
    .is_ok());
    assert_eq!(
        rpc(&mgr, &bg, "sidePanel.getOptions", json!({}))
            .result
            .unwrap()["path"],
        "panel.html"
    );
    assert!(rpc(
        &mgr,
        &bg,
        "sidePanel.setPanelBehavior",
        json!({ "openPanelOnActionClick": true })
    )
    .is_ok());
    assert!(rpc(&mgr, &bg, "sidePanel.open", json!({ "tabId": tab_id })).is_ok());
    assert_eq!(browser.opened_side_panels.read().unwrap().len(), 1);

    // offscreen
    assert_eq!(
        rpc(&mgr, &bg, "offscreen.hasDocument", Value::Null)
            .result
            .unwrap(),
        false
    );
    assert!(rpc(
        &mgr,
        &bg,
        "offscreen.createDocument",
        json!({
            "url": "offscreen.html",
            "reasons": ["DOM_PARSER"],
            "justification": "Parse HTML in MV3 service worker"
        })
    )
    .is_ok());
    assert_eq!(
        rpc(&mgr, &bg, "offscreen.hasDocument", Value::Null)
            .result
            .unwrap(),
        true
    );
    // Second offscreen document fails per spec
    assert!(rpc(
        &mgr,
        &bg,
        "offscreen.createDocument",
        json!({
            "url": "offscreen2.html",
            "reasons": ["AUDIO_PLAYBACK"],
            "justification": "Duplicate"
        })
    )
    .error
    .is_some());
    assert!(rpc(&mgr, &bg, "offscreen.closeDocument", Value::Null).is_ok());

    // management
    let self_info = rpc(&mgr, &bg, "management.getSelf", Value::Null)
        .result
        .unwrap();
    assert_eq!(self_info["name"], "Full Featured");
    let warnings = rpc(
        &mgr,
        &bg,
        "management.getPermissionWarningsByManifest",
        json!(r#"{ "manifest_version": 3, "name": "X", "version": "1", "permissions": ["tabs"], "host_permissions": ["<all_urls>"] }"#),
    )
    .result
    .unwrap();
    assert_eq!(warnings.as_array().unwrap().len(), 2);
}

#[test]
fn runtime_snapshot_persistence_and_restore() {
    let browser1 = Arc::new(MockBrowser::new());
    let mgr1 = ExtensionManager::new(browser1);

    let ext_id = block_on(mgr1.install_from_json(
        r#"{
            "manifest_version": 3,
            "name": "Persistent Ext",
            "version": "1.0.0",
            "permissions": ["declarativeNetRequest"],
            "optional_permissions": ["bookmarks"]
        }"#,
        InstallOptions {
            id: Some(ExtensionId::new("persist@webext.test")),
            temporary: false,
            ..Default::default()
        },
    ))
    .unwrap();
    // Install a temporary extension too (should NOT be saved in snapshot)
    let _tmp_id = block_on(mgr1.install_from_json(
        r#"{ "manifest_version": 3, "name": "Temp Ext", "version": "0.1" }"#,
        InstallOptions {
            temporary: true,
            ..Default::default()
        },
    ))
    .unwrap();

    let bg = CallerContext::background(ext_id.clone());
    assert_eq!(
        rpc(
            &mgr1,
            &bg,
            "permissions.request",
            json!({ "permissions": ["bookmarks"] })
        )
        .result
        .unwrap(),
        true
    );
    assert!(rpc(
        &mgr1,
        &bg,
        "declarativeNetRequest.updateDynamicRules",
        json!({
            "addRules": [{
                "id": 7,
                "priority": 1,
                "action": { "type": "block" },
                "condition": { "urlFilter": "||blocked.example^" }
            }]
        })
    )
    .is_ok());
    // Session rule should NOT persist across restart
    assert!(rpc(
        &mgr1,
        &bg,
        "declarativeNetRequest.updateSessionRules",
        json!({
            "addRules": [{
                "id": 8,
                "priority": 1,
                "action": { "type": "block" },
                "condition": { "urlFilter": "||session-only.example^" }
            }]
        })
    )
    .is_ok());

    // Serialize snapshot to JSON & restore into a brand new ExtensionManager
    let snapshot = mgr1.export_snapshot();
    assert_eq!(snapshot.extensions.len(), 1);
    let json_blob = serde_json::to_string(&snapshot).unwrap();
    let decoded: RuntimeSnapshot = serde_json::from_str(&json_blob).unwrap();

    let browser2 = Arc::new(MockBrowser::new());
    let mgr2 = ExtensionManager::new(browser2);
    block_on(mgr2.restore_snapshot(decoded)).unwrap();

    let restored = mgr2.get_extension(&ext_id).unwrap();
    assert_eq!(restored.state, ExtensionState::Enabled);
    assert!(restored.permissions.has_api(&webext_core::ApiPermission::Bookmarks));
    assert_eq!(restored.dnr_dynamic_rules.len(), 1);
    assert!(restored.dnr_session_rules.is_empty());

    // Verify the JS bridge shim exposes all extended namespaces
    let shim = mgr2.generate_js_shim(bg);
    for ns in [
        "webNavigation:",
        "commands:",
        "notifications:",
        "downloads:",
        "sidePanel:",
        "offscreen:",
        "management:",
        "runtime.messageResponse",
    ] {
        assert!(shim.contains(ns), "JS bridge shim missing '{ns}'");
    }

    // Verify HashMap import used cleanly if needed
    let _empty: HashMap<String, String> = HashMap::new();
}

#[test]
fn tabs_discard_move_capture_and_declarative_reconcile() {
    let browser = Arc::new(MockBrowser::new());
    let mgr = ExtensionManager::new(browser.clone());

    let dir = std::env::temp_dir().join(format!(
        "webext-reconcile-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        r#"{
            "manifest_version": 3,
            "name": "Navi Helper",
            "version": "1.0.0",
            "browser_specific_settings": { "gecko": { "id": "navi-helper@test" } },
            "permissions": ["tabs"],
            "host_permissions": ["<all_urls>"]
        }"#,
    )
    .unwrap();

    let pkg1 = ExtensionPackage::from_dir(&dir).unwrap();
    let ext_id = block_on(mgr.install_or_update_package(pkg1, false)).unwrap();
    assert_eq!(ext_id.as_str(), "navi-helper@test");
    assert_eq!(mgr.get_extension(&ext_id).unwrap().manifest.version, "1.0.0");

    // Reconcile update from same ID without failing AlreadyInstalled
    std::fs::write(
        dir.join("manifest.json"),
        r#"{
            "manifest_version": 3,
            "name": "Navi Helper",
            "version": "1.1.0",
            "browser_specific_settings": { "gecko": { "id": "navi-helper@test" } },
            "permissions": ["tabs"],
            "host_permissions": ["<all_urls>"]
        }"#,
    )
    .unwrap();
    let pkg2 = ExtensionPackage::from_dir(&dir).unwrap();
    let ext_id2 = block_on(mgr.install_or_update_package(pkg2, false)).unwrap();
    assert_eq!(ext_id2, ext_id);
    assert_eq!(mgr.get_extension(&ext_id).unwrap().manifest.version, "1.1.0");
    let _ = std::fs::remove_dir_all(&dir);

    let bg = CallerContext::background(ext_id);
    let t1 = rpc(&mgr, &bg, "tabs.create", json!({ "url": "https://a.test/", "active": false }))
        .result
        .unwrap();
    let t2 = rpc(&mgr, &bg, "tabs.create", json!({ "url": "https://b.test/", "active": true }))
        .result
        .unwrap();
    let t1_id = t1["id"].as_i64().unwrap();
    let t2_id = t2["id"].as_i64().unwrap();

    // Discard inactive tab and query by discarded: true
    let discarded = rpc(&mgr, &bg, "tabs.discard", json!(t1_id)).result.unwrap();
    assert_eq!(discarded["discarded"], true);
    assert_eq!(discarded["status"], "unloaded");

    let unloaded = rpc(&mgr, &bg, "tabs.query", json!({ "discarded": true }))
        .result
        .unwrap();
    assert_eq!(unloaded.as_array().unwrap().len(), 1);
    assert_eq!(unloaded[0]["id"], t1_id);

    // Move tab to index 0
    let moved = rpc(
        &mgr,
        &bg,
        "tabs.move",
        json!({ "tabIds": t2_id, "moveProperties": { "index": 0 } }),
    )
    .result
    .unwrap();
    assert_eq!(moved["index"], 0);

    // Capture visible tab
    let shot = rpc(
        &mgr,
        &bg,
        "tabs.captureVisibleTab",
        json!({ "options": { "format": "png" } }),
    )
    .result
    .unwrap();
    assert!(shot.as_str().unwrap().starts_with("data:image/png;base64,"));

    // MV2 tabs.insertCSS + tabs.removeCSS
    let _ = rpc(
        &mgr,
        &bg,
        "tabs.insertCSS",
        json!({ "tabId": t2_id, "details": { "code": "body { background: #111; }" } }),
    )
    .result
    .unwrap();
    let _ = rpc(
        &mgr,
        &bg,
        "tabs.removeCSS",
        json!({ "tabId": t2_id, "details": { "code": "body { background: #111; }" } }),
    )
    .result
    .unwrap();

    // Tab activation + window lifecycle event delivery
    let win_id = webext_core::WindowId(1);
    block_on(mgr.notify_tab_activated(TabId(t2_id), win_id, Some(TabId(t1_id)))).unwrap();
    block_on(mgr.notify_window_focus_changed(win_id)).unwrap();
    block_on(mgr.notify_window_removed(win_id)).unwrap();
    let events = browser.take_events();
    assert!(events.iter().any(|e| e.event == "tabs.onActivated"));
    assert!(events.iter().any(|e| e.event == "windows.onFocusChanged"));
    assert!(events.iter().any(|e| e.event == "windows.onRemoved"));

    // Thread-safe ExtensionNetworkBridge works across OS threads (Servo network thread pattern)
    let bridge = webext_runtime::ExtensionNetworkBridge::new("webext");
    bridge.sync_from(&mgr);
    let bridge_thread = bridge.clone();
    let handle = std::thread::spawn(move || {
        let asset = bridge_thread
            .resolve_url("webext://navi-helper@test/manifest.json", None)
            .unwrap();
        assert!(asset.mime_type.starts_with("application/json"));
        assert!(std::str::from_utf8(&asset.bytes).unwrap().contains("Navi Helper"));
    });
    handle.join().unwrap();
}
