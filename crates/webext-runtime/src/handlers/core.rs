use crate::dispatcher::RpcDispatcher;
use crate::extension::LoadedExtension;
use crate::messaging::port_message_payload;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use webext_core::api::storage::{StorageAreaName, StorageKeys};
use webext_core::{
    ApiPermission, CallerContext, EventPacket, ExtensionId, PermissionSet, PortId, WebExtError,
    WebExtResult,
};
use webext_host::BrowserHost;

pub fn dispatch_events<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    caller: &CallerContext,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    #[derive(Deserialize)]
    struct EventSubArgs {
        event: String,
    }
    let parsed: EventSubArgs = RpcDispatcher::<H>::parse_args(&format!("__events.{method}"), args)?;
    match method {
        "addListener" => {
            d.manager
                .register_event_listener(ext.id.clone(), caller.context_id.clone(), parsed.event);
            Ok(Value::Null)
        }
        "removeListener" => {
            d.manager
                .events
                .write()
                .unwrap()
                .unsubscribe(&ext.id, &caller.context_id, &parsed.event);
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod {
            method: format!("__events.{method}"),
        }),
    }
}

pub async fn dispatch_runtime<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    caller: &CallerContext,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    match method {
        "getManifest" => Ok(ext.manifest.raw.clone()),
        "getURL" => {
            let path: String = RpcDispatcher::<H>::parse_args("runtime.getURL", args)?;
            Ok(json!(d.manager.extension_url(&ext.id, &path)))
        }
        "getPlatformInfo" => {
            let info = d.manager.host.runtime().platform_info().await?;
            Ok(json!(info))
        }
        "getBrowserInfo" => {
            let info = d.manager.host.runtime().browser_info().await?;
            Ok(json!(info))
        }
        "openOptionsPage" => {
            let options = ext.manifest.options_ui.as_ref().ok_or_else(|| {
                WebExtError::NotFound("extension does not declare an options page".into())
            })?;
            let url = d.manager.extension_url(&ext.id, &options.page);
            d.manager
                .host
                .runtime()
                .open_options_page(&ext.id, &url, options.open_in_tab)
                .await?;
            Ok(Value::Null)
        }
        "reload" => {
            d.manager.host.runtime().reload_extension(&ext.id).await?;
            Ok(Value::Null)
        }
        "sendMessage" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct SendMsgArgs {
                #[serde(default)]
                extension_id: Option<ExtensionId>,
                message: Value,
                #[serde(default)]
                expect_response: bool,
            }
            let parsed: SendMsgArgs =
                RpcDispatcher::<H>::parse_args("runtime.sendMessage", args)?;
            let target_ext = parsed.extension_id.unwrap_or_else(|| ext.id.clone());
            // Verify target extension exists & is enabled
            let _ = d.require_enabled_extension(&target_ext)?;
            let sender = d.build_sender(caller).await;
            let event = if target_ext == ext.id {
                "runtime.onMessage"
            } else {
                "runtime.onMessageExternal"
            };
            if parsed.expect_response {
                let (msg_id, mut rx) = d.manager.messaging.write().unwrap().register_pending_message();
                let meta = json!({ "messageId": msg_id });
                let reply_res = d
                    .manager
                    .emit_to_extension_except_with_reply(
                        &target_ext,
                        Some(&caller.context_id),
                        event,
                        vec![parsed.message, json!(sender), meta],
                    )
                    .await;
                match reply_res {
                    Err(e) => {
                        d.manager
                            .messaging
                            .write()
                            .unwrap()
                            .cancel_pending_message(msg_id);
                        return Err(e);
                    }
                    Ok(Some(val)) => {
                        if let Some(reply) = val.get("__webext_reply") {
                            d.manager
                                .messaging
                                .write()
                                .unwrap()
                                .cancel_pending_message(msg_id);
                            return Ok(reply.clone());
                        }
                        if let Some(err_str) = val.get("__webext_error").and_then(Value::as_str) {
                            d.manager
                                .messaging
                                .write()
                                .unwrap()
                                .cancel_pending_message(msg_id);
                            return Err(WebExtError::HostError(err_str.to_owned()));
                        }
                        if val.get("__webext_no_reply").and_then(Value::as_bool) == Some(true) {
                            d.manager
                                .messaging
                                .write()
                                .unwrap()
                                .cancel_pending_message(msg_id);
                            return Ok(Value::Null);
                        }
                        // Otherwise fall through to await async reply via `rx`
                    }
                    Ok(None) => {
                        // EventSink did not return an inline reply; check if messageResponse already arrived
                        if let Ok(Some(ready)) = rx.try_recv() {
                            return match ready {
                                Ok(v) => Ok(v),
                                Err(err_msg) => Err(WebExtError::HostError(err_msg)),
                            };
                        }
                    }
                }
                match rx.await {
                    Ok(Ok(reply)) => Ok(reply),
                    Ok(Err(err_msg)) => Err(WebExtError::HostError(err_msg)),
                    Err(_) => Ok(Value::Null),
                }
            } else {
                d.manager
                    .emit_to_extension_except(
                        &target_ext,
                        Some(&caller.context_id),
                        event,
                        vec![parsed.message, json!(sender)],
                    )
                    .await?;
                Ok(json!({ "delivered": true }))
            }
        }
        "messageResponse" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct MsgRespArgs {
                message_id: u64,
                #[serde(default)]
                response: Value,
                #[serde(default)]
                error: Option<String>,
            }
            let parsed: MsgRespArgs =
                RpcDispatcher::<H>::parse_args("runtime.messageResponse", args)?;
            let res = match parsed.error {
                Some(err) => Err(err),
                None => Ok(parsed.response),
            };
            let resolved = d
                .manager
                .messaging
                .write()
                .unwrap()
                .resolve_pending_message(parsed.message_id, res);
            Ok(json!({ "resolved": resolved }))
        }
        "sendNativeMessage" => {
            d.require_api_permission(
                ext,
                ApiPermission::NativeMessaging,
                "runtime.sendNativeMessage",
            )?;
            #[derive(Deserialize)]
            struct NativeArgs {
                application: String,
                message: Value,
            }
            let parsed: NativeArgs =
                RpcDispatcher::<H>::parse_args("runtime.sendNativeMessage", args)?;
            d.manager
                .host
                .runtime()
                .send_native_message(&ext.id, &parsed.application, parsed.message)
                .await
        }
        "connect" => {
            #[derive(Deserialize, Default)]
            #[serde(rename_all = "camelCase")]
            struct ConnectArgs {
                #[serde(default)]
                extension_id: Option<ExtensionId>,
                #[serde(default)]
                port_id: Option<PortId>,
                #[serde(default)]
                connect_info: ConnectInfo,
            }
            #[derive(Deserialize, Default)]
            struct ConnectInfo {
                #[serde(default)]
                name: String,
            }
            let parsed: ConnectArgs = if args.is_null() {
                ConnectArgs::default()
            } else {
                RpcDispatcher::<H>::parse_args("runtime.connect", args)?
            };
            let target_ext = parsed.extension_id.unwrap_or_else(|| ext.id.clone());
            let _ = d.require_enabled_extension(&target_ext)?;
            let sender = d.build_sender(caller).await;
            let port = d.manager.messaging.write().unwrap().open_port(
                parsed.port_id,
                parsed.connect_info.name,
                ext.id.clone(),
                caller.context_id.clone(),
                target_ext.clone(),
                None,
                sender,
            );
            let event = if target_ext == ext.id {
                "runtime.onConnect"
            } else {
                "runtime.onConnectExternal"
            };
            d.manager
                .emit_to_extension_except(
                    &target_ext,
                    Some(&caller.context_id),
                    event,
                    vec![json!(port.info)],
                )
                .await?;
            Ok(json!(port.info))
        }
        "portPostMessage" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct PortMsgArgs {
                port_id: PortId,
                message: Value,
            }
            let parsed: PortMsgArgs =
                RpcDispatcher::<H>::parse_args("runtime.portPostMessage", args)?;
            let port = d.manager.messaging.read().unwrap().get_port(&parsed.port_id)?.clone();
            let payload = port_message_payload(&parsed.port_id, parsed.message);
            // Route to the opposite endpoint of the port
            if caller.context_id == port.source_context {
                d.manager
                    .emit_to_extension_except(
                        &port.target_extension,
                        Some(&caller.context_id),
                        "runtime.onPortMessage",
                        payload,
                    )
                    .await?;
            } else {
                d.manager
                    .emit_direct(EventPacket::for_context(
                        port.source_extension,
                        port.source_context,
                        "runtime.onPortMessage",
                        payload,
                    ))
                    .await?;
            }
            Ok(Value::Null)
        }
        "portDisconnect" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct PortDiscArgs {
                port_id: PortId,
            }
            let parsed: PortDiscArgs =
                RpcDispatcher::<H>::parse_args("runtime.portDisconnect", args)?;
            if let Some(port) = d
                .manager
                .messaging
                .write()
                .unwrap()
                .close_port(&parsed.port_id)
            {
                let payload = vec![json!({ "portId": parsed.port_id })];
                if caller.context_id == port.source_context {
                    d.manager
                        .emit_to_extension_except(
                            &port.target_extension,
                            Some(&caller.context_id),
                            "runtime.onPortDisconnect",
                            payload,
                        )
                        .await?;
                } else {
                    d.manager
                        .emit_direct(EventPacket::for_context(
                            port.source_extension,
                            port.source_context,
                            "runtime.onPortDisconnect",
                            payload,
                        ))
                        .await?;
                }
            }
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod {
            method: format!("runtime.{method}"),
        }),
    }
}

