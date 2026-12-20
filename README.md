# webext-rs

An independent, engine-agnostic **WebExtension (Manifest V2 & V3) compatibility layer** written in Rust, defining clean single-threaded-friendly (`?Send`) async host traits that browser engines can implement incrementally alongside a trusted-caller JSON/Value RPC dispatcher, extension package loader, custom URL protocol resolver, DNR/WebRequest engines, state snapshots, and a real QuickJS (`rquickjs`) conformance runtime.

## Architecture

```text
+-----------------------------------------------------------------------+
|  Extension JS Realms (QuickJS / V8 / SpiderMonkey / JSC / WebKitGTK)  |
|  - Generated ES2020 shim exposing `browser.*` & `chrome.*` APIs       |
|  - Synchronous spec APIs: `getManifest`, `connect`, `i18n`, `menus`   |
|  - Non-blocking async RPC (`__webext_invoke` -> `__webext_resolve`)   |
|  - Synchronous RPC hook (`__webext_invoke_sync`)                      |
|  - Event delivery with return values (`__webext_dispatch_event`)      |
+-----------------------------------+-----------------------------------+
                                    | UntrustedRpcCall (NO caller field!)
                                    | Host attaches trusted CallerContext
                                    v
+-----------------------------------------------------------------------+
|  webext-runtime                                                       |
|  - ExtensionManager (install/package/update/enable/disable/uninstall) |
|  - Trusted host-bound dispatch:                                       |
|      * `try_dispatch_sync_untrusted` (pure sync in-memory fast-path)  |
|      * `dispatch_untrusted_json` (async host RPC)                     |
|  - Permission, host, activeTab, quota & content-script enforcement    |
|  - Protocol Resolver (`webext://<id>/<path>` + MIME + WAR checks)     |
|  - Composite `(ContextId, ListenerId)` WebRequest blocking dispatch   |
|  - EventRouter & MessagingHub (async sendResponse + sync Ports)       |
|  - RuntimeSnapshot (persist & restore installed state across restarts)|
+-----------------------------------+-----------------------------------+
                                    | Executor-agnostic `?Send` async traits
                                    v
+-----------------------------------------------------------------------+
|  webext-host (Defined Interface for Browser Engines)                  |
|  - Required: BrowserHost -> RuntimeHost + EventSink                   |
|  - Optional (19 opt-in traits, no Send+Sync required):                |
|    Tabs, Windows, Storage, Action, Menus, Bookmarks, History,         |
|    Scripting, WebRequest, Cookies, Alarms, Permissions,               |
|    WebNavigation, Commands, Notifications, Downloads, SidePanel,      |
|    Offscreen, ExtensionAssetLoader                                    |
+-----------------------------------------------------------------------+
                                    ^
                                    | Shared specification & engines
+-----------------------------------------------------------------------+
|  webext-core                                                          |
|  - MV2/MV3 manifest parser & localizer, MatchPattern, PermissionState |
|  - LocaleCatalog (`_locales` & `__MSG_*__`), ExtensionPackage loader  |
|    (unpacked dir, `.zip`/`.xpi`, Chrome `.crx` v2/v3)                 |
|  - DnrEngine (primary actions + additive `ModifyHeaders`) & WebRequest|
+-----------------------------------------------------------------------+
```

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `webext-core` | Pure spec data models (21 API namespaces), MV2 & MV3 `NormalizedManifest` parser & localizer, `MatchPattern` matcher, `PermissionState`, `LocaleCatalog`, `ExtensionPackage` loader (directory / `.zip` / `.xpi` / `.crx` v2 & v3 with Chrome ID derivation & path-traversal protection), `DnrEngine` (primary actions + additive `ModifyHeaders`), `WebRequest` filter/merge helpers, and `UntrustedRpcCall`/`RpcResponse`/`EventPacket` protocol types. |
| `webext-host` | Executor-agnostic `?Send` async trait interfaces (`BrowserHost` + 19 modular subsystem traits) implemented by browser engines — works directly on single-threaded main loops (GTK/WebKitGTK, Gecko, QuickJS) without mandatory `Send + Sync`. Unimplemented optional subsystems default to `None` and cleanly return `ErrorCode::UnsupportedApi`. |
| `webext-runtime` | `ExtensionManager`, `RpcDispatcher`, trusted host-bound caller enforcement, pure sync fast-path dispatch, permission/quota/context enforcement, MV2/MV3 compatibility, custom extension URL protocol resolver, per-realm scoped `webRequest` blocking dispatch, real HTTP/1.1 interception (`HttpNetworkPipeline`), on-disk `FileStorageHost` & `ExtensionRegistry`, async `sendMessage`/`sendResponse` & sync `Port` messaging, `RuntimeSnapshot` persistence, `management.*`, and `generate_js_bridge_shim`. |
| `webext-quickjs` | Real QuickJS (`rquickjs`) execution engine, isolated JS realms (`QuickJsRealm`), shared DOM with `MAIN` vs `ISOLATED` world isolation (`PageMainWorld`/`SharedDom`), non-blocking cooperative `LocalTaskSpawner` / `LocalTaskQueue` (zero `thread::park()`), MV2/MV3 background script & service-worker lifecycle with suspension/auto-wake, and executable conformance + third-party extension suites. |
| `webext-webkitgtk` | WebKitGTK 6.0 / GTK4 reference browser integration: headless WebKit `UserContentManager` isolated-world shim, `webext://` URI scheme adapter, single-threaded `WebKitBrowserHost` backed by `FileStorageHost`, and optional `--features gtk4-webkit6` GUI browser wired to `glib::MainContext::default().spawn_local`. |
| `webext-mock` | Complete in-memory reference implementation (`MockBrowser`) of all `webext-host` traits plus end-to-end integration test suites. |

