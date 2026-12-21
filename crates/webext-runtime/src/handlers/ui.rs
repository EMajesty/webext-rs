use crate::dispatcher::RpcDispatcher;
use crate::extension::LoadedExtension;
use crate::manager::tab_for_extension;
use serde::Deserialize;
use serde_json::{json, Value};
use webext_core::api::action::{
    ActionTabDetails, SetBadgeColorDetails, SetBadgeTextDetails, SetIconDetails, SetPopupDetails,
    SetTitleDetails,
};
use webext_core::api::bookmarks::{
    BookmarkSearchQuery, CreateBookmarkDetails, MoveBookmarkDestination, UpdateBookmarkDetails,
};
use webext_core::api::history::{AddHistoryUrlDetails, HistoryDeleteRange, HistorySearchQuery};
use webext_core::api::menus::{CreateMenuProperties, UpdateMenuProperties};
use webext_core::api::scripting::{
    CssInjection, ExecutionWorld, InjectionTarget, ScriptInjection, StyleOrigin,
};
use webext_core::api::tabs::{
    CaptureVisibleTabOptions, CreateTabProperties, MoveTabProperties, ReloadTabProperties,
    TabQueryInfo, UpdateTabProperties,
};
use webext_core::api::windows::{CreateWindowData, UpdateWindowInfo, WindowGetInfo};
use webext_core::{
    ApiPermission, BookmarkId, CallerContext, MenuItemId, TabId, WebExtError, WebExtResult,
    WindowId,
};
use webext_host::BrowserHost;

