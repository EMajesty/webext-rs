use crate::realm::QuickJsRealm;
use rquickjs::{Context, Ctx, Function, Runtime};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use webext_core::{WebExtError, WebExtResult};

/// A single DOM element node stored inside [`SharedDom`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DomNode {
    pub handle: u64,
    pub tag: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attributes: HashMap<String, String>,
    pub text_content: String,
    pub attached: bool,
}

/// Shared DOM tree backing a browser tab, accessible from BOTH the web page's `MAIN` JS world
/// and extension content scripts' `ISOLATED` JS worlds without sharing JS globals or prototypes.
#[derive(Debug, Clone)]
pub struct DomDocument {
    pub url: String,
    pub title: String,
    pub root_attributes: HashMap<String, String>,
    pub root_classes: Vec<String>,
    pub nodes: Vec<DomNode>,
    pub injected_css: Vec<String>,
    next_handle: u64,
}

impl DomDocument {
    pub fn new(url: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            title: title.into(),
            root_attributes: HashMap::new(),
            root_classes: Vec::new(),
            nodes: Vec::new(),
            injected_css: Vec::new(),
            next_handle: 1,
        }
    }

    pub fn add_element(
        &mut self,
        tag: impl Into<String>,
        id: Option<&str>,
        text: impl Into<String>,
    ) -> u64 {
        let handle = self.next_handle;
        self.next_handle += 1;
        let mut attrs = HashMap::new();
        if let Some(id_str) = id {
            attrs.insert("id".into(), id_str.to_owned());
        }
        self.nodes.push(DomNode {
            handle,
            tag: tag.into().to_ascii_uppercase(),
            id: id.map(str::to_owned),
            classes: Vec::new(),
            attributes: attrs,
            text_content: text.into(),
            attached: true,
        });
        handle
    }

    pub fn find_by_id(&self, id: &str) -> Option<&DomNode> {
        self.nodes
            .iter()
            .find(|n| n.attached && n.id.as_deref() == Some(id))
    }

    pub fn query_selector(&self, selector: &str) -> Option<&DomNode> {
        let sel = selector.trim();
        if let Some(id) = sel.strip_prefix('#') {
            return self.find_by_id(id);
        }
        if let Some(cls) = sel.strip_prefix('.') {
            return self
                .nodes
                .iter()
                .find(|n| n.attached && n.classes.iter().any(|c| c == cls));
        }
        let upper = sel.to_ascii_uppercase();
        self.nodes.iter().find(|n| n.attached && n.tag == upper)
    }
}

pub type SharedDom = Rc<RefCell<DomDocument>>;

/// An isolated `MAIN` JS world belonging to a web page (no `browser.*` / `chrome.*` extension APIs),
/// sharing only [`SharedDom`] with extension content-script `ISOLATED` worlds.
pub struct PageMainWorld {
    pub dom: SharedDom,
    runtime: Runtime,
    context: Context,
}

impl PageMainWorld {
    pub fn new(dom: SharedDom) -> WebExtResult<Self> {
        let runtime = Runtime::new()
            .map_err(|e| WebExtError::Internal(format!("QuickJS page runtime: {e}")))?;
        let context = Context::full(&runtime)
            .map_err(|e| WebExtError::Internal(format!("QuickJS page context: {e}")))?;
        context.with(|ctx| install_dom_into_ctx(&ctx, dom.clone()))?;
        Ok(Self {
            dom,
            runtime,
            context,
        })
    }

    /// Evaluates page JavaScript (or an MV3 `world: "MAIN"` content script) inside the page's JS world.
    pub fn eval_json(&self, source: &str) -> WebExtResult<serde_json::Value> {
        let raw = self.context.with(|ctx| -> WebExtResult<String> {
            let val: rquickjs::Value = ctx
                .eval(source)
                .map_err(|e| WebExtError::HostError(format!("MAIN world JS error: {e}")))?;
            if val.is_undefined() || val.is_null() {
                return Ok("null".into());
            }
            match ctx.json_stringify(val) {
                Ok(Some(s)) => s.to_string().map_err(|e| WebExtError::Internal(e.to_string())),
                _ => Ok("null".into()),
            }
        })?;
        while self.runtime.is_job_pending() {
            let _ = self.runtime.execute_pending_job();
        }
        serde_json::from_str(&raw).map_err(WebExtError::from)
    }
}

/// Attaches the live [`SharedDom`] bindings (`window`, `document`) onto an extension content-script
/// [`QuickJsRealm`], giving it full DOM access while keeping its JS globals/prototypes completely
/// isolated from [`PageMainWorld`].
pub fn attach_shared_dom(realm: &QuickJsRealm, dom: SharedDom) -> WebExtResult<()> {
    realm.with_raw_ctx(|ctx| install_dom_into_ctx(&ctx, dom))
}

