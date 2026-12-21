use serde_json::Value;
use webext_core::{CallerContext, ExtensionId};

/// Configuration for generating an engine-agnostic JavaScript WebExtension API shim.
///
/// Security note: [`JsBridgeConfig`] intentionally does NOT embed sensitive [`CallerContext`]
/// privilege fields into JavaScript; the host JS engine binding attaches the trusted caller
/// context on the Rust side via `ExtensionManager::dispatch_untrusted_json`.
#[derive(Debug, Clone)]
pub struct JsBridgeConfig {
    pub extension_id: ExtensionId,
    pub extension_url_scheme: String,
    pub ui_locale: String,
    pub manifest_raw: Value,
    /// Unique per-realm numeric nonce used to prevent client-allocated port/menu ID collisions across realms.
    pub realm_nonce: u64,
    /// Expose both `globalThis.browser` (Promise-based) and `globalThis.chrome` (callback + Promise).
    pub expose_chrome_alias: bool,
}

impl JsBridgeConfig {
    pub fn new(caller: CallerContext, extension_url_scheme: impl Into<String>) -> Self {
        Self {
            extension_id: caller.extension_id,
            extension_url_scheme: extension_url_scheme.into(),
            ui_locale: "en-US".to_owned(),
            manifest_raw: Value::Object(Default::default()),
            realm_nonce: 1,
            expose_chrome_alias: true,
        }
    }

    pub fn extension_id(&self) -> &ExtensionId {
        &self.extension_id
    }
}

/// Generates a self-contained ES2020 JavaScript shim exposing `browser.*` (and optionally `chrome.*`)
/// over a minimal host bridge with full WebExtension synchronous + asynchronous semantics:
///
/// - **Host hooks**:
///   1. `globalThis.__webext_invoke(requestJson)` — async RPC returning a JSON string or Promise,
///      or resolving later via `globalThis.__webext_resolve(responseJson)`.
///   2. `globalThis.__webext_invoke_sync(requestJson)` — optional synchronous RPC returning a
///      response JSON string immediately (used by synchronous spec APIs: `runtime.getManifest`,
///      `runtime.connect`, `tabs.connect`, `i18n.getMessage`, `i18n.getUILanguage`, `menus.create`,
///      and `webRequest.*.addListener`/`removeListener`).
///   3. `globalThis.__webext_dispatch_event(packetJson)` — called by the host to deliver events;
///      returns a JSON-serializable value (or Promise) when listeners return a decision (e.g.
///      `webRequest` blocking `{ cancel: true }` or `runtime.onMessage` reply).
///
/// - **Trusted caller identity**: JS payloads only include `{ request_id, method, args }`.
///   The host binds the trusted `CallerContext` on the Rust side.
pub fn generate_js_bridge_shim(config: &JsBridgeConfig) -> String {
    generate_js_bridge_shim_for_target(config, "globalThis")
}