pub async fn dispatch_storage<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    _caller: &CallerContext,
    rest: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full_method = format!("storage.{rest}");
    d.require_api_permission(ext, ApiPermission::Storage, &full_method)?;
    let storage = d.manager.host.storage().ok_or_else(|| WebExtError::UnsupportedApi {
        api: "storage".into(),
    })?;

    let (area_str, op) = rest
        .split_once('.')
        .ok_or_else(|| WebExtError::UnsupportedMethod {
            method: full_method.clone(),
        })?;

    let area = match area_str {
        "local" => StorageAreaName::Local,
        "sync" => StorageAreaName::Sync,
        "session" => StorageAreaName::Session,
        "managed" => StorageAreaName::Managed,
        _ => {
            return Err(WebExtError::UnsupportedMethod {
                method: full_method,
            })
        }
    };

    match op {
        "get" => {
            let keys = if args.is_null() {
                StorageKeys::All
            } else {
                RpcDispatcher::<H>::parse_args(&full_method, args)?
            };
            let map = storage.get(&ext.id, area, keys).await?;
            Ok(json!(map))
        }
        "set" => {
            if area == StorageAreaName::Managed {
                return Err(WebExtError::PermissionDenied {
                    permission: "storage.managed is read-only".into(),
                    method: full_method,
                });
            }
            let items: HashMap<String, Value> = RpcDispatcher::<H>::parse_args(&full_method, args)?;
            // Enforce WebExtension storage quotas
            let quota =
                area.default_quota(ext.permissions.has_api(&ApiPermission::UnlimitedStorage));
            let mut incoming_bytes = 0usize;
            for (k, v) in &items {
                let item_bytes = k.len() + serde_json::to_string(v)?.len();
                if let Some(per_item) = quota.quota_bytes_per_item {
                    if item_bytes > per_item {
                        return Err(WebExtError::QuotaExceeded {
                            area: area.as_str().to_owned(),
                            reason: format!(
                                "item '{k}' ({item_bytes} bytes) exceeds per-item limit of {per_item} bytes"
                            ),
                        });
                    }
                }
                incoming_bytes = incoming_bytes.saturating_add(item_bytes);
            }
            if quota.quota_bytes < usize::MAX || quota.max_items.is_some() {
                let existing = storage.get(&ext.id, area, StorageKeys::All).await?;
                let mut total_bytes = 0usize;
                let mut key_count = existing.len();
                for (k, v) in &existing {
                    if !items.contains_key(k) {
                        total_bytes = total_bytes
                            .saturating_add(k.len() + serde_json::to_string(v)?.len());
                    }
                }
                for k in items.keys() {
                    if !existing.contains_key(k) {
                        key_count += 1;
                    }
                }
                total_bytes = total_bytes.saturating_add(incoming_bytes);
                if total_bytes > quota.quota_bytes {
                    return Err(WebExtError::QuotaExceeded {
                        area: area.as_str().to_owned(),
                        reason: format!(
                            "total storage size ({total_bytes} bytes) exceeds quota ({} bytes)",
                            quota.quota_bytes
                        ),
                    });
                }
                if let Some(max_items) = quota.max_items {
                    if key_count > max_items {
                        return Err(WebExtError::QuotaExceeded {
                            area: area.as_str().to_owned(),
                            reason: format!(
                                "item count ({key_count}) exceeds max_items ({max_items})"
                            ),
                        });
                    }
                }
            }
            let changes = storage.set(&ext.id, area, items).await?;
            if !changes.is_empty() {
                d.manager
                    .emit_to_extension(
                        &ext.id,
                        "storage.onChanged",
                        vec![json!(changes), json!(area.as_str())],
                    )
                    .await?;
            }
            Ok(Value::Null)
        }
        "remove" => {
            if area == StorageAreaName::Managed {
                return Err(WebExtError::PermissionDenied {
                    permission: "storage.managed is read-only".into(),
                    method: full_method,
                });
            }
            let keys: Vec<String> = match args {
                Value::String(s) => vec![s],
                other => RpcDispatcher::<H>::parse_args(&full_method, other)?,
            };
            let changes = storage.remove(&ext.id, area, keys).await?;
            if !changes.is_empty() {
                d.manager
                    .emit_to_extension(
                        &ext.id,
                        "storage.onChanged",
                        vec![json!(changes), json!(area.as_str())],
                    )
                    .await?;
            }
            Ok(Value::Null)
        }
        "clear" => {
            if area == StorageAreaName::Managed {
                return Err(WebExtError::PermissionDenied {
                    permission: "storage.managed is read-only".into(),
                    method: full_method,
                });
            }
            let changes = storage.clear(&ext.id, area).await?;
            if !changes.is_empty() {
                d.manager
                    .emit_to_extension(
                        &ext.id,
                        "storage.onChanged",
                        vec![json!(changes), json!(area.as_str())],
                    )
                    .await?;
            }
            Ok(Value::Null)
        }
        "getBytesInUse" => {
            let keys: Option<Vec<String>> = match args {
                Value::Null => None,
                Value::String(s) => Some(vec![s]),
                other => Some(RpcDispatcher::<H>::parse_args(&full_method, other)?),
            };
            let bytes = storage.get_bytes_in_use(&ext.id, area, keys).await?;
            Ok(json!(bytes))
        }
        _ => Err(WebExtError::UnsupportedMethod {
            method: full_method,
        }),
    }
}