## Supported WebExtension APIs

- **Core**: `runtime`, `storage` (`local`, `sync`, `session`, `managed` + quota enforcement), `permissions` (required + optional), `i18n`, `management`
- **Browser UI & Navigation**: `tabs`, `windows`, `action` / `browserAction` / `pageAction`, `menus` / `contextMenus`, `bookmarks`, `history`, `sidePanel`, `commands`, `notifications`, `downloads`
- **Content, Background & Network**: `content_scripts`, `scripting`, `offscreen`, `webNavigation`, `webRequest` (including blocking return-value propagation), `declarativeNetRequest`, `cookies`, `alarms`

## Integrating a Browser Engine

### 1. Implement `BrowserHost` (single-threaded `?Send` friendly)

Only `RuntimeHost` and `EventSink` are required; opt into subsystem traits incrementally. No `Send + Sync` bounds are required, so `Rc<RefCell<...>>` and GTK/WebKitGTK main-thread types implement `BrowserHost` directly:

```rust
use std::sync::Arc;
use webext_core::ExtensionPackage;
use webext_runtime::ExtensionManager;

let manager = ExtensionManager::new(Arc::new(my_browser_host));

// Install from an unpacked directory, .zip/.xpi, or Chrome .crx package:
let pkg = ExtensionPackage::from_crx_bytes(&crx_bytes)?;
let ext_id = manager.install_package(pkg, false).await?;
```

### 2. Bind Your JS Engine with Trusted Host-Bound Caller Identity

The generated JS shim (`manager.generate_js_shim(caller)`) **never** embeds or transmits `CallerContext` privileges. Each JS realm binds its trusted `CallerContext` on the Rust host side and wires three hooks:

1. **`globalThis.__webext_invoke(untrustedCallJson)` (non-blocking async RPC)**:
   - Parse `UntrustedRpcCall` (which contains only `{ request_id, method, args }`).
   - Fast-path pure sync methods with `manager.try_dispatch_sync_untrusted(&trusted_caller, &call)`.
   - Otherwise start `manager.dispatch_untrusted_json(&trusted_caller, &json)` on your host's event loop (e.g. `glib::MainContext::default().spawn_local` in WebKitGTK or `LocalTaskSpawner` in `webext-quickjs`) without blocking the thread, and when complete call `globalThis.__webext_resolve(responseJson)`.
2. **`globalThis.__webext_invoke_sync(untrustedCallJson)` (synchronous spec APIs)**:
   - Serves synchronous WebExtension APIs (`runtime.getManifest`, `runtime.connect`, `tabs.connect`, `i18n.getMessage`, `i18n.getUILanguage`, `menus.create`, `webRequest.*.addListener`/`removeListener`).
   - Runs `manager.try_dispatch_sync_untrusted` immediately; for host side-effects that return `Poll::Pending`, spawns them onto `LocalTaskSpawner` and returns `{"__webext_deferred":true}` so JS immediately receives its synchronous `Port` / menu ID without blocking the main loop.
3. **`globalThis.__webext_dispatch_event(eventPacketJson)` (event delivery + return values)**:
   - Implement `EventSink::dispatch_event_with_reply` to invoke `globalThis.__webext_dispatch_event` in the target realm and return the JSON result so blocking `webRequest` listeners (`{ cancel: true }`, `{ redirectUrl }`) and `runtime.onMessage` `sendResponse` replies propagate directly back to Rust.

When a JS realm closes or navigates away, call `manager.teardown_context(&ext_id, &context_id)` to remove its event subscriptions, realm-scoped `webRequest` listeners, and open `Port`s.

### 3. Connect Navigation, Networking, Protocol & Persistence Hooks

- **Protocol handler**: serve `webext://<id>/<path>` via `manager.resolve_extension_url(url, requester_origin)` (returns bytes + MIME type and enforces `web_accessible_resources`).
- **Content scripts**: query `manager.matching_content_scripts(url)` on navigation.
- **Networking**:
  - MV3 declarative rules: `manager.evaluate_dnr_full(&request)` + `DnrEngine::apply_header_modifications`.
  - MV2/MV3 `webRequest`: `manager.dispatch_web_request(stage, &details)` collects and merges `BlockingResponse` decisions across all matching listeners/realms.
- **Persistence**: serialize `manager.export_snapshot()` on shutdown and call `manager.restore_snapshot(snapshot)` on startup.

## Development

```bash
cargo test --workspace
cargo doc --workspace --no-deps
```

Or with Nix flakes:

```bash
nix develop              # Core Rust workspace + QuickJS conformance tests
nix develop .#webkitgtk  # Adds GTK4 + WebKitGTK 6.0 + libsoup 3 for GUI browser
cargo run -p webext-webkitgtk --features gtk4-webkit6 -- --load-extension <path>
```
