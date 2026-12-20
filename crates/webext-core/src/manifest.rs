use crate::api::scripting::{ExecutionWorld, RunAt};
use crate::error::{WebExtError, WebExtResult};
use crate::match_pattern::{MatchPattern, MatchPatternSet};
use crate::permissions::{ApiPermission, PermissionSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// Supported WebExtension manifest versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ManifestVersion {
    V2 = 2,
    V3 = 3,
}

impl ManifestVersion {
    pub fn from_u8(v: u8) -> WebExtResult<Self> {
        match v {
            2 => Ok(Self::V2),
            3 => Ok(Self::V3),
            other => Err(WebExtError::InvalidManifest(format!(
                "unsupported manifest_version: {other} (expected 2 or 3)"
            ))),
        }
    }
}

/// Icon mapping from pixel size (e.g. `"16"`, `"48"`, `"128"`) or single path string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IconSpec {
    Single(String),
    Sized(BTreeMap<String, String>),
}

/// Normalized toolbar action configuration (unifies MV3 `action` and MV2 `browser_action`/`page_action`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_icon: Option<IconSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_popup: Option<String>,
    /// True if originating from MV2 `page_action` (disabled by default until shown for a tab).
    #[serde(default)]
    pub is_page_action: bool,
}

/// Normalized background execution specification supporting MV3 service workers and MV2 pages/scripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackgroundSpec {
    /// MV3 service worker (or Firefox event page with `type: "module"`).
    ServiceWorker {
        service_worker: String,
        #[serde(default)]
        is_module: bool,
    },
    /// MV2/Firefox background script list.
    Scripts {
        scripts: Vec<String>,
        #[serde(default = "default_true")]
        persistent: bool,
    },
    /// MV2 custom background HTML page.
    Page {
        page: String,
        #[serde(default = "default_true")]
        persistent: bool,
    },
}

fn default_true() -> bool {
    true
}

/// Declarative content script entry in `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentScriptManifest {
    pub matches: MatchPatternSet,
    #[serde(default)]
    pub exclude_matches: MatchPatternSet,
    #[serde(default)]
    pub js: Vec<String>,
    #[serde(default)]
    pub css: Vec<String>,
    #[serde(default)]
    pub run_at: RunAt,
    #[serde(default)]
    pub all_frames: bool,
    #[serde(default)]
    pub match_about_blank: bool,
    #[serde(default)]
    pub world: ExecutionWorld,
}

impl ContentScriptManifest {
    /// Returns true if this content script entry should inject into the given URL.
    pub fn matches_url(&self, url: &url::Url) -> bool {
        self.matches.matches_url(url) && !self.exclude_matches.matches_url(url)
    }
}

/// Normalized web-accessible resource rule (MV2 string lists are normalized to match `<all_urls>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAccessibleResourceRule {
    pub resources: Vec<String>,
    #[serde(default)]
    pub matches: MatchPatternSet,
    #[serde(default)]
    pub extension_ids: Vec<String>,
    #[serde(default)]
    pub use_dynamic_url: bool,
}

/// Static declarativeNetRequest ruleset reference declared in `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnrRulesetManifest {
    pub id: String,
    pub enabled: bool,
    pub path: String,
}

/// Options page / UI configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionsUiManifest {
    pub page: String,
    #[serde(default)]
    pub open_in_tab: bool,
}

/// Keyboard command shortcut entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_key: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Normalized Content Security Policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentSecurityPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension_pages: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
}

/// Incognito handling mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncognitoMode {
    #[default]
    Spanning,
    Split,
    NotAllowed,
}

/// Validated, MV2/MV3-normalized WebExtension manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedManifest {
    pub manifest_version: ManifestVersion,
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_locale: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub icons: BTreeMap<String, String>,
    /// Optional explicit extension ID from `browser_specific_settings.gecko.id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_id: Option<String>,
    pub required_permissions: PermissionSet,
    pub optional_permissions: PermissionSet,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ActionManifest>,
    #[serde(default)]
    pub content_scripts: Vec<ContentScriptManifest>,
    #[serde(default)]
    pub web_accessible_resources: Vec<WebAccessibleResourceRule>,
    #[serde(default)]
    pub dnr_rulesets: Vec<DnrRulesetManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options_ui: Option<OptionsUiManifest>,
    #[serde(default)]
    pub commands: HashMap<String, CommandManifest>,
    #[serde(default)]
    pub csp: ContentSecurityPolicy,
    #[serde(default)]
    pub incognito: IncognitoMode,
    /// Original parsed manifest JSON value returned verbatim by `runtime.getManifest()`.
    pub raw: Value,
}