pub async fn dispatch_tabs<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    caller: &CallerContext,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let tabs = d.manager.host.tabs().ok_or_else(|| WebExtError::UnsupportedApi {
        api: "tabs".into(),
    })?;

    match method {
        "get" => {
            let tab_id: TabId = RpcDispatcher::<H>::parse_args("tabs.get", args)?;
            let tab = tabs.get(tab_id).await?;
            Ok(json!(tab_for_extension(ext, &tab)))
        }
        "query" => {
            let query: TabQueryInfo = if args.is_null() {
                TabQueryInfo::default()
            } else {
                RpcDispatcher::<H>::parse_args("tabs.query", args)?
            };
            let list = tabs.query(query).await?;
            let filtered: Vec<_> = list.iter().map(|t| tab_for_extension(ext, t)).collect();
            Ok(json!(filtered))
        }
        "create" => {
            let props: CreateTabProperties = if args.is_null() {
                CreateTabProperties::default()
            } else {
                RpcDispatcher::<H>::parse_args("tabs.create", args)?
            };
            let created = tabs.create(props).await?;
            Ok(json!(tab_for_extension(ext, &created)))
        }
        "update" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct UpdateArgs {
                #[serde(default)]
                tab_id: Option<TabId>,
                #[serde(default)]
                update_properties: UpdateTabProperties,
            }
            let parsed: UpdateArgs = RpcDispatcher::<H>::parse_args("tabs.update", args)?;
            let tab_id = match parsed.tab_id {
                Some(id) => id,
                None => tabs
                    .get_active_tab()
                    .await?
                    .map(|t| t.id)
                    .ok_or_else(|| WebExtError::NotFound("no active tab".into()))?,
            };
            let updated = tabs.update(tab_id, parsed.update_properties).await?;
            Ok(json!(tab_for_extension(ext, &updated)))
        }
        "remove" => {
            let tab_ids: Vec<TabId> = match args {
                Value::Number(_) => vec![RpcDispatcher::<H>::parse_args("tabs.remove", args)?],
                other => RpcDispatcher::<H>::parse_args("tabs.remove", other)?,
            };
            tabs.remove(tab_ids).await?;
            Ok(Value::Null)
        }
        "reload" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ReloadArgs {
                #[serde(default)]
                tab_id: Option<TabId>,
                #[serde(default)]
                reload_properties: ReloadTabProperties,
            }
            let parsed: ReloadArgs = if args.is_null() {
                ReloadArgs {
                    tab_id: None,
                    reload_properties: ReloadTabProperties::default(),
                }
            } else {
                RpcDispatcher::<H>::parse_args("tabs.reload", args)?
            };
            let tab_id = match parsed.tab_id {
                Some(id) => id,
                None => tabs
                    .get_active_tab()
                    .await?
                    .map(|t| t.id)
                    .ok_or_else(|| WebExtError::NotFound("no active tab".into()))?,
            };
            tabs.reload(tab_id, parsed.reload_properties).await?;
            Ok(Value::Null)
        }
        "duplicate" => {
            let tab_id: TabId = RpcDispatcher::<H>::parse_args("tabs.duplicate", args)?;
            let dup = tabs.duplicate(tab_id).await?;
            Ok(json!(tab_for_extension(ext, &dup)))
        }
        "discard" => {
            let tab_id: Option<TabId> = if args.is_null() {
                None
            } else {
                Some(RpcDispatcher::<H>::parse_args("tabs.discard", args)?)
            };
            let discarded = tabs.discard(tab_id).await?;
            Ok(json!(discarded.map(|t| tab_for_extension(ext, &t))))
        }
        "move" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct MoveArgs {
                tab_ids: Value,
                move_properties: MoveTabProperties,
            }
            let parsed: MoveArgs = RpcDispatcher::<H>::parse_args("tabs.move", args)?;
            let single = parsed.tab_ids.is_number();
            let ids: Vec<TabId> = if single {
                vec![RpcDispatcher::<H>::parse_args("tabs.move", parsed.tab_ids)?]
            } else {
                RpcDispatcher::<H>::parse_args("tabs.move", parsed.tab_ids)?
            };
            let moved = tabs.move_tabs(ids, parsed.move_properties).await?;
            let redacted: Vec<_> = moved.iter().map(|t| tab_for_extension(ext, t)).collect();
            if single {
                Ok(json!(redacted.into_iter().next()))
            } else {
                Ok(json!(redacted))
            }
        }
        "captureVisibleTab" => {
            #[derive(Deserialize, Default)]
            #[serde(rename_all = "camelCase")]
            struct CaptureArgs {
                #[serde(default)]
                window_id: Option<WindowId>,
                #[serde(default)]
                options: CaptureVisibleTabOptions,
            }
            let parsed: CaptureArgs = if args.is_null() {
                CaptureArgs::default()
            } else {
                RpcDispatcher::<H>::parse_args("tabs.captureVisibleTab", args)?
            };
            if let Some(active) = tabs.get_active_tab().await? {
                if let Some(url) = active.url.as_deref() {
                    d.require_host_permission(ext, url, Some(active.id))?;
                }
            }
            let data_url = tabs
                .capture_visible_tab(parsed.window_id, parsed.options)
                .await?;
            Ok(json!(data_url))
        }
        "sendMessage" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TabSendArgs {
                tab_id: TabId,
                message: Value,
                #[serde(default)]
                expect_response: bool,
            }
            let parsed: TabSendArgs = RpcDispatcher::<H>::parse_args("tabs.sendMessage", args)?;
            // Verify tab exists
            let _ = tabs.get(parsed.tab_id).await?;
            let sender = d.build_sender(caller).await;
            if parsed.expect_response {
                let (msg_id, mut rx) = d.manager.messaging.write().unwrap().register_pending_message();
                let meta = json!({ "targetTabId": parsed.tab_id, "messageId": msg_id });
                let reply_res = d
                    .manager
                    .emit_to_extension_except_with_reply(
                        &ext.id,
                        Some(&caller.context_id),
                        "runtime.onMessage",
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
                    }
                    Ok(None) => {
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
                        &ext.id,
                        Some(&caller.context_id),
                        "runtime.onMessage",
                        vec![
                            parsed.message,
                            json!(sender),
                            json!({ "targetTabId": parsed.tab_id }),
                        ],
                    )
                    .await?;
                Ok(json!({ "delivered": true }))
            }
        }
        "connect" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TabConnectArgs {
                tab_id: TabId,
                #[serde(default)]
                port_id: Option<webext_core::PortId>,
                #[serde(default)]
                connect_info: ConnectInfo,
            }
            #[derive(Deserialize, Default)]
            struct ConnectInfo {
                #[serde(default)]
                name: String,
            }
            let parsed: TabConnectArgs = RpcDispatcher::<H>::parse_args("tabs.connect", args)?;
            let _ = tabs.get(parsed.tab_id).await?;
            let sender = d.build_sender(caller).await;
            let port = d.manager.messaging.write().unwrap().open_port(
                parsed.port_id,
                parsed.connect_info.name,
                ext.id.clone(),
                caller.context_id.clone(),
                ext.id.clone(),
                Some(parsed.tab_id),
                sender,
            );
            d.manager
                .emit_to_extension_except(
                    &ext.id,
                    Some(&caller.context_id),
                    "runtime.onConnect",
                    vec![json!(port.info), json!({ "targetTabId": parsed.tab_id })],
                )
                .await?;
            Ok(json!(port.info))
        }
        // MV2 compatibility bridge -> ScriptingHost
        "executeScript" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Mv2ExecArgs {
                tab_id: TabId,
                details: Mv2ExecDetails,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Mv2ExecDetails {
                #[serde(default)]
                file: Option<String>,
                #[serde(default)]
                code: Option<String>,
                #[serde(default)]
                all_frames: bool,
            }
            let parsed: Mv2ExecArgs =
                RpcDispatcher::<H>::parse_args("tabs.executeScript", args)?;
            let tab = tabs.get(parsed.tab_id).await?;
            if let Some(url) = tab.url.as_deref() {
                d.require_host_permission(ext, url, Some(tab.id))?;
            }
            let scripting =
                d.manager
                    .host
                    .scripting()
                    .ok_or_else(|| WebExtError::UnsupportedApi {
                        api: "scripting".into(),
                    })?;
            let res = scripting
                .execute_script(
                    &ext.id,
                    ScriptInjection {
                        target: InjectionTarget {
                            tab_id: parsed.tab_id,
                            frame_ids: None,
                            all_frames: parsed.details.all_frames,
                        },
                        files: parsed.details.file.map(|f| vec![f]),
                        code: parsed.details.code,
                        func: None,
                        args: Vec::new(),
                        world: ExecutionWorld::Isolated,
                        inject_immediately: false,
                    },
                )
                .await?;
            // MV2 returns an array of raw result values
            let values: Vec<Value> = res.into_iter().map(|r| r.result).collect();
            Ok(json!(values))
        }
        "insertCSS" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Mv2CssArgs {
                tab_id: TabId,
                details: Mv2CssDetails,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Mv2CssDetails {
                #[serde(default)]
                file: Option<String>,
                #[serde(default)]
                code: Option<String>,
                #[serde(default)]
                all_frames: bool,
            }
            let parsed: Mv2CssArgs = RpcDispatcher::<H>::parse_args("tabs.insertCSS", args)?;
            let tab = tabs.get(parsed.tab_id).await?;
            if let Some(url) = tab.url.as_deref() {
                d.require_host_permission(ext, url, Some(tab.id))?;
            }
            let scripting =
                d.manager
                    .host
                    .scripting()
                    .ok_or_else(|| WebExtError::UnsupportedApi {
                        api: "scripting".into(),
                    })?;
            scripting
                .insert_css(
                    &ext.id,
                    CssInjection {
                        target: InjectionTarget {
                            tab_id: parsed.tab_id,
                            frame_ids: None,
                            all_frames: parsed.details.all_frames,
                        },
                        files: parsed.details.file.map(|f| vec![f]),
                        css: parsed.details.code,
                        origin: StyleOrigin::Author,
                    },
                )
                .await?;
            Ok(Value::Null)
        }
        "removeCSS" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Mv2CssArgs {
                tab_id: TabId,
                details: Mv2CssDetails,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Mv2CssDetails {
                #[serde(default)]
                file: Option<String>,
                #[serde(default)]
                code: Option<String>,
                #[serde(default)]
                all_frames: bool,
            }
            let parsed: Mv2CssArgs = RpcDispatcher::<H>::parse_args("tabs.removeCSS", args)?;
            let tab = tabs.get(parsed.tab_id).await?;
            if let Some(url) = tab.url.as_deref() {
                d.require_host_permission(ext, url, Some(tab.id))?;
            }
            let scripting =
                d.manager
                    .host
                    .scripting()
                    .ok_or_else(|| WebExtError::UnsupportedApi {
                        api: "scripting".into(),
                    })?;
            scripting
                .remove_css(
                    &ext.id,
                    CssInjection {
                        target: InjectionTarget {
                            tab_id: parsed.tab_id,
                            frame_ids: None,
                            all_frames: parsed.details.all_frames,
                        },
                        files: parsed.details.file.map(|f| vec![f]),
                        css: parsed.details.code,
                        origin: StyleOrigin::Author,
                    },
                )
                .await?;
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod {
            method: format!("tabs.{method}"),
        }),
    }
}

