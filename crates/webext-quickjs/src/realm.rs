use rquickjs::{Context, Ctx, Function, Null, Object, Promise, Runtime, Value as JsValue};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use webext_core::{CallerContext, EventPacket, WebExtError, WebExtResult};

/// Non-blocking callback invoked by a [`QuickJsRealm`] whenever JS calls `__webext_invoke`
/// or `__webext_invoke_sync`.
///
/// - The [`CallerContext`] is always the **host-bound trusted caller** associated with this realm.
/// - Returning `Some(response_json)` resolves the call immediately.
/// - Returning `None` leaves the JS Promise pending until the host event loop completes the
///   underlying async operation and calls [`QuickJsRealm::resolve_rpc`].
pub type RpcBridgeFn = Rc<dyn Fn(&CallerContext, &str) -> Option<String>>;

struct InUseGuard<'a>(&'a Cell<bool>);
impl Drop for InUseGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// An isolated QuickJS execution realm (background worker, popup, options page, or content script)
/// bound to a single host-trusted [`CallerContext`].
///
/// Completely non-blocking: never parks the thread. Re-entrant events or RPC resolutions arriving
/// while this realm is active on the call stack are queued and flushed cooperatively in [`Self::pump`].
pub struct QuickJsRealm {
    pub caller: CallerContext,
    runtime: Runtime,
    context: Context,
    in_use: Cell<bool>,
    pending_events: RefCell<VecDeque<EventPacket>>,
    pending_resolutions: RefCell<VecDeque<String>>,
    console_logs: Rc<RefCell<Vec<String>>>,
}

impl QuickJsRealm {
    /// Creates a new isolated QuickJS realm, installs host-bound non-blocking `__webext_invoke`
    /// and `__webext_invoke_sync` native bindings, and evaluates the generated WebExtension JS shim.
    pub fn new(
        caller: CallerContext,
        shim_js: &str,
        async_bridge: RpcBridgeFn,
        sync_bridge: RpcBridgeFn,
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
            pending_resolutions: RefCell::new(VecDeque::new()),
            console_logs: console_logs.clone(),
        };