impl NormalizedManifest {
    /// Parses and validates a raw `manifest.json` string (supporting both MV2 and MV3).
    pub fn parse_json(json: &str) -> WebExtResult<Self> {
        let raw: Value = serde_json::from_str(json)
            .map_err(|e| WebExtError::InvalidManifest(format!("JSON parse error: {e}")))?;
        Self::from_value(raw)
    }

    /// Parses and validates a raw `manifest.json` [`serde_json::Value`].
    pub fn from_value(raw: Value) -> WebExtResult<Self> {
        let raw_doc: RawManifest = serde_json::from_value(raw.clone())
            .map_err(|e| WebExtError::InvalidManifest(e.to_string()))?;

        let manifest_version = ManifestVersion::from_u8(raw_doc.manifest_version)?;

        if raw_doc.name.trim().is_empty() {
            return Err(WebExtError::InvalidManifest(
                "manifest 'name' must not be empty".to_owned(),
            ));
        }
        if raw_doc.version.trim().is_empty() {
            return Err(WebExtError::InvalidManifest(
                "manifest 'version' must not be empty".to_owned(),
            ));
        }

        // Normalize permissions & host permissions across MV2 and MV3.
        let mut required_permissions = PermissionSet::new();
        for entry in &raw_doc.permissions {
            if MatchPattern::looks_like_pattern(entry) {
                if manifest_version == ManifestVersion::V3 {
                    // Tolerate host patterns in MV3 permissions or parse them cleanly for compatibility.
                    required_permissions
                        .origins
                        .insert(MatchPattern::parse(entry)?);
                } else {
                    required_permissions
                        .origins
                        .insert(MatchPattern::parse(entry)?);
                }
            } else {
                required_permissions
                    .permissions
                    .insert(ApiPermission::parse(entry));
            }
        }
        for host in &raw_doc.host_permissions {
            required_permissions
                .origins
                .insert(MatchPattern::parse(host)?);
        }

        let mut optional_permissions = PermissionSet::new();
        for entry in &raw_doc.optional_permissions {
            if MatchPattern::looks_like_pattern(entry) {
                optional_permissions
                    .origins
                    .insert(MatchPattern::parse(entry)?);
            } else {
                optional_permissions
                    .permissions
                    .insert(ApiPermission::parse(entry));
            }
        }
        for host in &raw_doc.optional_host_permissions {
            optional_permissions
                .origins
                .insert(MatchPattern::parse(host)?);
        }

        // Normalize background
        let background = match raw_doc.background {
            Some(bg) => {
                if let Some(sw) = bg.service_worker {
                    Some(BackgroundSpec::ServiceWorker {
                        service_worker: sw,
                        is_module: bg.worker_type.as_deref() == Some("module"),
                    })
                } else if let Some(scripts) = bg.scripts {
                    Some(BackgroundSpec::Scripts {
                        scripts,
                        persistent: bg.persistent.unwrap_or(manifest_version == ManifestVersion::V2),
                    })
                } else if let Some(page) = bg.page {
                    Some(BackgroundSpec::Page {
                        page,
                        persistent: bg.persistent.unwrap_or(manifest_version == ManifestVersion::V2),
                    })
                } else {
                    return Err(WebExtError::InvalidManifest(
                        "background must specify 'service_worker', 'scripts', or 'page'".to_owned(),
                    ));
                }
            }
            None => None,
        };

        // Normalize action / browser_action / page_action
        let action = if let Some(a) = raw_doc.action {
            Some(ActionManifest {
                default_icon: a.default_icon,
                default_title: a.default_title,
                default_popup: a.default_popup,
                is_page_action: false,
            })
        } else if let Some(ba) = raw_doc.browser_action {
            Some(ActionManifest {
                default_icon: ba.default_icon,
                default_title: ba.default_title,
                default_popup: ba.default_popup,
                is_page_action: false,
            })
        } else {
            raw_doc.page_action.map(|pa| ActionManifest {
                default_icon: pa.default_icon,
                default_title: pa.default_title,
                default_popup: pa.default_popup,
                is_page_action: true,
            })
        };

        // Parse content_scripts
        let mut content_scripts = Vec::with_capacity(raw_doc.content_scripts.len());
        for cs in raw_doc.content_scripts {
            if cs.matches.is_empty() {
                return Err(WebExtError::InvalidManifest(
                    "content_scripts entry must have at least one match pattern".to_owned(),
                ));
            }
            content_scripts.push(ContentScriptManifest {
                matches: MatchPatternSet::parse_all(cs.matches)?,
                exclude_matches: MatchPatternSet::parse_all(cs.exclude_matches)?,
                js: cs.js,
                css: cs.css,
                run_at: cs.run_at,
                all_frames: cs.all_frames,
                match_about_blank: cs.match_about_blank,
                world: cs.world,
            });
        }

        // Normalize web_accessible_resources (MV2 string array vs MV3 object array)
        let web_accessible_resources = match raw_doc.web_accessible_resources {
            Some(RawWebAccessibleResources::V2(paths)) => {
                if paths.is_empty() {
                    Vec::new()
                } else {
                    vec![WebAccessibleResourceRule {
                        resources: paths,
                        matches: MatchPatternSet::from_patterns([MatchPattern::AllUrls]),
                        extension_ids: Vec::new(),
                        use_dynamic_url: false,
                    }]
                }
            }
            Some(RawWebAccessibleResources::V3(rules)) => {
                let mut out = Vec::with_capacity(rules.len());
                for r in rules {
                    out.push(WebAccessibleResourceRule {
                        resources: r.resources,
                        matches: MatchPatternSet::parse_all(r.matches)?,
                        extension_ids: r.extension_ids,
                        use_dynamic_url: r.use_dynamic_url,
                    });
                }
                out
            }
            None => Vec::new(),
        };

        let dnr_rulesets = raw_doc
            .declarative_net_request
            .map(|d| d.rule_resources)
            .unwrap_or_default();

        let options_ui = if let Some(ui) = raw_doc.options_ui {
            Some(ui)
        } else {
            raw_doc.options_page.map(|page| OptionsUiManifest {
                page,
                open_in_tab: true,
            })
        };

        let csp = match raw_doc.content_security_policy {
            Some(RawCsp::V2(s)) => ContentSecurityPolicy {
                extension_pages: Some(s),
                sandbox: None,
            },
            Some(RawCsp::V3(obj)) => obj,
            None => ContentSecurityPolicy::default(),
        };

        let explicit_id = raw_doc
            .browser_specific_settings
            .as_ref()
            .and_then(|b| b.gecko.as_ref())
            .and_then(|g| g.id.clone())
            .or_else(|| {
                raw_doc
                    .applications
                    .as_ref()
                    .and_then(|a| a.gecko.as_ref())
                    .and_then(|g| g.id.clone())
            });

        Ok(Self {
            manifest_version,
            name: raw_doc.name,
            version: raw_doc.version,
            short_name: raw_doc.short_name,
            description: raw_doc.description,
            author: raw_doc.author,
            homepage_url: raw_doc.homepage_url,
            default_locale: raw_doc.default_locale,
            icons: raw_doc.icons,
            explicit_id,
            required_permissions,
            optional_permissions,
            background,
            action,
            content_scripts,
            web_accessible_resources,
            dnr_rulesets,
            options_ui,
            commands: raw_doc.commands,
            csp,
            incognito: raw_doc.incognito,
            raw,
        })
    }