pub async fn dispatch_windows<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    _caller: &CallerContext,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let windows = d
        .manager
        .host
        .windows()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "windows".into(),
        })?;

    let redact_win = |mut w: webext_core::api::windows::Window| {
        if let Some(tabs) = w.tabs.as_mut() {
            for t in tabs.iter_mut() {
                *t = tab_for_extension(ext, t);
            }
        }
        w
    };

    match method {
        "get" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct GetArgs {
                window_id: WindowId,
                #[serde(default)]
                get_info: WindowGetInfo,
            }
            let parsed: GetArgs = RpcDispatcher::<H>::parse_args("windows.get", args)?;
            Ok(json!(redact_win(
                windows.get(parsed.window_id, parsed.get_info).await?
            )))
        }
        "getCurrent" => {
            let info: WindowGetInfo = if args.is_null() {
                WindowGetInfo::default()
            } else {
                RpcDispatcher::<H>::parse_args("windows.getCurrent", args)?
            };
            Ok(json!(redact_win(windows.get_current(info).await?)))
        }
        "getLastFocused" => {
            let info: WindowGetInfo = if args.is_null() {
                WindowGetInfo::default()
            } else {
                RpcDispatcher::<H>::parse_args("windows.getLastFocused", args)?
            };
            Ok(json!(redact_win(windows.get_last_focused(info).await?)))
        }
        "getAll" => {
            let info: WindowGetInfo = if args.is_null() {
                WindowGetInfo::default()
            } else {
                RpcDispatcher::<H>::parse_args("windows.getAll", args)?
            };
            let list: Vec<_> = windows
                .get_all(info)
                .await?
                .into_iter()
                .map(redact_win)
                .collect();
            Ok(json!(list))
        }
        "create" => {
            let data: CreateWindowData = if args.is_null() {
                CreateWindowData::default()
            } else {
                RpcDispatcher::<H>::parse_args("windows.create", args)?
            };
            Ok(json!(redact_win(windows.create(data).await?)))
        }
        "update" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct UpdateArgs {
                window_id: WindowId,
                #[serde(default)]
                update_info: UpdateWindowInfo,
            }
            let parsed: UpdateArgs = RpcDispatcher::<H>::parse_args("windows.update", args)?;
            Ok(json!(redact_win(
                windows.update(parsed.window_id, parsed.update_info).await?
            )))
        }
        "remove" => {
            let window_id: WindowId = RpcDispatcher::<H>::parse_args("windows.remove", args)?;
            windows.remove(window_id).await?;
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod {
            method: format!("windows.{method}"),
        }),
    }
}