pub async fn dispatch_permissions<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    _caller: &CallerContext,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    match method {
        "getAll" => Ok(json!(ext.permissions.effective())),
        "contains" => {
            let req: PermissionSet = RpcDispatcher::<H>::parse_args("permissions.contains", args)?;
            Ok(json!(ext.permissions.effective().contains_subset(&req)))
        }
        "request" => {
            let req: PermissionSet = RpcDispatcher::<H>::parse_args("permissions.request", args)?;
            if !ext.permissions.is_requestable(&req) {
                return Err(WebExtError::PermissionDenied {
                    permission: "requested permissions are not declared in optional_permissions"
                        .into(),
                    method: "permissions.request".into(),
                });
            }
            let granted = match d.manager.host.permissions() {
                Some(host) => {
                    host.prompt_optional_permissions(&ext.id, &ext.manifest.name, &req)
                        .await?
                }
                None => false,
            };
            if granted {
                let added = {
                    let mut map = d.manager.extensions.write().unwrap();
                    let loaded = map
                        .get_mut(&ext.id)
                        .ok_or_else(|| WebExtError::ExtensionNotFound(ext.id.to_string()))?;
                    loaded.permissions.grant_optional(&req)
                };
                if !added.is_empty() {
                    d.manager
                        .emit_to_extension(&ext.id, "permissions.onAdded", vec![json!(added)])
                        .await?;
                }
            }
            Ok(json!(granted))
        }
        "remove" => {
            let req: PermissionSet = RpcDispatcher::<H>::parse_args("permissions.remove", args)?;
            let removed = {
                let mut map = d.manager.extensions.write().unwrap();
                let loaded = map
                    .get_mut(&ext.id)
                    .ok_or_else(|| WebExtError::ExtensionNotFound(ext.id.to_string()))?;
                loaded.permissions.revoke_optional(&req)
            };
            if !removed.is_empty() {
                d.manager
                    .emit_to_extension(&ext.id, "permissions.onRemoved", vec![json!(removed)])
                    .await?;
                Ok(json!(true))
            } else {
                Ok(json!(false))
            }
        }
        _ => Err(WebExtError::UnsupportedMethod {
            method: format!("permissions.{method}"),
        }),
    }
}

pub async fn dispatch_i18n<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    _caller: &CallerContext,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    match method {
        "getMessage" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct GetMsgArgs {
                message_name: String,
                #[serde(default)]
                substitutions: Vec<String>,
            }
            let parsed: GetMsgArgs = RpcDispatcher::<H>::parse_args("i18n.getMessage", args)?;
            let ui_locale = d.manager.host.runtime().ui_locale();
            let text = ext
                .locales
                .get_message(
                    &parsed.message_name,
                    &parsed.substitutions,
                    &ui_locale,
                    ext.id.as_str(),
                )
                .unwrap_or_default();
            Ok(json!(text))
        }
        "getUILanguage" => Ok(json!(d.manager.host.runtime().ui_locale())),
        "getAcceptLanguages" => {
            let langs = d.manager.host.runtime().accept_languages().await?;
            Ok(json!(langs))
        }
        _ => Err(WebExtError::UnsupportedMethod {
            method: format!("i18n.{method}"),
        }),
    }
}