    /// Returns a copy of this manifest with all `__MSG_<key>__` placeholders resolved against `catalog`.
    pub fn localize(
        &self,
        catalog: &crate::i18n::LocaleCatalog,
        ui_locale: &str,
        extension_id: &str,
    ) -> Self {
        let loc = |s: &str| catalog.localize_string(s, ui_locale, extension_id);
        let mut out = self.clone();
        out.name = loc(&out.name);
        out.short_name = out.short_name.as_deref().map(&loc);
        out.description = out.description.as_deref().map(&loc);
        out.homepage_url = out.homepage_url.as_deref().map(&loc);
        if let Some(action) = out.action.as_mut() {
            action.default_title = action.default_title.as_deref().map(&loc);
        }
        for cmd in out.commands.values_mut() {
            cmd.description = cmd.description.as_deref().map(&loc);
        }
        localize_json_value(&mut out.raw, &loc);
        out
    }
}

fn localize_json_value(val: &mut Value, loc: &impl Fn(&str) -> String) {
    match val {
        Value::String(s) if s.contains("__MSG_") => *s = loc(s),
        Value::Array(arr) => {
            for item in arr {
                localize_json_value(item, loc);
            }
        }
        Value::Object(map) => {
            for v in map.values_mut() {
                localize_json_value(v, loc);
            }
        }
        _ => {}
    }
}