pub async fn dispatch_action<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    namespace: &str,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let action = d
        .manager
        .host
        .action()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: namespace.to_owned(),
        })?;
    let full = format!("{namespace}.{method}");

    match method {
        "setTitle" => {
            let details: SetTitleDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            action.set_title(&ext.id, details).await?;
            Ok(Value::Null)
        }
        "getTitle" => {
            let details: ActionTabDetails = if args.is_null() {
                ActionTabDetails::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(action.get_title(&ext.id, details).await?))
        }
        "setPopup" => {
            let details: SetPopupDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            action.set_popup(&ext.id, details).await?;
            Ok(Value::Null)
        }
        "getPopup" => {
            let details: ActionTabDetails = if args.is_null() {
                ActionTabDetails::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(action.get_popup(&ext.id, details).await?))
        }
        "setBadgeText" => {
            let details: SetBadgeTextDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            action.set_badge_text(&ext.id, details).await?;
            Ok(Value::Null)
        }
        "getBadgeText" => {
            let details: ActionTabDetails = if args.is_null() {
                ActionTabDetails::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(action.get_badge_text(&ext.id, details).await?))
        }
        "setBadgeBackgroundColor" => {
            let details: SetBadgeColorDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            action.set_badge_background_color(&ext.id, details).await?;
            Ok(Value::Null)
        }
        "getBadgeBackgroundColor" => {
            let details: ActionTabDetails = if args.is_null() {
                ActionTabDetails::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(
                action.get_badge_background_color(&ext.id, details).await?
            ))
        }
        "setIcon" => {
            let details: SetIconDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            action.set_icon(&ext.id, details).await?;
            Ok(Value::Null)
        }
        "enable" | "show" => {
            let tab_id: Option<TabId> = if args.is_null() {
                None
            } else {
                Some(RpcDispatcher::<H>::parse_args(&full, args)?)
            };
            action.enable(&ext.id, tab_id).await?;
            Ok(Value::Null)
        }
        "disable" | "hide" => {
            let tab_id: Option<TabId> = if args.is_null() {
                None
            } else {
                Some(RpcDispatcher::<H>::parse_args(&full, args)?)
            };
            action.disable(&ext.id, tab_id).await?;
            Ok(Value::Null)
        }
        "isEnabled" => {
            let details: ActionTabDetails = if args.is_null() {
                ActionTabDetails::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(action.is_enabled(&ext.id, details.tab_id).await?))
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_menus<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    namespace: &str,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("{namespace}.{method}");
    d.require_api_permission(ext, ApiPermission::ContextMenus, &full)?;
    let menus = d
        .manager
        .host
        .menus()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: namespace.to_owned(),
        })?;

    match method {
        "create" => {
            let props: CreateMenuProperties = RpcDispatcher::<H>::parse_args(&full, args)?;
            let id = menus.create(&ext.id, props).await?;
            Ok(json!(id))
        }
        "update" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct UpdateArgs {
                id: MenuItemId,
                update_properties: UpdateMenuProperties,
            }
            let parsed: UpdateArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            menus.update(&ext.id, parsed.id, parsed.update_properties).await?;
            Ok(Value::Null)
        }
        "remove" => {
            let id: MenuItemId = RpcDispatcher::<H>::parse_args(&full, args)?;
            menus.remove(&ext.id, id).await?;
            Ok(Value::Null)
        }
        "removeAll" => {
            menus.remove_all(&ext.id).await?;
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_bookmarks<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("bookmarks.{method}");
    d.require_api_permission(ext, ApiPermission::Bookmarks, &full)?;
    let bm = d
        .manager
        .host
        .bookmarks()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "bookmarks".into(),
        })?;

    match method {
        "get" => {
            let ids: Vec<BookmarkId> = match args {
                Value::String(s) => vec![BookmarkId(s)],
                other => RpcDispatcher::<H>::parse_args(&full, other)?,
            };
            Ok(json!(bm.get(ids).await?))
        }
        "getChildren" => {
            let id: BookmarkId = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(bm.get_children(&id).await?))
        }
        "getTree" => Ok(json!(bm.get_tree().await?)),
        "getSubTree" => {
            let id: BookmarkId = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(bm.get_sub_tree(&id).await?))
        }
        "search" => {
            let query: BookmarkSearchQuery = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(bm.search(query).await?))
        }
        "create" => {
            let details: CreateBookmarkDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(bm.create(details).await?))
        }
        "update" => {
            #[derive(Deserialize)]
            struct UpdateArgs {
                id: BookmarkId,
                changes: UpdateBookmarkDetails,
            }
            let parsed: UpdateArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(bm.update(&parsed.id, parsed.changes).await?))
        }
        "move" => {
            #[derive(Deserialize)]
            struct MoveArgs {
                id: BookmarkId,
                destination: MoveBookmarkDestination,
            }
            let parsed: MoveArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(
                bm.move_bookmark(&parsed.id, parsed.destination).await?
            ))
        }
        "remove" => {
            let id: BookmarkId = RpcDispatcher::<H>::parse_args(&full, args)?;
            bm.remove(&id).await?;
            Ok(Value::Null)
        }
        "removeTree" => {
            let id: BookmarkId = RpcDispatcher::<H>::parse_args(&full, args)?;
            bm.remove_tree(&id).await?;
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_history<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("history.{method}");
    d.require_api_permission(ext, ApiPermission::History, &full)?;
    let hist = d
        .manager
        .host
        .history()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "history".into(),
        })?;

    match method {
        "search" => {
            let query: HistorySearchQuery = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(hist.search(query).await?))
        }
        "getVisits" => {
            #[derive(Deserialize)]
            struct UrlArgs {
                url: String,
            }
            let parsed: UrlArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(hist.get_visits(&parsed.url).await?))
        }
        "addUrl" => {
            let details: AddHistoryUrlDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            hist.add_url(details).await?;
            Ok(Value::Null)
        }
        "deleteUrl" => {
            #[derive(Deserialize)]
            struct UrlArgs {
                url: String,
            }
            let parsed: UrlArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            hist.delete_url(&parsed.url).await?;
            Ok(Value::Null)
        }
        "deleteRange" => {
            let range: HistoryDeleteRange = RpcDispatcher::<H>::parse_args(&full, args)?;
            hist.delete_range(range).await?;
            Ok(Value::Null)
        }
        "deleteAll" => {
            hist.delete_all().await?;
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}
