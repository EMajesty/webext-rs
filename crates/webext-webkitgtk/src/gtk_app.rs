//! Live GTK4 + WebKitGTK 6.0 GUI reference browser wiring (enabled via `--features gtk4-webkit6`).
//!
//! Connects:
//! - `glib::MainContext::default().spawn_local` -> [`webext_quickjs::LocalTaskSpawner`]
//! - `webkit6::NetworkSession::register_uri_scheme("webext", ...)` -> [`crate::bridge::handle_webkit_uri_scheme_request`]
//! - `webkit6::UserContentManager` isolated script worlds -> [`crate::bridge::generate_webkit_content_world_shim`]
//! - `webkit6::WebView::load-changed` -> [`crate::host::WebKitBrowserHost::handle_webkit_load_changed`]

use crate::bridge::{
    build_webkit_injection_plans, generate_webkit_content_world_shim,
    handle_webkit_uri_scheme_request, WebKitLoadEvent, WEBKIT_RPC_HANDLER_NAME,
};
use crate::host::WebKitBrowserHost;
use glib::prelude::*;
use gtk4::prelude::*;
use std::path::PathBuf;
use std::rc::Rc;
use webext_core::{CallerContext, ExtensionPackage, FrameId, TabId};
use webext_quickjs::{LocalBoxFuture, LocalTaskSpawner, QuickJsExtensionRunner};
use webext_runtime::ExtensionRegistry;
use webkit6::prelude::*;

/// Spawns `webext-rs` `!Send` async host futures directly onto GLib's single-threaded main loop.
pub struct GlibTaskSpawner;

impl LocalTaskSpawner for GlibTaskSpawner {
    fn spawn_local(&self, fut: LocalBoxFuture) {
        glib::MainContext::default().spawn_local(fut);
    }
}

/// Launches the GTK4 + WebKitGTK 6.0 reference browser window with an optional unpacked/CRX/XPI extension.
pub fn run_gtk_browser(profile_dir: PathBuf, initial_extension: Option<PathBuf>) {
    let app = gtk4::Application::builder()
        .application_id("org.webext_rs.ReferenceBrowser")
        .build();

    app.connect_activate(move |app| {
        let host = WebKitBrowserHost::open(&profile_dir).expect("failed to open profile dir");
        let registry = ExtensionRegistry::open(&profile_dir).expect("failed to open registry");
        let runner = Rc::new(QuickJsExtensionRunner::with_spawner(
            host,
            Rc::new(GlibTaskSpawner),
        ));

        // Restore persisted extensions and install CLI-provided extension if present
        let runner_init = runner.clone();
        let ext_path = initial_extension.clone();
        glib::MainContext::default().spawn_local(async move {
            let _ = registry.restore_into(runner_init.manager()).await;
            if let Some(path) = ext_path {
                if let Ok(pkg) = ExtensionPackage::from_dir(&path) {
                    let _ = runner_init.install_and_start_package(pkg, false).await;
                    let _ = registry.save_manager(runner_init.manager());
                }
            }
        });

        let ucm = webkit6::UserContentManager::new();
        let web_view = webkit6::WebView::builder()
            .user_content_manager(&ucm)
            .build();

        // Register custom `webext://` URI scheme handler backed by ExtensionManager::resolve_extension_url
        if let Some(session) = web_view.network_session() {
            let runner_uri = runner.clone();
            session.register_uri_scheme("webext", move |req| {
                let uri = req.uri().map(|s| s.to_string()).unwrap_or_default();
                let req_clone = req.clone();
                let r = runner_uri.clone();
                glib::MainContext::default().spawn_local(async move {
                    match handle_webkit_uri_scheme_request(r.manager(), &uri, None).await {
                        Ok(asset) => {
                            let bytes = glib::Bytes::from_owned(asset.bytes);
                            let stream = gtk4::gio::MemoryInputStream::from_bytes(&bytes);
                            req_clone.finish(&stream, bytes.len() as i64, Some(asset.mime_type));
                        }
                        Err(e) => {
                            let err = glib::Error::new(
                                gtk4::gio::IOErrorEnum::PermissionDenied,
                                &e.to_string(),
                            );
                            req_clone.finish_error(&err);
                        }
                    }
                });
            });
        }

        // Inject isolated content script worlds on load-changed
        let runner_nav = runner.clone();
        let ucm_nav = ucm.clone();
        let tab_id = TabId(1);
        web_view.connect_load_changed(move |wv, ev| {
            let url = wv.uri().map(|s| s.to_string()).unwrap_or_default();
            let title = wv.title().map(|s| s.to_string());
            let mapped = match ev {
                webkit6::LoadEvent::Started => WebKitLoadEvent::Started,
                webkit6::LoadEvent::Redirected => WebKitLoadEvent::Redirected,
                webkit6::LoadEvent::Committed => WebKitLoadEvent::Committed,
                webkit6::LoadEvent::Finished => WebKitLoadEvent::Finished,
                _ => return,
            };

            if mapped == WebKitLoadEvent::Committed {
                let plans = build_webkit_injection_plans(runner_nav.manager(), &url);
                for plan in plans {
                    let world = plan.world_name.as_deref();
                    if let Some(world_name) = world {
                        let caller = CallerContext::content_script(
                            plan.extension_id.clone(),
                            tab_id,
                            FrameId::TOP_LEVEL,
                            &url,
                        );
                        let base_shim = runner_nav.manager().generate_js_shim(caller);
                        let wk_shim =
                            generate_webkit_content_world_shim(&base_shim, WEBKIT_RPC_HANDLER_NAME);
                        let _ = wv.evaluate_javascript(
                            &wk_shim,
                            None,
                            Some(world_name),
                            None::<&gtk4::gio::Cancellable>,
                            |_| {},
                        );
                    }
                    for (_path, css) in plan.css_sources {
                        let sheet = webkit6::UserStyleSheet::new(
                            &css,
                            webkit6::UserContentInjectedFrames::TopFrame,
                            webkit6::UserStyleLevel::Author,
                            &[],
                            &[],
                        );
                        ucm_nav.add_style_sheet(&sheet);
                    }
                    for (_path, js) in plan.js_sources {
                        wv.evaluate_javascript(
                            &js,
                            None,
                            world,
                            None::<&gtk4::gio::Cancellable>,
                            |_| {},
                        );
                    }
                }
            }

            let r = runner_nav.clone();
            glib::MainContext::default().spawn_local(async move {
                let _ = r
                    .browser()
                    .handle_webkit_load_changed(
                        r.manager(),
                        tab_id,
                        &url,
                        title.as_deref(),
                        mapped,
                    )
                    .await;
            });
        });

        let url_entry = gtk4::Entry::builder()
            .placeholder_text("Enter URL (e.g. https://example.com)")
            .hexpand(true)
            .build();
        let wv_go = web_view.clone();
        url_entry.connect_activate(move |entry| {
            let text = entry.text();
            if !text.is_empty() {
                wv_go.load_uri(&text);
            }
        });

        let header = gtk4::HeaderBar::new();
        header.set_title_widget(Some(&url_entry));

        web_view.set_vexpand(true);
        web_view.set_hexpand(true);
        web_view.load_uri("https://example.com");

        let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        vbox.append(&web_view);

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("webext-rs WebKitGTK Reference Browser")
            .default_width(1280)
            .default_height(800)
            .child(&vbox)
            .build();
        window.set_titlebar(Some(&header));
        window.present();
    });

    app.run();
}