#[derive(Debug, Deserialize)]
struct RawManifest {
    manifest_version: u8,
    name: String,
    version: String,
    #[serde(default)]
    short_name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    homepage_url: Option<String>,
    #[serde(default)]
    default_locale: Option<String>,
    #[serde(default)]
    icons: BTreeMap<String, String>,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    host_permissions: Vec<String>,
    #[serde(default)]
    optional_permissions: Vec<String>,
    #[serde(default)]
    optional_host_permissions: Vec<String>,
    #[serde(default)]
    background: Option<RawBackground>,
    #[serde(default)]
    action: Option<RawAction>,
    #[serde(default)]
    browser_action: Option<RawAction>,
    #[serde(default)]
    page_action: Option<RawAction>,
    #[serde(default)]
    content_scripts: Vec<RawContentScript>,
    #[serde(default)]
    web_accessible_resources: Option<RawWebAccessibleResources>,
    #[serde(default)]
    declarative_net_request: Option<RawDnr>,
    #[serde(default)]
    options_ui: Option<OptionsUiManifest>,
    #[serde(default)]
    options_page: Option<String>,
    #[serde(default)]
    commands: HashMap<String, CommandManifest>,
    #[serde(default)]
    content_security_policy: Option<RawCsp>,
    #[serde(default)]
    browser_specific_settings: Option<RawBrowserSpecificSettings>,
    #[serde(default)]
    applications: Option<RawBrowserSpecificSettings>,
    #[serde(default)]
    incognito: IncognitoMode,
}

#[derive(Debug, Deserialize)]
struct RawBackground {
    #[serde(default)]
    service_worker: Option<String>,
    #[serde(default, rename = "type")]
    worker_type: Option<String>,
    #[serde(default)]
    scripts: Option<Vec<String>>,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    persistent: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RawAction {
    #[serde(default)]
    default_icon: Option<IconSpec>,
    #[serde(default)]
    default_title: Option<String>,
    #[serde(default)]
    default_popup: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawContentScript {
    matches: Vec<String>,
    #[serde(default)]
    exclude_matches: Vec<String>,
    #[serde(default)]
    js: Vec<String>,
    #[serde(default)]
    css: Vec<String>,
    #[serde(default)]
    run_at: RunAt,
    #[serde(default)]
    all_frames: bool,
    #[serde(default)]
    match_about_blank: bool,
    #[serde(default)]
    world: ExecutionWorld,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawWebAccessibleResources {
    V2(Vec<String>),
    V3(Vec<RawWarV3>),
}

#[derive(Debug, Deserialize)]
struct RawWarV3 {
    resources: Vec<String>,
    #[serde(default)]
    matches: Vec<String>,
    #[serde(default)]
    extension_ids: Vec<String>,
    #[serde(default)]
    use_dynamic_url: bool,
}

#[derive(Debug, Deserialize)]
struct RawDnr {
    #[serde(default)]
    rule_resources: Vec<DnrRulesetManifest>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawCsp {
    V2(String),
    V3(ContentSecurityPolicy),
}

#[derive(Debug, Deserialize)]
struct RawBrowserSpecificSettings {
    #[serde(default)]
    gecko: Option<RawGeckoSettings>,
}

#[derive(Debug, Deserialize)]
struct RawGeckoSettings {
    #[serde(default)]
    id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mv2_and_normalizes_host_permissions() {
        let json = r#"{
            "manifest_version": 2,
            "name": "MV2 Demo",
            "version": "1.2.0",
            "permissions": ["tabs", "storage", "https://*.example.com/*"],
            "browser_action": { "default_title": "Click me", "default_popup": "popup.html" },
            "background": { "scripts": ["bg.js"], "persistent": false },
            "web_accessible_resources": ["assets/logo.png"]
        }"#;
        let m = NormalizedManifest::parse_json(json).unwrap();
        assert_eq!(m.manifest_version, ManifestVersion::V2);
        assert!(m.required_permissions.has_api(&ApiPermission::Tabs));
        assert!(m.required_permissions.has_api(&ApiPermission::Storage));
        assert!(m
            .required_permissions
            .has_host_str("https://docs.example.com/guide"));
        assert_eq!(
            m.action.as_ref().and_then(|a| a.default_popup.as_deref()),
            Some("popup.html")
        );
        assert_eq!(m.web_accessible_resources.len(), 1);
    }

    #[test]
    fn parses_mv3_manifest() {
        let json = r#"{
            "manifest_version": 3,
            "name": "MV3 Demo",
            "version": "2.0.0",
            "permissions": ["scripting", "declarativeNetRequest"],
            "host_permissions": ["<all_urls>"],
            "action": { "default_title": "MV3 Action" },
            "background": { "service_worker": "sw.js", "type": "module" },
            "browser_specific_settings": { "gecko": { "id": "demo@example.org" } }
        }"#;
        let m = NormalizedManifest::parse_json(json).unwrap();
        assert_eq!(m.manifest_version, ManifestVersion::V3);
        assert_eq!(m.explicit_id.as_deref(), Some("demo@example.org"));
        assert!(matches!(
            m.background,
            Some(BackgroundSpec::ServiceWorker {
                is_module: true,
                ..
            })
        ));
    }
}