/// Like [`generate_js_bridge_shim`], but installs `browser`, `chrome`, `__webext_resolve`, and
/// `__webext_dispatch_event` onto a custom JS expression `target_expr` (e.g. a closure-local
/// `__webextTarget` object for isolated content scripts so untrusted page scripts never see
/// `window.browser` or host RPC tokens).
pub fn generate_js_bridge_shim_for_target(config: &JsBridgeConfig, target_expr: &str) -> String {
    let ext_id_json =
        serde_json::to_string(config.extension_id.as_str()).unwrap_or_else(|_| "\"\"".to_owned());
    let scheme_json =
        serde_json::to_string(&config.extension_url_scheme).unwrap_or_else(|_| "\"webext\"".to_owned());
    let locale_json =
        serde_json::to_string(&config.ui_locale).unwrap_or_else(|_| "\"en-US\"".to_owned());
    let manifest_json =
        serde_json::to_string(&config.manifest_raw).unwrap_or_else(|_| "{}".to_owned());
    let expose_chrome = if config.expose_chrome_alias {
        "true"
    } else {
        "false"
    };
    let realm_nonce = config.realm_nonce;

    format!(
        r#"(function (global) {{
  "use strict";
  const EXT_ID = {ext_id_json};
  const SCHEME = {scheme_json};
  const INITIAL_UI_LOCALE = {locale_json};
  const INITIAL_MANIFEST_JSON = {manifest_json};
  const REALM_NONCE = {realm_nonce};

  let nextReqId = 1;
  let nextClientPortId = 1;
  let nextWebRequestListenerId = 1;
  let nextMenuClientId = 1;
  const pending = new Map();
  const eventListeners = new Map();
  const webRequestListeners = new Map(); // listenerId -> {{ fn, stage }}
  const webRequestFnToId = new Map();    // stage -> Map<fn, listenerId>
  const ports = new Map();

  let lastError = null;

  function makeRpcPayload(request_id, method, args) {{
    return JSON.stringify({{
      request_id,
      method,
      args: args === undefined ? null : args
    }});
  }}

  function invoke(method, args) {{
    return new Promise((resolve, reject) => {{
      const request_id = nextReqId++;
      pending.set(request_id, {{ resolve, reject }});
      const payload = makeRpcPayload(request_id, method, args);
      if (typeof global.__webext_invoke !== "function") {{
        pending.delete(request_id);
        reject(new Error("webext-rs host bridge __webext_invoke is not installed"));
        return;
      }}
      try {{
        const maybeResp = global.__webext_invoke(payload);
        if (typeof maybeResp === "string") {{
          global.__webext_resolve(maybeResp);
        }} else if (maybeResp && typeof maybeResp.then === "function") {{
          maybeResp.then(
            (resp) => {{ if (typeof resp === "string") global.__webext_resolve(resp); }},
            (err) => {{
              const entry = pending.get(request_id);
              if (entry) {{
                pending.delete(request_id);
                entry.reject(err);
              }}
            }}
          );
        }}
      }} catch (err) {{
        pending.delete(request_id);
        reject(err);
      }}
    }});
  }}

  function invokeSync(method, args) {{
    if (typeof global.__webext_invoke_sync !== "function") {{
      return {{ supported: false, deferred: false }};
    }}
    const request_id = nextReqId++;
    const payload = makeRpcPayload(request_id, method, args);
    const respJson = global.__webext_invoke_sync(payload);
    if (respJson === undefined || respJson === null) {{
      return {{ supported: false, deferred: false }};
    }}
    const resp = typeof respJson === "string" ? JSON.parse(respJson) : respJson;
    if (resp && resp.__webext_deferred) {{
      return {{ supported: true, deferred: true }};
    }}
    if (resp && resp.error) {{
      const err = new Error(resp.error.message || "WebExtension RPC error");
      err.code = resp.error.code;
      throw err;
    }}
    return {{ supported: true, deferred: false, result: resp ? resp.result : undefined }};
  }}

  function notifyHostFireAndForget(method, args) {{
    if (typeof global.__webext_invoke_sync === "function") {{
      try {{ invokeSync(method, args); return; }} catch (_) {{ /* surface on real calls */ }}
    }}
    if (typeof global.__webext_invoke === "function") {{
      invoke(method, args).catch(() => {{}});
    }}
  }}

  global.__webext_resolve = function (responseJson) {{
    const resp = typeof responseJson === "string" ? JSON.parse(responseJson) : responseJson;
    const entry = pending.get(resp.request_id);
    if (!entry) return;
    pending.delete(resp.request_id);
    if (resp.error) {{
      const err = new Error(resp.error.message || "WebExtension RPC error");
      err.code = resp.error.code;
      entry.reject(err);
    }} else {{
      entry.resolve(resp.result);
    }}
  }};

  function makeEvent(eventName, syncWithHost) {{
    if (!eventListeners.has(eventName)) {{
      eventListeners.set(eventName, new Set());
    }}
    const set = eventListeners.get(eventName);
    const shouldSync = syncWithHost !== false;
    return {{
      addListener(fn) {{
        if (typeof fn !== "function") return;
        const wasEmpty = set.size === 0;
        set.add(fn);
        if (shouldSync && wasEmpty) {{
          notifyHostFireAndForget("__events.addListener", {{ event: eventName }});
        }}
      }},
      removeListener(fn) {{
        const deleted = set.delete(fn);
        if (shouldSync && deleted && set.size === 0) {{
          notifyHostFireAndForget("__events.removeListener", {{ event: eventName }});
        }}
      }},
      hasListener(fn) {{
        return set.has(fn);
      }},
      hasListeners() {{
        return set.size > 0;
      }}
    }};
  }}

  function makeWebRequestEvent(stage) {{
    if (!webRequestFnToId.has(stage)) {{
      webRequestFnToId.set(stage, new Map());
    }}
    const fnMap = webRequestFnToId.get(stage);
    return {{
      addListener(fn, filter, extraInfoSpec) {{
        if (typeof fn !== "function") return;
        if (fnMap.has(fn)) return;
        const listenerId = "wr-" + stage + "-" + (nextWebRequestListenerId++);
        const spec = {{
          listenerId,
          stage,
          filter: filter || {{ urls: ["<all_urls>"] }},
          extraInfoSpec: Array.isArray(extraInfoSpec) ? extraInfoSpec : []
        }};
        const sync = invokeSync("webRequest.addListener", spec);
        if (!sync.supported) {{
          invoke("webRequest.addListener", spec).catch(() => {{}});
        }}
        fnMap.set(fn, listenerId);
        webRequestListeners.set(listenerId, {{ fn, stage }});
      }},
      removeListener(fn) {{
        const listenerId = fnMap.get(fn);
        if (!listenerId) return;
        fnMap.delete(fn);
        webRequestListeners.delete(listenerId);
        const sync = invokeSync("webRequest.removeListener", listenerId);
        if (!sync.supported) {{
          invoke("webRequest.removeListener", listenerId).catch(() => {{}});
        }}
      }},
      hasListener(fn) {{
        return fnMap.has(fn);
      }},
      hasListeners() {{
        return fnMap.size > 0;
      }}
    }};
  }}

  function wrapPort(portInfo) {{
    const onMessage = makeEvent("port.onMessage:" + portInfo.portId, false);
    const onDisconnect = makeEvent("port.onDisconnect:" + portInfo.portId, false);
    const port = {{
      name: portInfo.name || "",
      sender: portInfo.sender || undefined,
      onMessage,
      onDisconnect,
      postMessage(msg) {{
        const sync = invokeSync("runtime.portPostMessage", {{ portId: portInfo.portId, message: msg }});
        if (!sync.supported) {{
          invoke("runtime.portPostMessage", {{ portId: portInfo.portId, message: msg }}).catch(() => {{}});
        }}
      }},
      disconnect() {{
        ports.delete(portInfo.portId);
        const sync = invokeSync("runtime.portDisconnect", {{ portId: portInfo.portId }});
        if (!sync.supported) {{
          invoke("runtime.portDisconnect", {{ portId: portInfo.portId }}).catch(() => {{}});
        }}
      }}
    }};
    ports.set(portInfo.portId, port);
    return port;
  }}

  global.__webext_dispatch_event = function (packetJson) {{
    const pkt = typeof packetJson === "string" ? JSON.parse(packetJson) : packetJson;
    const args = Array.isArray(pkt.args) ? pkt.args : [];

    // webRequest listener dispatch — propagates BlockingResponse return value back to host!
    if (typeof pkt.event === "string" && pkt.event.startsWith("webRequest.")) {{
      const details = args[0];
      const meta = args[1] && typeof args[1] === "object" ? args[1] : null;
      if (meta && meta.listenerId) {{
        const rec = webRequestListeners.get(meta.listenerId);
        if (!rec) return null;
        const ret = rec.fn(details);
        return ret === undefined ? null : ret;
      }}
      // Fallback: invoke all listeners registered for this stage
      const stage = pkt.event.slice("webRequest.".length);
      const fnMap = webRequestFnToId.get(stage);
      if (!fnMap) return null;
      let result = null;
      for (const fn of fnMap.keys()) {{
        const ret = fn(details);
        if (ret && typeof ret === "object") result = ret;
      }}
      return result;
    }}

    if ((pkt.event === "runtime.onConnect" || pkt.event === "runtime.onConnectExternal") && args[0] && args[0].portId) {{
      const port = wrapPort(args[0]);
      const set = eventListeners.get(pkt.event);
      if (set) for (const fn of set) fn(port);
      return null;
    }}
    if (pkt.event === "runtime.onPortMessage" && args[0] && args[0].portId) {{
      const set = eventListeners.get("port.onMessage:" + args[0].portId);
      if (set) for (const fn of set) fn(args[0].message, ports.get(args[0].portId));
      return null;
    }}
    if (pkt.event === "runtime.onPortDisconnect" && args[0] && args[0].portId) {{
      const port = ports.get(args[0].portId);
      ports.delete(args[0].portId);
      const set = eventListeners.get("port.onDisconnect:" + args[0].portId);
      if (set) for (const fn of set) fn(port);
      return null;
    }}
    if ((pkt.event === "runtime.onMessage" || pkt.event === "runtime.onMessageExternal") && args.length >= 2) {{
      const set = eventListeners.get(pkt.event);
      const meta = args[2] && typeof args[2] === "object" ? args[2] : null;
      const messageId = meta && typeof meta.messageId === "number" ? meta.messageId : null;
      let responded = false;
      let syncReply = undefined;
      let syncError = undefined;
      let inSyncDispatch = true;
      const sendResponse = (response) => {{
        if (responded) return;
        responded = true;
        if (inSyncDispatch) {{
          syncReply = response === undefined ? null : response;
        }} else if (messageId !== null) {{
          notifyHostFireAndForget("runtime.messageResponse", {{
            messageId,
            response: response === undefined ? null : response
          }});
        }}
      }};
      let keptOpen = false;
      if (set) {{
        for (const fn of set) {{
          try {{
            const ret = fn(args[0], args[1], sendResponse);
            if (ret === true) {{
              keptOpen = true;
            }} else if (ret && typeof ret.then === "function") {{
              keptOpen = true;
              ret.then(
                (val) => sendResponse(val),
                (err) => {{
                  if (!responded) {{
                    responded = true;
                    const msg = String(err && err.message ? err.message : err);
                    if (inSyncDispatch) {{
                      syncError = msg;
                    }} else if (messageId !== null) {{
                      notifyHostFireAndForget("runtime.messageResponse", {{ messageId, error: msg }});
                    }}
                  }}
                }}
              );
            }}
          }} catch (e) {{
            if (typeof console !== "undefined" && console.error) console.error(e);
          }}
        }}
      }}
      inSyncDispatch = false;
      if (syncError !== undefined) return {{ __webext_error: syncError }};
      if (responded) return {{ __webext_reply: syncReply }};
      if (keptOpen) return {{ __webext_pending: true }};
      return {{ __webext_no_reply: true }};
    }}

    const set = eventListeners.get(pkt.event);
    if (!set) return null;
    for (const fn of set) {{
      try {{
        fn(...args);
      }} catch (e) {{
        if (typeof console !== "undefined" && console.error) console.error(e);
      }}
    }}
    return null;
  }};

  function markSync(fn) {{
    fn.__webext_sync = true;
    return fn;
  }}

  function makeStorageArea(area) {{
    return {{
      get(keys) {{ return invoke("storage." + area + ".get", keys === undefined ? null : keys); }},
      set(items) {{ return invoke("storage." + area + ".set", items); }},
      remove(keys) {{ return invoke("storage." + area + ".remove", Array.isArray(keys) ? keys : [keys]); }},
      clear() {{ return invoke("storage." + area + ".clear", null); }},
      getBytesInUse(keys) {{ return invoke("storage." + area + ".getBytesInUse", keys === undefined ? null : keys); }}
    }};
  }}

  function makeActionNamespace(prefix) {{
    return {{
      setTitle(details) {{ return invoke(prefix + ".setTitle", details); }},
      getTitle(details) {{ return invoke(prefix + ".getTitle", details || {{}}); }},
      setPopup(details) {{ return invoke(prefix + ".setPopup", details); }},
      getPopup(details) {{ return invoke(prefix + ".getPopup", details || {{}}); }},
      setBadgeText(details) {{ return invoke(prefix + ".setBadgeText", details); }},
      getBadgeText(details) {{ return invoke(prefix + ".getBadgeText", details || {{}}); }},
      setBadgeBackgroundColor(details) {{ return invoke(prefix + ".setBadgeBackgroundColor", details); }},
      getBadgeBackgroundColor(details) {{ return invoke(prefix + ".getBadgeBackgroundColor", details || {{}}); }},
      setIcon(details) {{ return invoke(prefix + ".setIcon", details); }},
      enable(tabId) {{ return invoke(prefix + ".enable", tabId === undefined ? null : tabId); }},
      disable(tabId) {{ return invoke(prefix + ".disable", tabId === undefined ? null : tabId); }},
      isEnabled(details) {{ return invoke(prefix + ".isEnabled", details || {{}}); }},
      onClicked: makeEvent(prefix + ".onClicked")
    }};
  }}

  function makeMenusNamespace(prefix) {{
    return {{
      create: markSync(function (props, callback) {{
        const p = Object.assign({{}}, props || {{}});
        if (p.id === undefined || p.id === null) {{
          p.id = "menu-r" + REALM_NONCE + "-" + (nextMenuClientId++);
        }}
        const sync = invokeSync(prefix + ".create", p);
        if (sync.supported) {{
          if (typeof callback === "function") {{
            Promise.resolve().then(() => callback());
          }}
          return sync.deferred ? p.id : sync.result;
        }}
        invoke(prefix + ".create", p).then(
          () => {{ if (typeof callback === "function") callback(); }},
          (err) => {{
            if (typeof callback === "function") {{
              lastError = {{ message: err.message }};
              callback();
              lastError = null;
            }}
          }}
        );
        return p.id;
      }}),
      update(id, props) {{ return invoke(prefix + ".update", {{ id, updateProperties: props }}); }},
      remove(id) {{ return invoke(prefix + ".remove", id); }},
      removeAll() {{ return invoke(prefix + ".removeAll", null); }},
      onClicked: makeEvent(prefix + ".onClicked")
    }};
  }}

  const browserApi = {{
    runtime: {{
      id: EXT_ID,
      get lastError() {{ return lastError; }},
      getURL: markSync(function (path) {{
        const clean = String(path || "").replace(/^\/+/, "");
        return SCHEME + "://" + EXT_ID + "/" + clean;
      }}),
      getManifest: markSync(function () {{
        const sync = invokeSync("runtime.getManifest", null);
        if (sync.supported) {{
          return sync.result;
        }}
        return JSON.parse(JSON.stringify(INITIAL_MANIFEST_JSON));
      }}),
      getPlatformInfo() {{ return invoke("runtime.getPlatformInfo", null); }},
      getBrowserInfo() {{ return invoke("runtime.getBrowserInfo", null); }},
      openOptionsPage() {{ return invoke("runtime.openOptionsPage", null); }},
      reload() {{ return invoke("runtime.reload", null); }},
      sendMessage(extOrMsg, maybeMsg) {{
        const args = arguments.length >= 2 && typeof extOrMsg === "string"
          ? {{ extensionId: extOrMsg, message: maybeMsg, expectResponse: true }}
          : {{ message: extOrMsg, expectResponse: true }};
        return invoke("runtime.sendMessage", args);
      }},
      sendNativeMessage(application, message) {{
        return invoke("runtime.sendNativeMessage", {{ application, message }});
      }},
      connect: markSync(function (extOrInfo, maybeInfo) {{
        const info = typeof extOrInfo === "string" ? (maybeInfo || {{}}) : (extOrInfo || {{}});
        const targetExt = typeof extOrInfo === "string" ? extOrInfo : undefined;
        const clientPortId = "cport-" + EXT_ID + "-r" + REALM_NONCE + "-" + (nextClientPortId++);
        const args = {{
          extensionId: targetExt,
          portId: clientPortId,
          connectInfo: info
        }};
        const sync = invokeSync("runtime.connect", args);
        if (sync.supported && !sync.deferred && sync.result && sync.result.portId) {{
          return wrapPort(sync.result);
        }}
        // Async / deferred host: return a live synchronous Port immediately backed by clientPortId
        const port = wrapPort({{ portId: clientPortId, name: info.name || "" }});
        if (!sync.deferred) {{
          invoke("runtime.connect", args).catch(() => {{}});
        }}
        return port;
      }}),
      onInstalled: makeEvent("runtime.onInstalled"),
      onStartup: makeEvent("runtime.onStartup"),
      onMessage: makeEvent("runtime.onMessage"),
      onMessageExternal: makeEvent("runtime.onMessageExternal"),
      onConnect: makeEvent("runtime.onConnect"),
      onConnectExternal: makeEvent("runtime.onConnectExternal")
    }},
    storage: {{
      local: makeStorageArea("local"),
      sync: makeStorageArea("sync"),
      session: makeStorageArea("session"),
      managed: makeStorageArea("managed"),
      onChanged: makeEvent("storage.onChanged")
    }},
    permissions: {{
      getAll() {{ return invoke("permissions.getAll", null); }},
      contains(perms) {{ return invoke("permissions.contains", perms); }},
      request(perms) {{ return invoke("permissions.request", perms); }},
      remove(perms) {{ return invoke("permissions.remove", perms); }},
      onAdded: makeEvent("permissions.onAdded"),
      onRemoved: makeEvent("permissions.onRemoved")
    }},
    i18n: {{
      getMessage: markSync(function (messageName, substitutions) {{
        const subs = substitutions === undefined ? [] : (Array.isArray(substitutions) ? substitutions.map(String) : [String(substitutions)]);
        const sync = invokeSync("i18n.getMessage", {{ messageName, substitutions: subs }});
        if (sync.supported) {{
          return typeof sync.result === "string" ? sync.result : "";
        }}
        return "";
      }}),
      getUILanguage: markSync(function () {{
        const sync = invokeSync("i18n.getUILanguage", null);
        if (sync.supported && typeof sync.result === "string") {{
          return sync.result;
        }}
        return INITIAL_UI_LOCALE;
      }}),
      getAcceptLanguages() {{ return invoke("i18n.getAcceptLanguages", null); }}
    }},
    tabs: {{
      get(tabId) {{ return invoke("tabs.get", tabId); }},
      query(queryInfo) {{ return invoke("tabs.query", queryInfo || {{}}); }},
      create(props) {{ return invoke("tabs.create", props || {{}}); }},
      update(tabId, props) {{ return invoke("tabs.update", {{ tabId, updateProperties: props || {{}} }}); }},
      remove(tabIds) {{ return invoke("tabs.remove", Array.isArray(tabIds) ? tabIds : [tabIds]); }},
      reload(tabId, props) {{ return invoke("tabs.reload", {{ tabId, reloadProperties: props || {{}} }}); }},
      duplicate(tabId) {{ return invoke("tabs.duplicate", tabId); }},
      discard(tabId) {{ return invoke("tabs.discard", tabId === undefined ? null : tabId); }},
      move(tabIds, moveProperties) {{ return invoke("tabs.move", {{ tabIds, moveProperties }}); }},
      captureVisibleTab(windowId, options) {{
        const args = typeof windowId === "object" && windowId !== null
          ? {{ windowId: null, options: windowId }}
          : {{ windowId: windowId === undefined ? null : windowId, options: options || {{}} }};
        return invoke("tabs.captureVisibleTab", args);
      }},
      sendMessage(tabId, message, options) {{ return invoke("tabs.sendMessage", {{ tabId, message, options: options || {{}}, expectResponse: true }}); }},
      connect: markSync(function (tabId, connectInfo) {{
        const info = connectInfo || {{}};
        const clientPortId = "tport-" + EXT_ID + "-r" + REALM_NONCE + "-" + (nextClientPortId++);
        const args = {{ tabId, portId: clientPortId, connectInfo: info }};
        const sync = invokeSync("tabs.connect", args);
        if (sync.supported && !sync.deferred && sync.result && sync.result.portId) {{
          return wrapPort(sync.result);
        }}
        const port = wrapPort({{ portId: clientPortId, name: info.name || "" }});
        if (!sync.deferred) {{
          invoke("tabs.connect", args).catch(() => {{}});
        }}
        return port;
      }}),
      executeScript(tabId, details) {{ return invoke("tabs.executeScript", {{ tabId, details }}); }},
      insertCSS(tabId, details) {{ return invoke("tabs.insertCSS", {{ tabId, details }}); }},
      removeCSS(tabId, details) {{ return invoke("tabs.removeCSS", {{ tabId, details }}); }},
      onCreated: makeEvent("tabs.onCreated"),
      onUpdated: makeEvent("tabs.onUpdated"),
      onRemoved: makeEvent("tabs.onRemoved"),
      onActivated: makeEvent("tabs.onActivated")
    }},
    windows: {{
      get(windowId, getInfo) {{ return invoke("windows.get", {{ windowId, getInfo: getInfo || {{}} }}); }},
      getCurrent(getInfo) {{ return invoke("windows.getCurrent", getInfo || {{}}); }},
      getLastFocused(getInfo) {{ return invoke("windows.getLastFocused", getInfo || {{}}); }},
      getAll(getInfo) {{ return invoke("windows.getAll", getInfo || {{}}); }},
      create(createData) {{ return invoke("windows.create", createData || {{}}); }},
      update(windowId, updateInfo) {{ return invoke("windows.update", {{ windowId, updateInfo: updateInfo || {{}} }}); }},
      remove(windowId) {{ return invoke("windows.remove", windowId); }},
      onCreated: makeEvent("windows.onCreated"),
      onRemoved: makeEvent("windows.onRemoved"),
      onFocusChanged: makeEvent("windows.onFocusChanged")
    }},
    action: makeActionNamespace("action"),
    browserAction: makeActionNamespace("browserAction"),
    pageAction: makeActionNamespace("pageAction"),
    menus: makeMenusNamespace("menus"),
    contextMenus: makeMenusNamespace("contextMenus"),
    bookmarks: {{
      get(idOrIds) {{ return invoke("bookmarks.get", Array.isArray(idOrIds) ? idOrIds : [idOrIds]); }},
      getChildren(id) {{ return invoke("bookmarks.getChildren", id); }},
      getTree() {{ return invoke("bookmarks.getTree", null); }},
      getSubTree(id) {{ return invoke("bookmarks.getSubTree", id); }},
      search(query) {{ return invoke("bookmarks.search", query); }},
      create(details) {{ return invoke("bookmarks.create", details); }},
      update(id, changes) {{ return invoke("bookmarks.update", {{ id, changes }}); }},
      move(id, destination) {{ return invoke("bookmarks.move", {{ id, destination }}); }},
      remove(id) {{ return invoke("bookmarks.remove", id); }},
      removeTree(id) {{ return invoke("bookmarks.removeTree", id); }}
    }},
    history: {{
      search(query) {{ return invoke("history.search", query); }},
      getVisits(details) {{ return invoke("history.getVisits", details); }},
      addUrl(details) {{ return invoke("history.addUrl", details); }},
      deleteUrl(details) {{ return invoke("history.deleteUrl", details); }},
      deleteRange(range) {{ return invoke("history.deleteRange", range); }},
      deleteAll() {{ return invoke("history.deleteAll", null); }}
    }},
    scripting: {{
      executeScript(injection) {{ return invoke("scripting.executeScript", injection); }},
      insertCSS(injection) {{ return invoke("scripting.insertCSS", injection); }},
      removeCSS(injection) {{ return invoke("scripting.removeCSS", injection); }},
      registerContentScripts(scripts) {{ return invoke("scripting.registerContentScripts", scripts); }},
      updateContentScripts(scripts) {{ return invoke("scripting.updateContentScripts", scripts); }},
      unregisterContentScripts(filter) {{ return invoke("scripting.unregisterContentScripts", filter || {{}}); }},
      getRegisteredContentScripts(filter) {{ return invoke("scripting.getRegisteredContentScripts", filter || {{}}); }}
    }},
    webRequest: {{
      handlerBehaviorChanged() {{ return invoke("webRequest.handlerBehaviorChanged", null); }},
      onBeforeRequest: makeWebRequestEvent("onBeforeRequest"),
      onBeforeSendHeaders: makeWebRequestEvent("onBeforeSendHeaders"),
      onSendHeaders: makeWebRequestEvent("onSendHeaders"),
      onHeadersReceived: makeWebRequestEvent("onHeadersReceived"),
      onAuthRequired: makeWebRequestEvent("onAuthRequired"),
      onBeforeRedirect: makeWebRequestEvent("onBeforeRedirect"),
      onResponseStarted: makeWebRequestEvent("onResponseStarted"),
      onCompleted: makeWebRequestEvent("onCompleted"),
      onErrorOccurred: makeWebRequestEvent("onErrorOccurred")
    }},
    declarativeNetRequest: {{
      updateDynamicRules(options) {{ return invoke("declarativeNetRequest.updateDynamicRules", options); }},
      getDynamicRules() {{ return invoke("declarativeNetRequest.getDynamicRules", null); }},
      updateSessionRules(options) {{ return invoke("declarativeNetRequest.updateSessionRules", options); }},
      getSessionRules() {{ return invoke("declarativeNetRequest.getSessionRules", null); }},
      updateEnabledRulesets(options) {{ return invoke("declarativeNetRequest.updateEnabledRulesets", options); }},
      getEnabledRulesets() {{ return invoke("declarativeNetRequest.getEnabledRulesets", null); }},
      isRegexSupported(options) {{ return invoke("declarativeNetRequest.isRegexSupported", options); }}
    }},
    cookies: {{
      get(details) {{ return invoke("cookies.get", details); }},
      getAll(filter) {{ return invoke("cookies.getAll", filter || {{}}); }},
      set(details) {{ return invoke("cookies.set", details); }},
      remove(details) {{ return invoke("cookies.remove", details); }},
      getAllCookieStores() {{ return invoke("cookies.getAllCookieStores", null); }},
      onChanged: makeEvent("cookies.onChanged")
    }},
    alarms: {{
      create(nameOrInfo, maybeInfo) {{
        const args = typeof nameOrInfo === "string"
          ? {{ name: nameOrInfo, alarmInfo: maybeInfo || {{}} }}
          : {{ name: "", alarmInfo: nameOrInfo || {{}} }};
        return invoke("alarms.create", args);
      }},
      get(name) {{ return invoke("alarms.get", name || ""); }},
      getAll() {{ return invoke("alarms.getAll", null); }},
      clear(name) {{ return invoke("alarms.clear", name || ""); }},
      clearAll() {{ return invoke("alarms.clearAll", null); }},
      onAlarm: makeEvent("alarms.onAlarm")
    }},
    webNavigation: {{
      getFrame(details) {{ return invoke("webNavigation.getFrame", details); }},
      getAllFrames(details) {{ return invoke("webNavigation.getAllFrames", details); }},
      onBeforeNavigate: makeEvent("webNavigation.onBeforeNavigate"),
      onCommitted: makeEvent("webNavigation.onCommitted"),
      onDOMContentLoaded: makeEvent("webNavigation.onDOMContentLoaded"),
      onCompleted: makeEvent("webNavigation.onCompleted"),
      onErrorOccurred: makeEvent("webNavigation.onErrorOccurred"),
      onHistoryStateUpdated: makeEvent("webNavigation.onHistoryStateUpdated"),
      onReferenceFragmentUpdated: makeEvent("webNavigation.onReferenceFragmentUpdated")
    }},
    commands: {{
      getAll() {{ return invoke("commands.getAll", null); }},
      onCommand: makeEvent("commands.onCommand")
    }},
    notifications: {{
      create(idOrOpts, maybeOpts) {{
        const args = typeof idOrOpts === "string"
          ? {{ notificationId: idOrOpts, options: maybeOpts }}
          : {{ options: idOrOpts }};
        return invoke("notifications.create", args);
      }},
      update(notificationId, options) {{ return invoke("notifications.update", {{ notificationId, options }}); }},
      clear(notificationId) {{ return invoke("notifications.clear", notificationId); }},
      getAll() {{ return invoke("notifications.getAll", null); }},
      onClicked: makeEvent("notifications.onClicked"),
      onClosed: makeEvent("notifications.onClosed"),
      onButtonClicked: makeEvent("notifications.onButtonClicked")
    }},
    downloads: {{
      download(options) {{ return invoke("downloads.download", options); }},
      search(query) {{ return invoke("downloads.search", query || {{}}); }},
      pause(id) {{ return invoke("downloads.pause", id); }},
      resume(id) {{ return invoke("downloads.resume", id); }},
      cancel(id) {{ return invoke("downloads.cancel", id); }},
      erase(query) {{ return invoke("downloads.erase", query || {{}}); }},
      open(id) {{ return invoke("downloads.open", id); }},
      show(id) {{ return invoke("downloads.show", id); }},
      onCreated: makeEvent("downloads.onCreated"),
      onChanged: makeEvent("downloads.onChanged")
    }},
    sidePanel: {{
      setOptions(options) {{ return invoke("sidePanel.setOptions", options); }},
      getOptions(options) {{ return invoke("sidePanel.getOptions", options || {{}}); }},
      setPanelBehavior(behavior) {{ return invoke("sidePanel.setPanelBehavior", behavior); }},
      getPanelBehavior() {{ return invoke("sidePanel.getPanelBehavior", null); }},
      open(options) {{ return invoke("sidePanel.open", options); }}
    }},
    offscreen: {{
      createDocument(params) {{ return invoke("offscreen.createDocument", params); }},
      closeDocument() {{ return invoke("offscreen.closeDocument", null); }},
      hasDocument() {{ return invoke("offscreen.hasDocument", null); }}
    }},
    management: {{
      getSelf() {{ return invoke("management.getSelf", null); }},
      get(id) {{ return invoke("management.get", id); }},
      getAll() {{ return invoke("management.getAll", null); }},
      setEnabled(id, enabled) {{ return invoke("management.setEnabled", {{ id, enabled }}); }},
      uninstallSelf() {{ return invoke("management.uninstallSelf", null); }},
      getPermissionWarningsByManifest(manifestStr) {{ return invoke("management.getPermissionWarningsByManifest", manifestStr); }}
    }}
  }};

  function wrapChromeCallbackProxy(target) {{
    return new Proxy(target, {{
      get(obj, prop) {{
        const val = obj[prop];
        if (typeof val === "function") {{
          if (val.__webext_sync) {{
            return val.bind(obj);
          }}
          return function (...args) {{
            const last = args[args.length - 1];
            if (typeof last === "function") {{
              const cb = args.pop();
              Promise.resolve(val.apply(obj, args)).then(
                (res) => {{ lastError = null; cb(res); }},
                (err) => {{ lastError = {{ message: err.message }}; cb(undefined); lastError = null; }}
              );
              return;
            }}
            return val.apply(obj, args);
          }};
        }}
        if (val && typeof val === "object" && typeof val.addListener !== "function") {{
          return wrapChromeCallbackProxy(val);
        }}
        return val;
      }}
    }});
  }}

  global.browser = browserApi;
  if ({expose_chrome}) {{
    global.chrome = wrapChromeCallbackProxy(browserApi);
  }}
}})({target_expr});
"#
    )
}
