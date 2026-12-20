# webext-rs

An independent, engine-agnostic **WebExtension (Manifest V2 & V3) compatibility layer** written in Rust, defining clean async host traits that browser engines can implement incrementally alongside a JSON/Value RPC dispatcher, extension package loader, custom URL protocol resolver, DNR/WebRequest engines, state snapshots, and an ES2020 JS bridge shim.

## Architecture

```text
+-----------------------------------------------------------------------+
|  Extension JS Realms (V8 / SpiderMonkey / JSC / Boa / QuickJS / ...)  |
|  - Generated ES2020 shim exposing `browser.*` & `chrome.*` APIs       |
|  - Full async `sendMessage`/`sendResponse` + Promise & `Port` support |
|  - Only 2 native hooks required: `__webext_invoke` & event delivery   |
+-----------------------------------+-----------------------------------+
                                    | JSON / serde_json::Value RPC
                                    v
+-----------------------------------------------------------------------+
|  webext-runtime                                                       |
|  - ExtensionManager (install/package/update/enable/disable/uninstall) |
|  - RpcDispatcher (API & host permissions, activeTab, storage quotas,  |
|    content-script sandboxing, MV2 <-> MV3 compatibility shims)        |
|  - Protocol Resolver (`webext://<id>/<path>` + MIME + WAR enforcement)|
|  - EventRouter & MessagingHub (async request/reply + long-lived Ports)|
|  - RuntimeSnapshot (persist & restore installed state across restarts)|
+-----------------------------------+-----------------------------------+
                                    | Executor-agnostic async traits
                                    v
+-----------------------------------------------------------------------+
|  webext-host (Defined Interface for Browser Engines)                  |
|  - Required: BrowserHost -> RuntimeHost + EventSink                   |
|  - Optional (20 opt-in traits): Tabs, Windows, Storage, Action,       |
|    Menus, Bookmarks, History, Scripting, WebRequest, Cookies, Alarms, |
|    Permissions, WebNavigation, Commands, Notifications, Downloads,    |
|    SidePanel, Offscreen, ExtensionAssetLoader                         |
+-----------------------------------------------------------------------+
                                    ^
                                    | Shared specification & engines
+-----------------------------------------------------------------------+
|  webext-core                                                          |
|  - MV2/MV3 manifest parser & localizer, MatchPattern, PermissionState |
|  - LocaleCatalog (`_locales` & `__MSG_*__`), ExtensionPackage loader  |
|    (unpacked dir, `.zip`/`.xpi`, Chrome `.crx` v2/v3)                 |
|  - DnrEngine (full priority + additive `ModifyHeaders`) & WebRequest  |
+-----------------------------------------------------------------------+
```

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `webext-core` | Pure spec data models (21 API namespaces), MV2 & MV3 `NormalizedManifest` parser & localizer, `MatchPattern` matcher, `PermissionState`, `LocaleCatalog`, `ExtensionPackage` loader (directory / `.zip` / `.xpi` / `.crx` v2 & v3 with Chrome ID derivation & traversal protection), `DnrEngine` (primary actions + additive `ModifyHeaders`), `WebRequest` filter/merge helpers, and RPC protocol types. |
| `webext-host` | Executor-agnostic async trait interfaces (`BrowserHost` + 19 modular subsystem traits, `?Send` so single-threaded engines like WebKitGTK/Gecko/QuickJS work without `Send + Sync`) implemented by browser engines. Unimplemented optional subsystems default to `None` and cleanly yield `ErrorCode::UnsupportedApi`. |
| `webext-runtime` | `ExtensionManager`, `RpcDispatcher`, trusted host-bound caller enforcement (`dispatch_untrusted_json`), permission/quota/context enforcement, MV2/MV3 compatibility, custom extension URL protocol resolver (`resolve_extension_url`), async `sendMessage`/`sendResponse` & sync `Port` messaging, `dispatch_web_request` blocking propagation, `RuntimeSnapshot` persistence, `management.*`, and `generate_js_bridge_shim`. |
| `webext-quickjs` | Real QuickJS (`rquickjs`) execution engine, isolated JS realms (`QuickJsRealm`), MV2/MV3 background script & service-worker lifecycle with suspension/auto-wake (`QuickJsExtensionRunner`), and executable JavaScript conformance tests. |
| `webext-mock` | Complete in-memory reference implementation (`MockBrowser`) of all `webext-host` traits plus end-to-end integration test suites. |

## Supported WebExtension APIs

- **Core**: `runtime`, `storage` (`local`, `sync`, `session`, `managed` + quota enforcement), `permissions` (required + optional), `i18n`, `management`
- **Browser UI & Navigation**: `tabs`, `windows`, `action` / `browserAction` / `pageAction`, `menus` / `contextMenus`, `bookmarks`, `history`, `sidePanel`, `commands`, `notifications`, `downloads`
- **Content, Background & Network**: `content_scripts`, `scripting`, `offscreen`, `webNavigation`, `webRequest`, `declarativeNetRequest`, `cookies`, `alarms`

## Integrating a Browser Engine

1. **Implement `BrowserHost`** (only `RuntimeHost` and `EventSink` are strictly required; opt into subsystem traits incrementally):

```rust
use std::sync::Arc;
use webext_core::ExtensionPackage;
use webext_runtime::ExtensionManager;

let manager = ExtensionManager::new(Arc::new(my_browser_host));

// Install from an unpacked directory, .zip/.xpi, or Chrome .crx package:
let pkg = ExtensionPackage::from_crx_bytes(&crx_bytes)?;
let ext_id = manager.install_package(pkg, false).await?;
```

2. **Bind your JS engine** (V8, SpiderMonkey, JSC, Boa, QuickJS):
   - Evaluate `manager.generate_js_shim(caller_context)` in each extension JS realm.
   - Register `globalThis.__webext_invoke(requestJson)` to call `manager.dispatch_rpc_json(&request_json)` and feed the response into `globalThis.__webext_resolve(responseJson)`.
   - Forward `EventPacket`s received by your `EventSink::dispatch_event` into `globalThis.__webext_dispatch_event(packetJson)`.

3. **Connect navigation, networking, protocol & persistence hooks**:
   - **Protocol handler**: serve `webext://<id>/<path>` via `manager.resolve_extension_url(url, requester_origin)` (returns bytes + MIME type and enforces `web_accessible_resources`).
   - **Content scripts**: query `manager.matching_content_scripts(url)` on navigation.
   - **Networking**: evaluate MV3 rules with `manager.evaluate_dnr_full(&request)` + `DnrEngine::apply_header_modifications`, and match MV2/MV3 `webRequest` listeners via `manager.matching_web_request_listeners(stage, &request)`.
   - **Persistence**: serialize `manager.export_snapshot()` on shutdown and call `manager.restore_snapshot(snapshot)` on startup.

## Development

```bash
cargo test --workspace
cargo doc --workspace --no-deps
```

Or with Nix flakes:

```bash
nix develop
```
