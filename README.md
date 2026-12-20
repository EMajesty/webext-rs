# webext-rs

An independent, engine-agnostic **WebExtension (Manifest V2 & V3) compatibility layer** written in Rust, defining clean async host traits that browser engines can implement incrementally alongside a JSON/Value RPC dispatcher and JS bridge shim.

## Architecture

```text
+-----------------------------------------------------------------------+
|  Extension JS Realms (V8 / SpiderMonkey / JSC / Boa / QuickJS / ...)  |
|  - Generated ES2020 shim exposing `browser.*` & `chrome.*` APIs       |
|  - Only 2 native hooks required: `__webext_invoke` & event delivery   |
+-----------------------------------+-----------------------------------+
                                    | JSON / serde_json::Value RPC
                                    v
+-----------------------------------------------------------------------+
|  webext-runtime                                                       |
|  - ExtensionManager (install, update, enable, disable, uninstall)     |
|  - RpcDispatcher (API permissions, host permissions, activeTab,       |
|    content-script sandboxing, MV2 <-> MV3 compatibility shims)        |
|  - EventRouter & MessagingHub (sendMessage, long-lived Ports)         |
|  - Content-script matching, web_accessible_resources, DNR evaluation  |
+-----------------------------------+-----------------------------------+
                                    | Executor-agnostic async traits
                                    v
+-----------------------------------------------------------------------+
|  webext-host (Defined Interface for Browser Engines)                  |
|  - Required: BrowserHost -> RuntimeHost + EventSink                   |
|  - Optional (opt-in): TabsHost, WindowsHost, StorageHost, ActionHost, |
|    MenusHost, BookmarksHost, HistoryHost, ScriptingHost,              |
|    WebRequestHost, CookiesHost, AlarmsHost, PermissionsHost,          |
|    ExtensionAssetLoader                                               |
+-----------------------------------------------------------------------+
                                    ^
                                    | Shared specification & engines
+-----------------------------------------------------------------------+
|  webext-core                                                          |
|  - MV2/MV3 manifest parser & normalizer, MatchPattern engine,         |
|    PermissionSet/PermissionState, i18n LocaleCatalog, DNR rule engine |
+-----------------------------------------------------------------------+
```

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `webext-core` | Pure spec data models, MV2 & MV3 `NormalizedManifest` parser, `MatchPattern` matcher, `PermissionState`, `LocaleCatalog` (`_locales` & `__MSG_*__`), `DnrEngine` rule evaluator, and RPC protocol types. |
| `webext-host` | Executor-agnostic async trait interfaces (`BrowserHost` + 14 modular subsystem traits) implemented by browser engines. Unimplemented optional subsystems default to `None` and cleanly yield `ErrorCode::UnsupportedApi`. |
| `webext-runtime` | `ExtensionManager`, `RpcDispatcher`, permission & execution-context enforcement, MV2/MV3 aliasing (`action`/`browserAction`, `menus`/`contextMenus`, `tabs.executeScript` -> `ScriptingHost`), event routing, port messaging, and `generate_js_bridge_shim`. |
| `webext-mock` | Complete in-memory reference implementation (`MockBrowser`) of all `webext-host` traits and an end-to-end integration test suite. |

## Integrating a Browser Engine

1. **Implement `BrowserHost`** (only `RuntimeHost` and `EventSink` are required; opt into `TabsHost`, `StorageHost`, `ScriptingHost`, etc. incrementally):

```rust
use std::sync::Arc;
use webext_host::{BrowserHost, EventSink, RuntimeHost};
use webext_runtime::{ExtensionManager, InstallOptions};

// Construct your BrowserHost implementation and wrap it in ExtensionManager:
let manager = ExtensionManager::new(Arc::new(my_browser_host));
let ext_id = manager.install_from_json(manifest_json, InstallOptions::default()).await?;
```

2. **Bind your JS engine** (V8, SpiderMonkey, JSC, Boa, QuickJS):
   - Evaluate `manager.generate_js_shim(caller_context)` in each extension JS realm.
   - Register `globalThis.__webext_invoke(requestJson)` to forward calls to `manager.dispatch_rpc_json(&request_json)` and resolve via `globalThis.__webext_resolve(responseJson)`.
   - Forward `EventPacket`s received by your `EventSink::dispatch_event` into `globalThis.__webext_dispatch_event(packetJson)`.

3. **Hook browser lifecycle & navigation events**:
   - On page navigation, query `manager.matching_content_scripts(url)` and `manager.is_web_accessible(ext_id, path, requester_url)`.
   - On outgoing network requests, call `manager.evaluate_dnr(&request_details)` to apply MV3 `declarativeNetRequest` rules.
   - Feed browser events back into extensions via `notify_startup`, `notify_tab_created`, `notify_tab_updated`, `notify_tab_removed`, `notify_action_clicked`, `notify_menu_clicked`, `notify_alarm_fired`, and `notify_cookie_changed`.

## Development

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
```

Or using Nix flakes:

```bash
nix develop
```
