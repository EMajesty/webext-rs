use rquickjs::{Context, Ctx, Function, Object, Promise, Runtime, Value as JsValue};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll, Wake, Waker};
use webext_core::{CallerContext, EventPacket, WebExtError, WebExtResult};

/// Callback invoked by a [`QuickJsRealm`] whenever JS calls `__webext_invoke` or `__webext_invoke_sync`.
///
/// The [`CallerContext`] passed as the first argument is always the **host-bound trusted caller**
/// associated with this realm — never deserialized from untrusted JS JSON.
pub type RpcBridgeFn = Rc<dyn Fn(&CallerContext, &str) -> String>;

/// Re-entrant single-thread future executor that can be nested safely across
/// `Rust -> JS -> Rust -> JS` callbacks without hitting `futures_executor::LocalPool`'s
/// `EnterError` thread-local guard.
pub fn block_on_reentrant<F: Future>(fut: F) -> F::Output {
    struct ThreadParker(std::thread::Thread);
    impl Wake for ThreadParker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadParker(std::thread::current())));
    let mut cx = TaskContext::from_waker(&waker);
    let mut pinned = pin!(fut);
    loop {
        match pinned.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park(),
        }
    }
}

struct InUseGuard<'a>(&'a Cell<bool>);
impl Drop for InUseGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// An isolated QuickJS execution realm (background worker, popup, options page, or content script)
/// bound to a single host-trusted [`CallerContext`].
pub struct QuickJsRealm {
    pub caller: CallerContext,
    runtime: Runtime,
    context: Context,
    in_use: Cell<bool>,
    pending_events: RefCell<VecDeque<EventPacket>>,
    console_logs: Rc<RefCell<Vec<String>>>,
}

