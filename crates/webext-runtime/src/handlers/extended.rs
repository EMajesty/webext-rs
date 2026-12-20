use crate::dispatcher::RpcDispatcher;
use crate::extension::{ExtensionState, LoadedExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use webext_core::api::commands::CommandInfo;
use webext_core::api::downloads::{DownloadOptions, DownloadQuery};
use webext_core::api::management::{ExtensionInfo, ExtensionInstallType};
use webext_core::api::notifications::NotificationOptions;
use webext_core::api::offscreen::CreateOffscreenDocumentParams;
use webext_core::api::side_panel::{OpenSidePanelOptions, SidePanelBehavior, SidePanelOptions};
use webext_core::{
    ApiPermission, ExtensionId, FrameId, NormalizedManifest, TabId, WebExtError, WebExtResult,
};
use webext_host::BrowserHost;

pub async fn dispatch_web_navigation<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("webNavigation.{method}");
    d.require_api_permission(ext, ApiPermission::WebNavigation, &full)?;
    let nav = d
        .manager
        .host
        .web_navigation()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "webNavigation".into(),
        })?;

    match method {
        "getFrame" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct FrameArgs {
                tab_id: TabId,
                frame_id: FrameId,
            }
            let parsed: FrameArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(nav.get_frame(parsed.tab_id, parsed.frame_id).await?))
        }
        "getAllFrames" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct AllFramesArgs {
                tab_id: TabId,
            }
            let parsed: AllFramesArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(nav.get_all_frames(parsed.tab_id).await?))
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_commands<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    _args: Value,
) -> WebExtResult<Value> {
    let full = format!("commands.{method}");
    match method {
        "getAll" => {
            if let Some(host) = d.manager.host.commands() {
                return Ok(json!(host.get_all(&ext.id).await?));
            }
            // Fallback directly to manifest-declared commands when browser has no custom shortcut UI.
            let mut cmds: Vec<CommandInfo> = ext
                .manifest
                .commands
                .iter()
                .map(|(name, spec)| {
                    let shortcut = spec
                        .suggested_key
                        .as_ref()
                        .and_then(|m| m.get("default").or_else(|| m.values().next()))
                        .cloned();
                    CommandInfo {
                        name: name.clone(),
                        description: spec.description.clone(),
                        shortcut,
                    }
                })
                .collect();
            cmds.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(json!(cmds))
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_notifications<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("notifications.{method}");
    d.require_api_permission(ext, ApiPermission::Notifications, &full)?;
    let notif = d
        .manager
        .host
        .notifications()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "notifications".into(),
        })?;

    match method {
        "create" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct CreateArgs {
                #[serde(default)]
                notification_id: Option<String>,
                options: NotificationOptions,
            }
            let parsed: CreateArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            let id = notif
                .create(&ext.id, parsed.notification_id, parsed.options)
                .await?;
            Ok(json!(id))
        }
        "update" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct UpdateArgs {
                notification_id: String,
                options: NotificationOptions,
            }
            let parsed: UpdateArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            let updated = notif
                .update(&ext.id, &parsed.notification_id, parsed.options)
                .await?;
            Ok(json!(updated))
        }
        "clear" => {
            let id: String = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(notif.clear(&ext.id, &id).await?))
        }
        "getAll" => {
            let ids = notif.get_all(&ext.id).await?;
            let map: serde_json::Map<String, Value> =
                ids.into_iter().map(|id| (id, Value::Bool(true))).collect();
            Ok(Value::Object(map))
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_downloads<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("downloads.{method}");
    d.require_api_permission(ext, ApiPermission::Downloads, &full)?;
    let dl = d
        .manager
        .host
        .downloads()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "downloads".into(),
        })?;

    match method {
        "download" => {
            let opts: DownloadOptions = RpcDispatcher::<H>::parse_args(&full, args)?;
            Ok(json!(dl.download(opts).await?))
        }
        "search" => {
            let query: DownloadQuery = if args.is_null() {
                DownloadQuery::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(dl.search(query).await?))
        }
        "pause" => {
            let id: i64 = RpcDispatcher::<H>::parse_args(&full, args)?;
            dl.pause(id).await?;
            Ok(Value::Null)
        }
        "resume" => {
            let id: i64 = RpcDispatcher::<H>::parse_args(&full, args)?;
            dl.resume(id).await?;
            Ok(Value::Null)
        }
        "cancel" => {
            let id: i64 = RpcDispatcher::<H>::parse_args(&full, args)?;
            dl.cancel(id).await?;
            Ok(Value::Null)
        }
        "erase" => {
            let query: DownloadQuery = if args.is_null() {
                DownloadQuery::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(dl.erase(query).await?))
        }
        "open" => {
            let id: i64 = RpcDispatcher::<H>::parse_args(&full, args)?;
            dl.open(id).await?;
            Ok(Value::Null)
        }
        "show" => {
            let id: i64 = RpcDispatcher::<H>::parse_args(&full, args)?;
            dl.show(id).await?;
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_side_panel<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("sidePanel.{method}");
    d.require_api_permission(ext, ApiPermission::SidePanel, &full)?;
    let sp = d
        .manager
        .host
        .side_panel()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "sidePanel".into(),
        })?;

    match method {
        "setOptions" => {
            let opts: SidePanelOptions = RpcDispatcher::<H>::parse_args(&full, args)?;
            sp.set_options(&ext.id, opts).await?;
            Ok(Value::Null)
        }
        "getOptions" => {
            #[derive(Deserialize, Default)]
            #[serde(rename_all = "camelCase")]
            struct GetOpts {
                #[serde(default)]
                tab_id: Option<TabId>,
            }
            let parsed: GetOpts = if args.is_null() {
                GetOpts::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(sp.get_options(&ext.id, parsed.tab_id).await?))
        }
        "setPanelBehavior" => {
            let behavior: SidePanelBehavior = RpcDispatcher::<H>::parse_args(&full, args)?;
            sp.set_panel_behavior(&ext.id, behavior).await?;
            Ok(Value::Null)
        }
        "getPanelBehavior" => Ok(json!(sp.get_panel_behavior(&ext.id).await?)),
        "open" => {
            let opts: OpenSidePanelOptions = RpcDispatcher::<H>::parse_args(&full, args)?;
            sp.open(&ext.id, opts).await?;
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_offscreen<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("offscreen.{method}");
    d.require_api_permission(ext, ApiPermission::Offscreen, &full)?;
    let off = d
        .manager
        .host
        .offscreen()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "offscreen".into(),
        })?;

    match method {
        "createDocument" => {
            let params: CreateOffscreenDocumentParams =
                RpcDispatcher::<H>::parse_args(&full, args)?;
            off.create_document(&ext.id, params).await?;
            Ok(Value::Null)
        }
        "closeDocument" => {
            off.close_document(&ext.id).await?;
            Ok(Value::Null)
        }
        "hasDocument" => Ok(json!(off.has_document(&ext.id).await?)),
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_management<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("management.{method}");
    match method {
        // `getSelf` and `uninstallSelf` do not require the `management` permission per spec.
        "getSelf" => Ok(json!(to_extension_info(d, ext))),
        "uninstallSelf" => {
            d.manager.uninstall(&ext.id).await?;
            Ok(Value::Null)
        }
        "get" => {
            d.require_api_permission(ext, ApiPermission::Management, &full)?;
            let id: ExtensionId = RpcDispatcher::<H>::parse_args(&full, args)?;
            let target = d
                .manager
                .get_extension(&id)
                .ok_or_else(|| WebExtError::ExtensionNotFound(id.to_string()))?;
            Ok(json!(to_extension_info(d, &target)))
        }
        "getAll" => {
            d.require_api_permission(ext, ApiPermission::Management, &full)?;
            let mut list: Vec<ExtensionInfo> = d
                .manager
                .list_extensions()
                .iter()
                .map(|e| to_extension_info(d, e))
                .collect();
            list.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(json!(list))
        }
        "setEnabled" => {
            d.require_api_permission(ext, ApiPermission::Management, &full)?;
            #[derive(Deserialize)]
            struct SetEnabledArgs {
                id: ExtensionId,
                enabled: bool,
            }
            let parsed: SetEnabledArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            if parsed.enabled {
                d.manager.enable(&parsed.id)?;
            } else {
                d.manager.disable(&parsed.id)?;
            }
            Ok(Value::Null)
        }
        "getPermissionWarningsByManifest" => {
            d.require_api_permission(ext, ApiPermission::Management, &full)?;
            let manifest_str: String = RpcDispatcher::<H>::parse_args(&full, args)?;
            let parsed = NormalizedManifest::parse_json(&manifest_str)?;
            let mut warnings = Vec::new();
            for p in &parsed.required_permissions.permissions {
                warnings.push(format!("Access the '{}' browser API", p.as_str()));
            }
            for o in parsed.required_permissions.origins.iter() {
                warnings.push(format!("Read and change data on {o}"));
            }
            Ok(json!(warnings))
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

fn to_extension_info<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
) -> ExtensionInfo {
    let eff = ext.permissions.effective();
    let options_url = ext
        .manifest
        .options_ui
        .as_ref()
        .map(|o| d.manager.extension_url(&ext.id, &o.page));
    ExtensionInfo {
        id: ext.id.clone(),
        name: ext.manifest.name.clone(),
        short_name: ext.manifest.short_name.clone(),
        description: ext.manifest.description.clone().unwrap_or_default(),
        version: ext.manifest.version.clone(),
        enabled: ext.state == ExtensionState::Enabled,
        may_disable: true,
        install_type: if ext.temporary {
            ExtensionInstallType::Development
        } else {
            ExtensionInstallType::Normal
        },
        extension_type: "extension".into(),
        permissions: eff
            .permissions
            .iter()
            .map(|p| p.as_str().to_owned())
            .collect(),
        host_permissions: eff.origins.iter().map(ToString::to_string).collect(),
        homepage_url: ext.manifest.homepage_url.clone(),
        options_url,
    }
}