fn install_dom_into_ctx(ctx: &Ctx<'_>, dom: SharedDom) -> WebExtResult<()> {
    let globals = ctx.globals();

    let d1 = dom.clone();
    globals
        .set(
            "__dom_get_title",
            Function::new(ctx.clone(), move || d1.borrow().title.clone())
                .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d2 = dom.clone();
    globals
        .set(
            "__dom_set_title",
            Function::new(ctx.clone(), move |t: String| {
                d2.borrow_mut().title = t;
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d3 = dom.clone();
    globals
        .set(
            "__dom_get_url",
            Function::new(ctx.clone(), move || d3.borrow().url.clone())
                .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d4 = dom.clone();
    globals
        .set(
            "__dom_query",
            Function::new(ctx.clone(), move |sel: String| -> Option<u64> {
                d4.borrow().query_selector(&sel).map(|n| n.handle)
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d5 = dom.clone();
    globals
        .set(
            "__dom_create",
            Function::new(ctx.clone(), move |tag: String| -> u64 {
                let mut doc = d5.borrow_mut();
                let handle = doc.next_handle;
                doc.next_handle += 1;
                doc.nodes.push(DomNode {
                    handle,
                    tag: tag.to_ascii_uppercase(),
                    id: None,
                    classes: Vec::new(),
                    attributes: HashMap::new(),
                    text_content: String::new(),
                    attached: false,
                });
                handle
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d6 = dom.clone();
    globals
        .set(
            "__dom_append",
            Function::new(ctx.clone(), move |handle: u64| {
                if let Some(n) = d6.borrow_mut().nodes.iter_mut().find(|n| n.handle == handle) {
                    n.attached = true;
                }
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d7 = dom.clone();
    globals
        .set(
            "__dom_remove",
            Function::new(ctx.clone(), move |handle: u64| {
                if let Some(n) = d7.borrow_mut().nodes.iter_mut().find(|n| n.handle == handle) {
                    n.attached = false;
                }
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d8 = dom.clone();
    globals
        .set(
            "__dom_get_text",
            Function::new(ctx.clone(), move |handle: u64| -> String {
                d8.borrow()
                    .nodes
                    .iter()
                    .find(|n| n.handle == handle)
                    .map(|n| n.text_content.clone())
                    .unwrap_or_default()
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d9 = dom.clone();
    globals
        .set(
            "__dom_set_text",
            Function::new(ctx.clone(), move |handle: u64, txt: String| {
                if let Some(n) = d9.borrow_mut().nodes.iter_mut().find(|n| n.handle == handle) {
                    n.text_content = txt;
                }
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d10 = dom.clone();
    globals
        .set(
            "__dom_get_attr",
            Function::new(ctx.clone(), move |handle: u64, key: String| -> Option<String> {
                if handle == 0 {
                    return d10.borrow().root_attributes.get(&key).cloned();
                }
                d10.borrow()
                    .nodes
                    .iter()
                    .find(|n| n.handle == handle)
                    .and_then(|n| n.attributes.get(&key).cloned())
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d11 = dom.clone();
    globals
        .set(
            "__dom_set_attr",
            Function::new(ctx.clone(), move |handle: u64, key: String, val: String| {
                let mut doc = d11.borrow_mut();
                if handle == 0 {
                    doc.root_attributes.insert(key, val);
                    return;
                }
                if let Some(n) = doc.nodes.iter_mut().find(|n| n.handle == handle) {
                    if key == "id" {
                        n.id = Some(val.clone());
                    }
                    n.attributes.insert(key, val);
                }
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let d12 = dom;
    globals
        .set(
            "__dom_get_tag",
            Function::new(ctx.clone(), move |handle: u64| -> String {
                d12.borrow()
                    .nodes
                    .iter()
                    .find(|n| n.handle == handle)
                    .map(|n| n.tag.clone())
                    .unwrap_or_default()
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?,
        )
        .map_err(|e| WebExtError::Internal(e.to_string()))?;

    let dom_shim = r##"
        (function (global) {
            global.window = global;
            function wrapElement(handle) {
                if (handle === null || handle === undefined) return null;
                return {
                    __handle: handle,
                    get tagName() { return handle === 0 ? "HTML" : __dom_get_tag(handle); },
                    get id() { return __dom_get_attr(handle, "id") || ""; },
                    set id(v) { __dom_set_attr(handle, "id", String(v)); },
                    get textContent() { return __dom_get_text(handle); },
                    set textContent(v) { __dom_set_text(handle, String(v)); },
                    getAttribute(k) { const v = __dom_get_attr(handle, String(k)); return v === undefined ? null : v; },
                    setAttribute(k, v) { __dom_set_attr(handle, String(k), String(v)); },
                    remove() { __dom_remove(handle); },
                    appendChild(child) { if (child && child.__handle) __dom_append(child.__handle); return child; }
                };
            }
            const rootEl = wrapElement(0);
            global.document = {
                get title() { return __dom_get_title(); },
                set title(v) { __dom_set_title(String(v)); },
                get URL() { return __dom_get_url(); },
                location: { get href() { return __dom_get_url(); } },
                documentElement: rootEl,
                head: rootEl,
                body: rootEl,
                getElementById(id) { return wrapElement(__dom_query("#" + id)); },
                querySelector(sel) { return wrapElement(__dom_query(String(sel))); },
                createElement(tag) { return wrapElement(__dom_create(String(tag))); }
            };
        })(globalThis);
    "##;
    ctx.eval::<(), _>(dom_shim)
        .map_err(|e| WebExtError::Internal(format!("DOM shim init failed: {e}")))?;
    Ok(())
}
