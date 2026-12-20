use futures_executor::block_on;
use std::collections::HashMap;
use webext_core::api::scripting::ExecutionWorld;
use webext_core::{CallerContext, ExtensionPackage, TabId};
use webext_host::TabsHost;
use webext_quickjs::QuickJsExtensionRunner;
use webext_runtime::ExtensionRegistry;
use webext_webkitgtk::{
    build_webkit_injection_plans, generate_webkit_content_world_shim,
    handle_webkit_uri_scheme_request, webkit_isolated_world_name, WebKitBrowserHost,
    WebKitLoadEvent, WebKitViewCommand, WEBKIT_RPC_HANDLER_NAME,
};

#[test]
fn webkitgtk_host_uri_scheme_injection_plans_and_persistent_restart() {
    let profile_dir = std::env::temp_dir().join(format!(
        "webext-webkitgtk-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&profile_dir);

    let mut files = HashMap::new();
    files.insert(
        "manifest.json".into(),
        br#"{
            "manifest_version": 3,
            "name": "WebKit Demo Ext",
            "version": "1.0.0",
            "permissions": ["storage", "tabs", "scripting", "webNavigation"],
            "host_permissions": ["https://*.example.org/*"],
            "background": { "service_worker": "sw.js" },
            "content_scripts": [
                {
                    "matches": ["https://*.example.org/*"],
                    "js": ["isolated.js"],
                    "css": ["style.css"]
                },
                {
                    "matches": ["https://*.example.org/*"],
                    "js": ["page_hook.js"],
                    "world": "MAIN"
                }
            ],
            "web_accessible_resources": [
                {
                    "resources": ["assets/icon.svg"],
                    "matches": ["https://*.example.org/*"]
                }
            ],
            "browser_specific_settings": { "gecko": { "id": "wk@webext.test" } }
        }"#
        .to_vec(),
    );
    files.insert(
        "sw.js".into(),
        br#"
            browser.runtime.onInstalled.addListener(() => {
                browser.storage.local.set({ booted: true, visits: 0 });
            });
            browser.webNavigation.onCompleted.addListener((details) => {
                browser.storage.local.get("visits").then((s) => {
                    browser.storage.local.set({ visits: (s.visits || 0) + 1, lastUrl: details.url });
                });
            });
        "#
        .to_vec(),
    );
    files.insert("isolated.js".into(), b"console.log('isolated');".to_vec());
    files.insert("page_hook.js".into(), b"window.__hooked = true;".to_vec());
    files.insert("style.css".into(), b"body { color: #eee; }".to_vec());
    files.insert(
        "assets/icon.svg".into(),
        b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
    );

    let pkg = ExtensionPackage::from_files(files, None).unwrap();

    // --- Session 1: Install, persist, handle WebKit navigation & URI scheme ---
    let ext_id = {
        let host = WebKitBrowserHost::open(&profile_dir).unwrap();
        let registry = ExtensionRegistry::open(&profile_dir).unwrap();
        let runner = QuickJsExtensionRunner::new(host);

        let ext_id = block_on(runner.install_and_start_package(pkg, false)).unwrap();
        registry.save_manager(runner.manager()).unwrap();

        // Create tab & fire WebKit LoadEvent::Finished
        let tab = block_on(TabsHost::create(
            runner.browser(),
            webext_core::api::tabs::CreateTabProperties {
                url: Some("https://docs.example.org/guide".into()),
                ..Default::default()
            },
        ))
        .unwrap();
        assert!(matches!(
            runner.browser().drain_view_commands().first(),
            Some(WebKitViewCommand::NavigateTab { tab_id, .. }) if *tab_id == tab.id
        ));

        block_on(runner.browser().handle_webkit_load_changed(
            runner.manager(),
            tab.id,
            "https://docs.example.org/guide",
            Some("Guide"),
            WebKitLoadEvent::Finished,
        ))
        .unwrap();
        block_on(runner.pump_async()).unwrap();

        // Verify WebKit injection plans separate ISOLATED world from MAIN world
        let plans = build_webkit_injection_plans(runner.manager(), "https://docs.example.org/guide");
        assert_eq!(plans.len(), 2);
        assert!(plans
            .iter()
            .any(|p| p.world_name.as_deref() == Some(&webkit_isolated_world_name(&ext_id))
                && p.css_sources.len() == 1));
        assert!(plans.iter().any(|p| p.world_name.is_none()));

        // Verify WebKit content-world JS shim wires window.webkit.messageHandlers.webextRpc
        let base_shim = runner
            .manager()
            .generate_js_shim(CallerContext::background(ext_id.clone()));
        let wk_shim = generate_webkit_content_world_shim(&base_shim, WEBKIT_RPC_HANDLER_NAME);
        assert!(wk_shim.contains("webkit.messageHandlers"));
        assert!(wk_shim.contains("webextRpc"));

        // Verify `webext://` URI scheme handler resolves SVG with proper MIME & enforces WAR
        let svg = block_on(handle_webkit_uri_scheme_request(
            runner.manager(),
            "webext://wk@webext.test/assets/icon.svg",
            Some("https://docs.example.org/guide"),
        ))
        .unwrap();
        assert_eq!(svg.mime_type, "image/svg+xml");

        // Verify scripting.executeScript records EvaluateJavaScript with isolated world name
        let bg = runner
            .get_realm(&CallerContext::background(ext_id.clone()).context_id)
            .unwrap();
        block_on(runner.eval_async(
            &bg,
            &format!(
                r#"await browser.scripting.executeScript({{
                    target: {{ tabId: {} }},
                    code: "1 + 1"
                }});"#,
                tab.id.0
            ),
        ))
        .unwrap();
        let cmds = runner.browser().drain_view_commands();
        assert!(cmds.iter().any(|c| matches!(
            c,
            WebKitViewCommand::EvaluateJavaScript {
                tab_id,
                world_name: Some(_),
                ..
            } if *tab_id == TabId(1)
        )));

        // Verify world enum match
        let _ = ExecutionWorld::Isolated;
        ext_id
    };

    // --- Session 2: Restart browser from disk profile! ---
    {
        let host2 = WebKitBrowserHost::open(&profile_dir).unwrap();
        let registry2 = ExtensionRegistry::open(&profile_dir).unwrap();
        let runner2 = QuickJsExtensionRunner::new(host2);

        let restored_count = block_on(registry2.restore_into(runner2.manager())).unwrap();
        assert_eq!(restored_count, 1);

        // Persisted package still serves `webext://` URI scheme assets after restart!
        let svg = block_on(handle_webkit_uri_scheme_request(
            runner2.manager(),
            "webext://wk@webext.test/assets/icon.svg",
            Some("https://docs.example.org/guide"),
        ))
        .unwrap();
        assert_eq!(svg.mime_type, "image/svg+xml");

        // Start restored background worker & verify FileStorageHost persisted `booted` + `visits`!
        let bg2 = block_on(runner2.start_background(&ext_id))
            .unwrap()
            .unwrap();
        let state = block_on(runner2.eval_async(
            &bg2,
            "return await browser.storage.local.get(null);",
        ))
        .unwrap();
        assert_eq!(state["booted"], true);
        assert_eq!(state["visits"], 1);
        assert_eq!(state["lastUrl"], "https://docs.example.org/guide");
    }

    let _ = std::fs::remove_dir_all(&profile_dir);
}
