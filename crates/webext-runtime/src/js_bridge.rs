use webext_core::{CallerContext, ExtensionId};

/// Configuration for generating an engine-agnostic JavaScript WebExtension API shim.
#[derive(Debug, Clone)]
pub struct JsBridgeConfig {
    pub caller: CallerContext,
    pub extension_url_scheme: String,
    /// Expose both `globalThis.browser` (Promise-based) and `globalThis.chrome` (callback + Promise).
    pub expose_chrome_alias: bool,
}

impl JsBridgeConfig {
    pub fn new(caller: CallerContext, extension_url_scheme: impl Into<String>) -> Self {
        Self {
            caller,
            extension_url_scheme: extension_url_scheme.into(),
            expose_chrome_alias: true,
        }
    }

    pub fn extension_id(&self) -> &ExtensionId {
        &self.caller.extension_id
    }
}

/// Generates a self-contained ES2020 JavaScript shim exposing `browser.*` (and optionally `chrome.*`)
/// over a minimal two-function native host bridge:
///
/// 1. Host JS engine registers `globalThis.__webext_invoke(requestJson)` which forwards the JSON
///    string to `ExtensionManager::dispatch_rpc_json` and invokes `globalThis.__webext_resolve(responseJson)`
///    (either synchronously or asynchronously on the realm's microtask/event loop).
/// 2. Host JS engine forwards incoming `EventPacket` JSON strings from `EventSink` into
///    `globalThis.__webext_dispatch_event(eventPacketJson)`.
pub fn generate_js_bridge_shim(config: &JsBridgeConfig) -> String {
    let caller_json = serde_json::to_string(&config.caller).unwrap_or_else(|_| "{}".to_owned());
    let ext_id_json =
        serde_json::to_string(config.caller.extension_id.as_str()).unwrap_or_else(|_| "\"\"".to_owned());
    let scheme_json =
        serde_json::to_string(&config.extension_url_scheme).unwrap_or_else(|_| "\"webext\"".to_owned());
    let expose_chrome = if config.expose_chrome_alias {
        "true"
    } else {
        "false"
    };

    format!(
        r#"(function (global) {{
  "use strict";
  const CALLER = {caller_json};
  const EXT_ID = {ext_id_json};
  const SCHEME = {scheme_json};
  let nextReqId = 1;
  const pending = new Map();
  const eventListeners = new Map();
  const ports = new Map();

  let lastError = null;

  function invoke(method, args) {{
    return new Promise((resolve, reject) => {{
      const request_id = nextReqId++;
      pending.set(request_id, {{ resolve, reject }});
      const payload = JSON.stringify({{
        request_id,
        method,
        args: args === undefined ? null : args,
        caller: CALLER
      }});
      if (typeof global.__webext_invoke !== "function") {{
        pending.delete(request_id);
        reject(new Error("webext-rs host bridge __webext_invoke is not installed"));
        return;
      }}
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
    }});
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

  function makeEvent(eventName) {{
    if (!eventListeners.has(eventName)) {{
      eventListeners.set(eventName, new Set());
    }}
    const set = eventListeners.get(eventName);
    return {{
      addListener(fn) {{
        if (typeof fn === "function") set.add(fn);
      }},
      removeListener(fn) {{
        set.delete(fn);
      }},
      hasListener(fn) {{
        return set.has(fn);
      }},
      hasListeners() {{
        return set.size > 0;
      }}
    }};
  }}

  function wrapPort(portInfo) {{
    const onMessage = makeEvent("port.onMessage:" + portInfo.portId);
    const onDisconnect = makeEvent("port.onDisconnect:" + portInfo.portId);
    const port = {{
      name: portInfo.name,
      sender: portInfo.sender || undefined,
      onMessage,
      onDisconnect,
      postMessage(msg) {{
        invoke("runtime.portPostMessage", {{ portId: portInfo.portId, message: msg }});
      }},
      disconnect() {{
        ports.delete(portInfo.portId);
        invoke("runtime.portDisconnect", {{ portId: portInfo.portId }});
      }}
    }};
    ports.set(portInfo.portId, port);
    return port;
  }}

  global.__webext_dispatch_event = function (packetJson) {{
    const pkt = typeof packetJson === "string" ? JSON.parse(packetJson) : packetJson;
    const args = Array.isArray(pkt.args) ? pkt.args : [];
    if (pkt.event === "runtime.onConnect" && args[0] && args[0].portId) {{
      const port = wrapPort(args[0]);
      const set = eventListeners.get("runtime.onConnect");
      if (set) for (const fn of set) fn(port);
      return;
    }}
    if (pkt.event === "runtime.onPortMessage" && args[0] && args[0].portId) {{
      const set = eventListeners.get("port.onMessage:" + args[0].portId);
      if (set) for (const fn of set) fn(args[0].message, ports.get(args[0].portId));
      return;
    }}
    if (pkt.event === "runtime.onPortDisconnect" && args[0] && args[0].portId) {{
      const port = ports.get(args[0].portId);
      ports.delete(args[0].portId);
      const set = eventListeners.get("port.onDisconnect:" + args[0].portId);
      if (set) for (const fn of set) fn(port);
      return;
    }}
    if ((pkt.event === "runtime.onMessage" || pkt.event === "runtime.onMessageExternal") && args.length >= 2) {{
      const set = eventListeners.get(pkt.event);
      const meta = args[2] && typeof args[2] === "object" ? args[2] : null;
      const messageId = meta && typeof meta.messageId === "number" ? meta.messageId : null;
      let responded = false;
      const sendResponse = (response) => {{
        if (responded || messageId === null) return;
        responded = true;
        invoke("runtime.messageResponse", {{ messageId, response: response === undefined ? null : response }});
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
                  if (!responded && messageId !== null) {{
                    responded = true;
                    invoke("runtime.messageResponse", {{ messageId, error: String(err && err.message ? err.message : err) }});
                  }}
                }}
              );
            }}
          }} catch (e) {{
            if (typeof console !== "undefined" && console.error) console.error(e);
          }}
        }}
      }}
      if (!keptOpen && !responded && messageId !== null) {{
        sendResponse(null);
      }}
      return;
    }}
    const set = eventListeners.get(pkt.event);
    if (!set) return;
    for (const fn of set) {{
      try {{
        fn(...args);
      }} catch (e) {{
        if (typeof console !== "undefined" && console.error) console.error(e);
      }}
    }}
  }};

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
      create(props) {{ return invoke(prefix + ".create", props); }},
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
      getURL(path) {{
        const clean = String(path || "").replace(/^\/+/, "");
        return SCHEME + "://" + EXT_ID + "/" + clean;
      }},
      getManifest() {{ return invoke("runtime.getManifest", null); }},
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
      connect(extOrInfo, maybeInfo) {{
        const args = typeof extOrInfo === "string"
          ? {{ extensionId: extOrInfo, connectInfo: maybeInfo || {{}} }}
          : {{ connectInfo: extOrInfo || {{}} }};
        const pendingPort = invoke("runtime.connect", args).then(wrapPort);
        return pendingPort;
      }},
      onInstalled: makeEvent("runtime.onInstalled"),
      onStartup: makeEvent("runtime.onStartup"),
      onMessage: makeEvent("runtime.onMessage"),
      onConnect: makeEvent("runtime.onConnect")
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
      getMessage(messageName, substitutions) {{
        const subs = substitutions === undefined ? [] : (Array.isArray(substitutions) ? substitutions : [String(substitutions)]);
        return invoke("i18n.getMessage", {{ messageName, substitutions: subs }});
      }},
      getUILanguage() {{ return invoke("i18n.getUILanguage", null); }},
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
      sendMessage(tabId, message, options) {{ return invoke("tabs.sendMessage", {{ tabId, message, options: options || {{}}, expectResponse: true }}); }},
      connect(tabId, connectInfo) {{ return invoke("tabs.connect", {{ tabId, connectInfo: connectInfo || {{}} }}).then(wrapPort); }},
      executeScript(tabId, details) {{ return invoke("tabs.executeScript", {{ tabId, details }}); }},
      insertCSS(tabId, details) {{ return invoke("tabs.insertCSS", {{ tabId, details }}); }},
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
      onBeforeRequest: makeEvent("webRequest.onBeforeRequest"),
      onBeforeSendHeaders: makeEvent("webRequest.onBeforeSendHeaders"),
      onHeadersReceived: makeEvent("webRequest.onHeadersReceived"),
      onCompleted: makeEvent("webRequest.onCompleted")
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
}})(globalThis);
"#
    )
}
