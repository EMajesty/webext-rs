use crate::dispatcher::RpcDispatcher;
use crate::extension::LoadedExtension;
use serde::Deserialize;
use serde_json::{json, Value};
use webext_core::api::alarms::AlarmCreateInfo;
use webext_core::api::cookies::{CookieDetails, CookieFilter, SetCookieDetails};
use webext_core::api::dnr::{DnrRule, UpdateRuleOptions, UpdateRulesetOptions};
use webext_core::api::scripting::{
    ContentScriptFilter, CssInjection, RegisteredContentScript, ScriptInjection,
};
use webext_core::api::web_request::WebRequestListenerSpec;
use webext_core::{ApiPermission, WebExtError, WebExtResult};
use webext_host::BrowserHost;

pub async fn dispatch_scripting<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("scripting.{method}");
    d.require_api_permission(ext, ApiPermission::Scripting, &full)?;
    let scripting = d
        .manager
        .host
        .scripting()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "scripting".into(),
        })?;

    match method {
        "executeScript" => {
            let injection: ScriptInjection = RpcDispatcher::<H>::parse_args(&full, args)?;
            verify_tab_host_access(d, ext, injection.target.tab_id).await?;
            let results = scripting.execute_script(&ext.id, injection).await?;
            Ok(json!(results))
        }
        "insertCSS" => {
            let injection: CssInjection = RpcDispatcher::<H>::parse_args(&full, args)?;
            verify_tab_host_access(d, ext, injection.target.tab_id).await?;
            scripting.insert_css(&ext.id, injection).await?;
            Ok(Value::Null)
        }
        "removeCSS" => {
            let injection: CssInjection = RpcDispatcher::<H>::parse_args(&full, args)?;
            verify_tab_host_access(d, ext, injection.target.tab_id).await?;
            scripting.remove_css(&ext.id, injection).await?;
            Ok(Value::Null)
        }
        "registerContentScripts" => {
            let scripts: Vec<RegisteredContentScript> =
                RpcDispatcher::<H>::parse_args(&full, args)?;
            scripting.register_content_scripts(&ext.id, scripts).await?;
            Ok(Value::Null)
        }
        "updateContentScripts" => {
            let scripts: Vec<RegisteredContentScript> =
                RpcDispatcher::<H>::parse_args(&full, args)?;
            scripting.update_content_scripts(&ext.id, scripts).await?;
            Ok(Value::Null)
        }
        "unregisterContentScripts" => {
            let filter: ContentScriptFilter = if args.is_null() {
                ContentScriptFilter::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            scripting.unregister_content_scripts(&ext.id, filter).await?;
            Ok(Value::Null)
        }
        "getRegisteredContentScripts" => {
            let filter: ContentScriptFilter = if args.is_null() {
                ContentScriptFilter::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            let list = scripting
                .get_registered_content_scripts(&ext.id, filter)
                .await?;
            Ok(json!(list))
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

async fn verify_tab_host_access<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    tab_id: webext_core::TabId,
) -> WebExtResult<()> {
    if let Some(tabs) = d.manager.host.tabs() {
        let tab = tabs.get(tab_id).await?;
        if let Some(url) = tab.url.as_deref() {
            d.require_host_permission(ext, url, Some(tab.id))?;
        }
    }
    Ok(())
}

pub async fn dispatch_web_request<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    caller: &webext_core::CallerContext,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("webRequest.{method}");
    d.require_api_permission(ext, ApiPermission::WebRequest, &full)?;
    let wr = d
        .manager
        .host
        .web_request()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "webRequest".into(),
        })?;

    match method {
        "addListener" => {
            let spec: WebRequestListenerSpec = RpcDispatcher::<H>::parse_args(&full, args)?;
            if spec.extra_info_spec.iter().any(|s| s == "blocking") {
                d.require_api_permission(ext, ApiPermission::WebRequestBlocking, &full)?;
            }
            let local_id = spec.listener_id.clone();
            let host_id =
                crate::extension::scoped_web_request_listener_id(&caller.context_id, &local_id);
            let mut host_spec = spec.clone();
            host_spec.listener_id = host_id.clone();
            wr.add_listener(&ext.id, host_spec).await?;
            if let Some(loaded) = d.manager.extensions.write().unwrap().get_mut(&ext.id) {
                loaded.web_request_listeners.insert(
                    (caller.context_id.clone(), local_id.clone()),
                    crate::extension::RegisteredWebRequestListener {
                        context_id: caller.context_id.clone(),
                        local_listener_id: local_id,
                        host_listener_id: host_id,
                        spec,
                    },
                );
            }
            Ok(Value::Null)
        }
        "removeListener" => {
            let local_id: String = RpcDispatcher::<H>::parse_args(&full, args)?;
            let host_id = {
                let mut map = d.manager.extensions.write().unwrap();
                map.get_mut(&ext.id)
                    .and_then(|loaded| {
                        loaded
                            .web_request_listeners
                            .remove(&(caller.context_id.clone(), local_id.clone()))
                    })
                    .map(|reg| reg.host_listener_id)
            }
            .unwrap_or_else(|| {
                crate::extension::scoped_web_request_listener_id(&caller.context_id, &local_id)
            });
            wr.remove_listener(&ext.id, &host_id).await?;
            Ok(Value::Null)
        }
        "handlerBehaviorChanged" => {
            wr.handler_behavior_changed(&ext.id).await?;
            Ok(Value::Null)
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_dnr<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("declarativeNetRequest.{method}");
    if !ext
        .permissions
        .has_api(&ApiPermission::DeclarativeNetRequest)
        && !ext
            .permissions
            .has_api(&ApiPermission::DeclarativeNetRequestWithHostAccess)
    {
        return Err(WebExtError::PermissionDenied {
            permission: ApiPermission::DeclarativeNetRequest.to_string(),
            method: full,
        });
    }

    match method {
        "updateDynamicRules" => {
            let opts: UpdateRuleOptions = RpcDispatcher::<H>::parse_args(&full, args)?;
            validate_dnr_rules(&opts.add_rules, &full)?;
            let mut map = d.manager.extensions.write().unwrap();
            let loaded = map
                .get_mut(&ext.id)
                .ok_or_else(|| WebExtError::ExtensionNotFound(ext.id.to_string()))?;
            for id in opts.remove_rule_ids {
                loaded.dnr_dynamic_rules.remove(&id);
            }
            for rule in opts.add_rules {
                loaded.dnr_dynamic_rules.insert(rule.id, rule);
            }
            Ok(Value::Null)
        }
        "getDynamicRules" => {
            let mut rules: Vec<DnrRule> = ext.dnr_dynamic_rules.values().cloned().collect();
            rules.sort_by_key(|r| r.id);
            Ok(json!(rules))
        }
        "updateSessionRules" => {
            let opts: UpdateRuleOptions = RpcDispatcher::<H>::parse_args(&full, args)?;
            validate_dnr_rules(&opts.add_rules, &full)?;
            let mut map = d.manager.extensions.write().unwrap();
            let loaded = map
                .get_mut(&ext.id)
                .ok_or_else(|| WebExtError::ExtensionNotFound(ext.id.to_string()))?;
            for id in opts.remove_rule_ids {
                loaded.dnr_session_rules.remove(&id);
            }
            for rule in opts.add_rules {
                loaded.dnr_session_rules.insert(rule.id, rule);
            }
            Ok(Value::Null)
        }
        "getSessionRules" => {
            let mut rules: Vec<DnrRule> = ext.dnr_session_rules.values().cloned().collect();
            rules.sort_by_key(|r| r.id);
            Ok(json!(rules))
        }
        "updateEnabledRulesets" => {
            let opts: UpdateRulesetOptions = RpcDispatcher::<H>::parse_args(&full, args)?;
            let mut map = d.manager.extensions.write().unwrap();
            let loaded = map
                .get_mut(&ext.id)
                .ok_or_else(|| WebExtError::ExtensionNotFound(ext.id.to_string()))?;
            for id in opts.disable_ruleset_ids {
                loaded.dnr_enabled_static_ids.remove(&id);
            }
            for id in opts.enable_ruleset_ids {
                if !loaded.dnr_static_rulesets.contains_key(&id) {
                    return Err(WebExtError::NotFound(format!("unknown DNR ruleset '{id}'")));
                }
                loaded.dnr_enabled_static_ids.insert(id);
            }
            Ok(Value::Null)
        }
        "getEnabledRulesets" => {
            let mut ids: Vec<String> = ext.dnr_enabled_static_ids.iter().cloned().collect();
            ids.sort();
            Ok(json!(ids))
        }
        "isRegexSupported" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct RegexOpts {
                regex: String,
                #[serde(default)]
                is_case_sensitive: Option<bool>,
            }
            let opts: RegexOpts = RpcDispatcher::<H>::parse_args(&full, args)?;
            let pat = if opts.is_case_sensitive.unwrap_or(true) {
                opts.regex
            } else {
                format!("(?i){}", opts.regex)
            };
            match regex::Regex::new(&pat) {
                Ok(_) => Ok(json!({ "isSupported": true })),
                Err(e) => Ok(json!({ "isSupported": false, "reason": e.to_string() })),
            }
        }
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

fn validate_dnr_rules(rules: &[DnrRule], method: &str) -> WebExtResult<()> {
    for r in rules {
        if r.id.0 == 0 {
            return Err(WebExtError::invalid_args(
                method,
                "DNR rule id must be >= 1",
            ));
        }
        if r.priority == 0 {
            return Err(WebExtError::invalid_args(
                method,
                "DNR rule priority must be >= 1",
            ));
        }
    }
    Ok(())
}

pub async fn dispatch_cookies<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("cookies.{method}");
    d.require_api_permission(ext, ApiPermission::Cookies, &full)?;
    let cookies = d
        .manager
        .host
        .cookies()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "cookies".into(),
        })?;

    match method {
        "get" => {
            let details: CookieDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            d.require_host_permission(ext, &details.url, None)?;
            Ok(json!(cookies.get(details).await?))
        }
        "getAll" => {
            let filter: CookieFilter = if args.is_null() {
                CookieFilter::default()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            if let Some(url) = filter.url.as_deref() {
                d.require_host_permission(ext, url, None)?;
            }
            let all = cookies.get_all(filter).await?;
            // Only return cookies matching the extension's host permissions.
            let visible: Vec<_> = all
                .into_iter()
                .filter(|c| {
                    let scheme = if c.secure { "https" } else { "http" };
                    let dom = c.domain.trim_start_matches('.');
                    let u = format!("{scheme}://{dom}{}", c.path);
                    ext.permissions.has_host_str(&u)
                })
                .collect();
            Ok(json!(visible))
        }
        "set" => {
            let details: SetCookieDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            d.require_host_permission(ext, &details.url, None)?;
            Ok(json!(cookies.set(details).await?))
        }
        "remove" => {
            let details: CookieDetails = RpcDispatcher::<H>::parse_args(&full, args)?;
            d.require_host_permission(ext, &details.url, None)?;
            Ok(json!(cookies.remove(details).await?))
        }
        "getAllCookieStores" => Ok(json!(cookies.get_all_cookie_stores().await?)),
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}

pub async fn dispatch_alarms<H: BrowserHost>(
    d: &RpcDispatcher<'_, H>,
    ext: &LoadedExtension,
    method: &str,
    args: Value,
) -> WebExtResult<Value> {
    let full = format!("alarms.{method}");
    d.require_api_permission(ext, ApiPermission::Alarms, &full)?;
    let alarms = d
        .manager
        .host
        .alarms()
        .ok_or_else(|| WebExtError::UnsupportedApi {
            api: "alarms".into(),
        })?;

    match method {
        "create" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct CreateArgs {
                #[serde(default)]
                name: String,
                #[serde(default)]
                alarm_info: AlarmCreateInfo,
            }
            let parsed: CreateArgs = RpcDispatcher::<H>::parse_args(&full, args)?;
            let alarm = alarms.create(&ext.id, parsed.name, parsed.alarm_info).await?;
            Ok(json!(alarm))
        }
        "get" => {
            let name: String = if args.is_null() {
                String::new()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(alarms.get(&ext.id, &name).await?))
        }
        "getAll" => Ok(json!(alarms.get_all(&ext.id).await?)),
        "clear" => {
            let name: String = if args.is_null() {
                String::new()
            } else {
                RpcDispatcher::<H>::parse_args(&full, args)?
            };
            Ok(json!(alarms.clear(&ext.id, &name).await?))
        }
        "clearAll" => Ok(json!(alarms.clear_all(&ext.id).await?)),
        _ => Err(WebExtError::UnsupportedMethod { method: full }),
    }
}