        realm.with_ctx(|ctx| -> WebExtResult<()> {
            let globals = ctx.globals();

            let console = Object::new(ctx.clone())
                .map_err(|e| WebExtError::Internal(format!("QuickJS console init: {e}")))?;
            let logs_for_log = console_logs.clone();
            let log_fn = Function::new(ctx.clone(), move |msg: rquickjs::Coerced<String>| {
                logs_for_log.borrow_mut().push(msg.0);
            })
            .map_err(|e| WebExtError::Internal(e.to_string()))?;
            let logs_for_err = console_logs.clone();
            let err_fn = Function::new(ctx.clone(), move |msg: rquickjs::Coerced<String>| {
                logs_for_err.borrow_mut().push(format!("[error] {}", msg.0));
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

            // Host-bound non-blocking __webext_invoke: returns Option<String>.
            // `Some(json)` resolves immediately; `None` (JS undefined) leaves the Promise pending
            // until the host event loop finishes and invokes `QuickJsRealm::resolve_rpc(json)`.
            let caller_async = caller.clone();
            let invoke_fn =
                Function::new(ctx.clone(), move |req_json: String| -> Option<String> {
                    async_bridge(&caller_async, &req_json)
                })
                .map_err(|e| WebExtError::Internal(e.to_string()))?;
            globals
                .set("__webext_invoke", invoke_fn)
                .map_err(|e| WebExtError::Internal(e.to_string()))?;

            // Host-bound non-blocking __webext_invoke_sync for synchronous spec APIs.
            let caller_sync = caller;
            let invoke_sync_fn =
                Function::new(ctx.clone(), move |req_json: String| -> Option<String> {
                    sync_bridge(&caller_sync, &req_json)
                })
                .map_err(|e| WebExtError::Internal(e.to_string()))?;
            globals
                .set("__webext_invoke_sync", invoke_sync_fn)
                .map_err(|e| WebExtError::Internal(e.to_string()))?;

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

    pub(crate) fn with_raw_ctx<R>(&self, f: impl FnOnce(Ctx<'_>) -> R) -> R {
        self.with_ctx(f)
    }

    /// Resolves a previously pending async RPC call inside this realm by invoking
    /// `globalThis.__webext_resolve(responseJson)` and pumping microtasks.
    pub fn resolve_rpc(&self, response_json: &str) -> WebExtResult<()> {
        if self.in_use.get() {
            self.pending_resolutions
                .borrow_mut()
                .push_back(response_json.to_owned());
            return Ok(());
        }
        self.resolve_rpc_now(response_json)?;
        self.pump()
    }

    fn resolve_rpc_now(&self, response_json: &str) -> WebExtResult<()> {
        self.with_ctx(|ctx| -> WebExtResult<()> {
            let globals = ctx.globals();
            let resolve_fn: Function = globals
                .get("__webext_resolve")
                .map_err(|e| WebExtError::Internal(format!("missing __webext_resolve: {e}")))?;
            resolve_fn
                .call::<_, ()>((response_json.to_owned(),))
                .map_err(|e| format_js_exception(&ctx, e))?;
            Ok(())
        })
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

    /// Starts an async JavaScript block without blocking for external pending host futures.
    /// Poll completion with [`Self::poll_eval_async_result`].
    pub fn start_eval_async(&self, source: &str) -> WebExtResult<()> {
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

        self.pump()
    }

    /// Checks whether the async JS block started by [`Self::start_eval_async`] has settled.
    /// Returns `Ok(None)` if it is still awaiting a pending host RPC.
    pub fn poll_eval_async_result(&self) -> WebExtResult<Option<Value>> {
        self.with_ctx(|ctx| -> WebExtResult<Option<Value>> {
            let globals = ctx.globals();
            let done: bool = globals.get("__webext_eval_done").unwrap_or(false);
            if !done {
                return Ok(None);
            }
            let err: Option<String> = globals.get("__webext_eval_err").unwrap_or(None);
            if let Some(e) = err {
                return Err(WebExtError::HostError(format!("JS exception: {e}")));
            }
            let ok_json: Option<String> = globals.get("__webext_eval_ok").unwrap_or(None);
            match ok_json {
                Some(s) => Ok(Some(serde_json::from_str(&s)?)),
                None => Ok(Some(Value::Null)),
            }
        })
    }

    /// Convenience helper for async JS blocks whose host RPCs complete immediately.
    /// For host operations that suspend asynchronously across event-loop turns, use
    /// [`crate::QuickJsExtensionRunner::eval_async`] instead.
    pub fn eval_async_json(&self, source: &str) -> WebExtResult<Value> {
        self.start_eval_async(source)?;
        self.poll_eval_async_result()?.ok_or_else(|| {
            WebExtError::Internal(
                "async JS evaluation is still pending on an async host operation; await QuickJsExtensionRunner::eval_async instead".into(),
            )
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
    /// If this realm is currently executing on the call stack, the event is queued and delivered
    /// once the active JS frame exits.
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
                let _ = globals.set("__webext_ev_val", Null);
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

    /// Pumps pending RPC resolutions, QuickJS microtask jobs, and queued re-entrant events until idle.
    pub fn pump(&self) -> WebExtResult<()> {
        let mut rounds = 0usize;
        loop {
            rounds += 1;
            if rounds > 1_000 {
                return Err(WebExtError::Internal(
                    "exceeded QuickJS event pump iteration limit".into(),
                ));
            }
            let mut progressed = false;

            while let Some(resp_json) = self.pending_resolutions.borrow_mut().pop_front() {
                self.resolve_rpc_now(&resp_json)?;
                progressed = true;
            }

            if self.runtime.is_job_pending() {
                self.drain_jobs_only()?;
                progressed = true;
            }

            if let Some(ev) = self.pending_events.borrow_mut().pop_front() {
                let _ = self.dispatch_event_now(&ev)?;
                progressed = true;
            }

            if !progressed {
                break;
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