impl QuickJsRealm {
    /// Creates a new isolated QuickJS realm, installs host-bound `__webext_invoke` and
    /// `__webext_invoke_sync` native bindings, and evaluates the generated WebExtension JS shim.
    pub fn new(
        caller: CallerContext,
        shim_js: &str,
        rpc_bridge: RpcBridgeFn,
    ) -> WebExtResult<Self> {
        let runtime = Runtime::new()
            .map_err(|e| WebExtError::Internal(format!("failed to create QuickJS runtime: {e}")))?;
        let context = Context::full(&runtime)
            .map_err(|e| WebExtError::Internal(format!("failed to create QuickJS context: {e}")))?;
        let console_logs = Rc::new(RefCell::new(Vec::new()));

        let realm = Self {
            caller: caller.clone(),
            runtime,
            context,
            in_use: Cell::new(false),
            pending_events: RefCell::new(VecDeque::new()),
            console_logs: console_logs.clone(),
        };

        realm.with_ctx(|ctx| -> WebExtResult<()> {
            let globals = ctx.globals();

            // Minimal console.log / console.error capture for debugging extension scripts
            let console = Object::new(ctx.clone())
                .map_err(|e| WebExtError::Internal(format!("QuickJS console init: {e}")))?;
            let logs_for_log = console_logs.clone();
            let log_fn = Function::new(ctx.clone(), move |msg: String| {
                logs_for_log.borrow_mut().push(msg);
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?;
            let logs_for_err = console_logs.clone();
            let err_fn = Function::new(ctx.clone(), move |msg: String| {
                logs_for_err.borrow_mut().push(format!("[error] {msg}"));
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?;
            console
                .set("log", log_fn)
                .map_err(|e| WebExtError::Internal(e.to_string()))?;
            console
                .set("error", err_fn)
                .map_err(|e| WebExtError::Internal(e.to_string()))?;
            globals
                .set("console", console)
                .map_err(|e| WebExtError::Internal(e.to_string()))?;

            // Host-bound trusted __webext_invoke (async RPC — returns JSON string directly; shim resolves Promise)
            let bridge_async = rpc_bridge.clone();
            let caller_async = caller.clone();
            let invoke_fn = Function::new(ctx.clone(), move |req_json: String| -> String {
                bridge_async(&caller_async, &req_json)
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?;
            globals
                .set("__webext_invoke", invoke_fn)
                .map_err(|e| WebExtError::Internal(e.to_string()))?;

            // Host-bound trusted __webext_invoke_sync (synchronous RPC for getManifest/connect/i18n/menus/webRequest)
            let bridge_sync = rpc_bridge;
            let caller_sync = caller;
            let invoke_sync_fn = Function::new(ctx.clone(), move |req_json: String| -> String {
                bridge_sync(&caller_sync, &req_json)
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?;
            globals
                .set("__webext_invoke_sync", invoke_sync_fn)
                .map_err(|e| WebExtError::Internal(e.to_string()))?;

            // Evaluate the WebExtension compatibility shim (`browser.*` & `chrome.*`)
            eval_script_inner(&ctx, shim_js, "webext_bridge_shim.js")?;
            Ok(())
        })?;

        realm.pump()?;
        Ok(realm)
    }

    fn with_ctx<R>(&self, f: impl FnOnce(Ctx<'_>) -> R) -> R {
        self.in_use.set(true);
        let _guard = InUseGuard(&self.in_use);
        self.context.with(f)
    }

    /// Evaluates JavaScript source code in this realm, drains pending microtasks and queued events,
    /// and returns the JSON-serialized evaluation result.
    pub fn eval_json(&self, source: &str) -> WebExtResult<Value> {
        let raw_json = self.with_ctx(|ctx| -> WebExtResult<String> {
            let val = eval_script_inner(&ctx, source, "eval.js")?;
            js_value_to_json_string(&ctx, val)
        })?;
        self.pump()?;
        serde_json::from_str(&raw_json).map_err(WebExtError::from)
    }

    /// Evaluates an async JavaScript body (wrapped in an `async () => { ... }` IIFE),
    /// drains pending microtasks and queued events until settled, and returns the resolved JSON value.
    pub fn eval_async_json(&self, source: &str) -> WebExtResult<Value> {
        let wrapper = format!(
            r#"(function () {{
                globalThis.__webext_eval_done = false;
                globalThis.__webext_eval_ok = null;
                globalThis.__webext_eval_err = null;
                Promise.resolve((async () => {{
                    {source}
                }})()).then(
                    (v) => {{
                        globalThis.__webext_eval_done = true;
                        globalThis.__webext_eval_ok = JSON.stringify(v === undefined ? null : v);
                    }},
                    (e) => {{
                        globalThis.__webext_eval_done = true;
                        globalThis.__webext_eval_err = (e && e.code ? (e.code + ": ") : "") + String(e && e.message ? e.message : e);
                    }}
                );
            }})();"#
        );

        self.with_ctx(|ctx| -> WebExtResult<()> {
            let _ = eval_script_inner(&ctx, &wrapper, "eval_async.js")?;
            Ok(())
        })?;

        self.pump()?;

        self.with_ctx(|ctx| -> WebExtResult<Value> {
            let globals = ctx.globals();
            let done: bool = globals.get("__webext_eval_done").unwrap_or(false);
            if !done {
                return Err(WebExtError::Internal(
                    "async JS evaluation did not settle".into(),
                ));
            }
            let err: Option<String> = globals.get("__webext_eval_err").unwrap_or(None);
            if let Some(e) = err {
                return Err(WebExtError::HostError(format!("JS exception: {e}")));
            }
            let ok_json: Option<String> = globals.get("__webext_eval_ok").unwrap_or(None);
            match ok_json {
                Some(s) => serde_json::from_str(&s).map_err(WebExtError::from),
                None => Ok(Value::Null),
            }
        })
    }

    /// Evaluates an extension script file (such as `background.js` or `content.js`) and drains jobs/events.
    pub fn eval_file(&self, filename: &str, source: &str) -> WebExtResult<()> {
        self.with_ctx(|ctx| -> WebExtResult<()> {
            let _ = eval_script_inner(&ctx, source, filename)?;
            Ok(())
        })?;
        self.pump()
    }

    /// Delivers an [`EventPacket`] into `globalThis.__webext_dispatch_event`.
    ///
    /// If this realm is currently executing on the call stack (re-entrant self-event such as
    /// `storage.onChanged` or a synchronous reply on an active `Port`), the event is queued and
    /// delivered on the very next turn once the active JS frame finishes — matching browser event-loop
    /// semantics and preventing QuickJS `RefCell` re-entrancy panics.
    pub fn dispatch_event(&self, event: &EventPacket) -> WebExtResult<Option<Value>> {
        if self.in_use.get() {
            self.pending_events.borrow_mut().push_back(event.clone());
            return Ok(None);
        }
        let reply = self.dispatch_event_now(event)?;
        self.pump()?;
        Ok(reply)
    }

    fn dispatch_event_now(&self, event: &EventPacket) -> WebExtResult<Option<Value>> {
        let packet_json = serde_json::to_string(event)?;

        enum DispatchOutcome {
            Immediate(String),
            PendingPromise,
        }

        let outcome = self.with_ctx(|ctx| -> WebExtResult<DispatchOutcome> {
            let globals = ctx.globals();
            let dispatch_fn: Function = globals
                .get("__webext_dispatch_event")
                .map_err(|e| WebExtError::Internal(format!("missing __webext_dispatch_event: {e}")))?;
            let val: JsValue = dispatch_fn
                .call((packet_json,))
                .map_err(|e| format_js_exception(&ctx, e))?;

            if let Some(promise) = val.clone().into_promise() {
                let _ = globals.set("__webext_ev_done", false);
                let _ = globals.set("__webext_ev_val", rquickjs::Null);
                let _ = globals.set("__webext_ev_promise", promise);
                let attach = r#"
                    globalThis.__webext_ev_promise.then(
                        (v) => {
                            globalThis.__webext_ev_done = true;
                            globalThis.__webext_ev_val = JSON.stringify(v === undefined ? null : v);
                        },
                        () => {
                            globalThis.__webext_ev_done = true;
                            globalThis.__webext_ev_val = "null";
                        }
                    );
                "#;
                let _ = eval_script_inner(&ctx, attach, "event_promise.js")?;
                Ok(DispatchOutcome::PendingPromise)
            } else {
                Ok(DispatchOutcome::Immediate(js_value_to_json_string(&ctx, val)?))
            }
        })?;

        self.drain_jobs_only()?;

        let raw_json = match outcome {
            DispatchOutcome::Immediate(s) => s,
            DispatchOutcome::PendingPromise => self.with_ctx(|ctx| -> WebExtResult<String> {
                let globals = ctx.globals();
                let done: bool = globals.get("__webext_ev_done").unwrap_or(false);
                if done {
                    let s: Option<String> = globals.get("__webext_ev_val").unwrap_or(None);
                    Ok(s.unwrap_or_else(|| "null".to_owned()))
                } else {
                    Ok("null".to_owned())
                }
            })?,
        };

        let val: Value = serde_json::from_str(&raw_json)?;
        if val.is_null() {
            Ok(None)
        } else {
            Ok(Some(val))
        }
    }

    /// Pumps both QuickJS microtask jobs AND any queued re-entrant events until idle.
    pub fn pump(&self) -> WebExtResult<()> {
        let mut rounds = 0usize;
        loop {
            rounds += 1;
            if rounds > 1_000 {
                return Err(WebExtError::Internal(
                    "exceeded QuickJS event pump iteration limit".into(),
                ));
            }
            self.drain_jobs_only()?;
            let next_ev = self.pending_events.borrow_mut().pop_front();
            match next_ev {
                Some(ev) => {
                    let _ = self.dispatch_event_now(&ev)?;
                }
                None => {
                    if !self.runtime.is_job_pending() {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    fn drain_jobs_only(&self) -> WebExtResult<()> {
        let mut guard = 0usize;
        while self.runtime.is_job_pending() {
            guard += 1;
            if guard > 10_000 {
                return Err(WebExtError::Internal(
                    "exceeded QuickJS microtask job limit".into(),
                ));
            }
            self.in_use.set(true);
            let _guard = InUseGuard(&self.in_use);
            match self.runtime.execute_pending_job() {
                Ok(true) => continue,
                Ok(false) => break,
                Err(err) => {
                    return Err(WebExtError::HostError(format!(
                        "unhandled QuickJS promise rejection: {err:?}"
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn console_logs(&self) -> Vec<String> {
        self.console_logs.borrow().clone()
    }
}

fn eval_script_inner<'js>(ctx: &Ctx<'js>, source: &str, filename: &str) -> WebExtResult<JsValue<'js>> {
    ctx.eval_with_options::<JsValue<'js>, _>(source, rquickjs::context::EvalOptions::default())
        .map_err(|e| {
            let detail = format_js_exception(ctx, e);
            WebExtError::HostError(format!("{filename}: {detail}"))
        })
}

fn js_value_to_json_string<'js>(ctx: &Ctx<'js>, val: JsValue<'js>) -> WebExtResult<String> {
    if val.is_undefined() || val.is_null() {
        return Ok("null".to_owned());
    }
    match ctx.json_stringify(val) {
        Ok(Some(js_str)) => js_str
            .to_string()
            .map_err(|e| WebExtError::Internal(e.to_string())),
        Ok(None) => Ok("null".to_owned()),
        Err(e) => Err(format_js_exception(ctx, e)),
    }
}

fn format_js_exception(ctx: &Ctx<'_>, err: rquickjs::Error) -> WebExtError {
    if let rquickjs::Error::Exception = err {
        let exc = ctx.catch();
        if let Some(ex_obj) = exc.as_exception() {
            let msg = ex_obj
                .message()
                .unwrap_or_else(|| "JS exception".to_owned());
            let stack = ex_obj.stack().unwrap_or_default();
            if stack.is_empty() {
                return WebExtError::HostError(msg);
            }
            return WebExtError::HostError(format!("{msg}\n{stack}"));
        }
        return WebExtError::HostError(format!("JS exception: {exc:?}"));
    }
    WebExtError::HostError(format!("QuickJS error: {err}"))
}

#[allow(dead_code)]
type _PromiseCheck<'js> = Promise<'js>;
