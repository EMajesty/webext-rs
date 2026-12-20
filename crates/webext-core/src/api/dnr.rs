use crate::api::web_request::{HttpHeader, ResourceType, WebRequestDetails};
use crate::id::{ExtensionId, RuleId};
use regex::Regex;
use serde::{Deserialize, Serialize};
use url::Url;

/// Type of action performed by a `declarativeNetRequest` rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleActionType {
    Block,
    Redirect,
    Allow,
    UpgradeScheme,
    ModifyHeaders,
    AllowAllRequests,
}

impl RuleActionType {
    /// Spec action-type precedence when priorities are equal (higher wins).
    fn tie_break_rank(self) -> u8 {
        match self {
            Self::Allow => 5,
            Self::AllowAllRequests => 4,
            Self::Block => 3,
            Self::UpgradeScheme => 2,
            Self::Redirect => 1,
            Self::ModifyHeaders => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HeaderOperation {
    Append,
    Set,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModifyHeaderInfo {
    pub header: String,
    pub operation: HeaderOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedirectSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex_substitution: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleAction {
    #[serde(rename = "type")]
    pub action_type: RuleActionType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect: Option<RedirectSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_headers: Option<Vec<ModifyHeaderInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_headers: Option<Vec<ModifyHeaderInfo>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DomainType {
    FirstParty,
    ThirdParty,
}

/// Condition determining whether a DNR rule matches a network request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleCondition {
    /// Adblock-style URL filter (supports `||` domain anchor, `|` start/end anchor, `^` separator, `*` wildcard).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_filter: Option<String>,
    /// Regular expression filter matched against the full request URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex_filter: Option<String>,
    #[serde(default)]
    pub is_url_filter_case_sensitive: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initiator_domains: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded_initiator_domains: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_domains: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded_request_domains: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_types: Option<Vec<ResourceType>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded_resource_types: Option<Vec<ResourceType>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_methods: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded_request_methods: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_type: Option<DomainType>,
}

/// Single `declarativeNetRequest.Rule`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DnrRule {
    pub id: RuleId,
    #[serde(default = "default_priority")]
    pub priority: u32,
    pub action: RuleAction,
    pub condition: RuleCondition,
}

fn default_priority() -> u32 {
    1
}

/// Options passed to `declarativeNetRequest.updateDynamicRules` / `updateSessionRules`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRuleOptions {
    #[serde(default)]
    pub remove_rule_ids: Vec<RuleId>,
    #[serde(default)]
    pub add_rules: Vec<DnrRule>,
}

/// Options passed to `declarativeNetRequest.updateEnabledRulesets`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRulesetOptions {
    #[serde(default)]
    pub disable_ruleset_ids: Vec<String>,
    #[serde(default)]
    pub enable_ruleset_ids: Vec<String>,
}

/// Outcome of evaluating a network request against all active DNR rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DnrMatchOutcome {
    pub extension_id: ExtensionId,
    pub rule_id: RuleId,
    pub priority: u32,
    pub action: RuleAction,
    /// Computed redirect URL (for `Redirect` or `UpgradeScheme` actions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_redirect_url: Option<String>,
}

/// Complete result of evaluating all matching DNR rules for a single network request,
/// including both the primary winning action and additive `ModifyHeaders` operations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DnrEvaluation {
    /// Winning non-header action (`Block`, `Allow`, `AllowAllRequests`, `Redirect`, `UpgradeScheme`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_action: Option<DnrMatchOutcome>,
    /// Additive request header modifications sorted from highest to lowest priority.
    #[serde(default)]
    pub request_headers: Vec<ModifyHeaderInfo>,
    /// Additive response header modifications sorted from highest to lowest priority.
    #[serde(default)]
    pub response_headers: Vec<ModifyHeaderInfo>,
    /// Every matching rule outcome (useful for `declarativeNetRequestFeedback` debugging).
    #[serde(default)]
    pub matched_rules: Vec<DnrMatchOutcome>,
}

/// Engine-independent `declarativeNetRequest` rule evaluator.
///
/// Browser engines can call [`DnrEngine::evaluate`] or [`DnrEngine::evaluate_all`]
/// (or via `ExtensionManager::evaluate_dnr` / `evaluate_dnr_full`)
/// on outgoing network requests to apply MV3 declarative blocking, redirects, scheme upgrades,
/// allowlists, and header modifications without executing extension JS.
pub struct DnrEngine;

impl DnrEngine {
    /// Evaluates a request against `(extension_id, rule)` pairs and returns the highest-priority
    /// winning action.
    pub fn evaluate<'a>(
        request: &WebRequestDetails,
        rules: impl IntoIterator<Item = (&'a ExtensionId, &'a DnrRule)>,
    ) -> Option<DnrMatchOutcome> {
        let full = Self::evaluate_all(request, rules);
        full.primary_action
            .or_else(|| full.matched_rules.into_iter().next())
    }

    /// Evaluates all matching DNR rules for `request`, separating the winning primary action
    /// from additive `ModifyHeaders` modifications (which are skipped if an `Allow`/`AllowAllRequests`
    /// rule of equal or higher priority wins).
    pub fn evaluate_all<'a>(
        request: &WebRequestDetails,
        rules: impl IntoIterator<Item = (&'a ExtensionId, &'a DnrRule)>,
    ) -> DnrEvaluation {
        let Ok(parsed_url) = Url::parse(&request.url) else {
            return DnrEvaluation::default();
        };
        let initiator_url = request
            .initiator
            .as_deref()
            .and_then(|s| Url::parse(s).ok());

        let mut matched: Vec<DnrMatchOutcome> = Vec::new();

        for (ext_id, rule) in rules {
            if !condition_matches(&rule.condition, request, &parsed_url, initiator_url.as_ref()) {
                continue;
            }
            let resolved_redirect_url = resolve_redirect(ext_id, rule, &request.url, &parsed_url);
            matched.push(DnrMatchOutcome {
                extension_id: ext_id.clone(),
                rule_id: rule.id,
                priority: rule.priority,
                action: rule.action.clone(),
                resolved_redirect_url,
            });
        }

        // Sort highest priority first, then spec tie-break rank.
        matched.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| {
                    b.action
                        .action_type
                        .tie_break_rank()
                        .cmp(&a.action.action_type.tie_break_rank())
                })
                .then_with(|| a.rule_id.cmp(&b.rule_id))
        });

        let primary_action = matched
            .iter()
            .find(|m| m.action.action_type != RuleActionType::ModifyHeaders)
            .cloned();

        let allow_priority = primary_action
            .as_ref()
            .filter(|m| {
                matches!(
                    m.action.action_type,
                    RuleActionType::Allow | RuleActionType::AllowAllRequests
                )
            })
            .map(|m| m.priority);

        let mut request_headers = Vec::new();
        let mut response_headers = Vec::new();

        for m in &matched {
            if m.action.action_type != RuleActionType::ModifyHeaders {
                continue;
            }
            if let Some(ap) = allow_priority {
                if m.priority <= ap {
                    continue;
                }
            }
            if let Some(reqs) = &m.action.request_headers {
                request_headers.extend(reqs.iter().cloned());
            }
            if let Some(resps) = &m.action.response_headers {
                response_headers.extend(resps.iter().cloned());
            }
        }

        DnrEvaluation {
            primary_action,
            request_headers,
            response_headers,
            matched_rules: matched,
        }
    }

    /// Applies DNR `ModifyHeaders` operations (`Set`, `Append`, `Remove`) in-place to an HTTP header list
    /// using case-insensitive header name matching per RFC 9110.
    pub fn apply_header_modifications(
        headers: &mut Vec<HttpHeader>,
        modifications: &[ModifyHeaderInfo],
    ) {
        for m in modifications {
            match m.operation {
                HeaderOperation::Remove => {
                    headers.retain(|h| !h.name.eq_ignore_ascii_case(&m.header));
                }
                HeaderOperation::Set => {
                    headers.retain(|h| !h.name.eq_ignore_ascii_case(&m.header));
                    headers.push(HttpHeader {
                        name: m.header.clone(),
                        value: m.value.clone(),
                        binary_value: None,
                    });
                }
                HeaderOperation::Append => {
                    headers.push(HttpHeader {
                        name: m.header.clone(),
                        value: m.value.clone(),
                        binary_value: None,
                    });
                }
            }
        }
    }
}

fn resolve_redirect(
    ext_id: &ExtensionId,
    rule: &DnrRule,
    raw_url: &str,
    parsed: &Url,
) -> Option<String> {
    match rule.action.action_type {
        RuleActionType::UpgradeScheme => {
            if parsed.scheme() == "http" {
                let mut upgraded = parsed.clone();
                let _ = upgraded.set_scheme("https");
                Some(upgraded.to_string())
            } else {
                None
            }
        }
        RuleActionType::Redirect => {
            let spec = rule.action.redirect.as_ref()?;
            if let Some(url) = &spec.url {
                return Some(url.clone());
            }
            if let Some(ext_path) = &spec.extension_path {
                let path = ext_path.trim_start_matches('/');
                return Some(format!("webext://{}/{path}", ext_id.as_str()));
            }
            if let (Some(regex_str), Some(subst)) = (
                rule.condition.regex_filter.as_deref(),
                spec.regex_substitution.as_deref(),
            ) {
                if let Ok(re) = Regex::new(regex_str) {
                    // Convert Chrome-style `\1` backrefs to Rust regex `${1}`
                    let rust_subst = convert_backrefs(subst);
                    return Some(re.replace(raw_url, rust_subst.as_str()).into_owned());
                }
            }
            None
        }
        _ => None,
    }
}

fn convert_backrefs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit() {
            out.push_str(&format!("${{{}}}", chars[i + 1]));
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn condition_matches(
    cond: &RuleCondition,
    req: &WebRequestDetails,
    url: &Url,
    initiator: Option<&Url>,
) -> bool {
    if let Some(types) = &cond.resource_types {
        if !types.contains(&req.resource_type) {
            return false;
        }
    }
    if let Some(excl) = &cond.excluded_resource_types {
        if excl.contains(&req.resource_type) {
            return false;
        }
    }
    if let Some(methods) = &cond.request_methods {
        if !methods.iter().any(|m| m.eq_ignore_ascii_case(&req.method)) {
            return false;
        }
    }
    if let Some(excl) = &cond.excluded_request_methods {
        if excl.iter().any(|m| m.eq_ignore_ascii_case(&req.method)) {
            return false;
        }
    }

    let req_host = url.host_str().unwrap_or("");
    if let Some(domains) = &cond.request_domains {
        if !domains.iter().any(|d| host_matches_domain(req_host, d)) {
            return false;
        }
    }
    if let Some(excl) = &cond.excluded_request_domains {
        if excl.iter().any(|d| host_matches_domain(req_host, d)) {
            return false;
        }
    }

    let init_host = initiator.and_then(|u| u.host_str()).unwrap_or("");
    if let Some(domains) = &cond.initiator_domains {
        if init_host.is_empty() || !domains.iter().any(|d| host_matches_domain(init_host, d)) {
            return false;
        }
    }
    if let Some(excl) = &cond.excluded_initiator_domains {
        if !init_host.is_empty() && excl.iter().any(|d| host_matches_domain(init_host, d)) {
            return false;
        }
    }

    if let Some(domain_type) = cond.domain_type {
        let same_site = !init_host.is_empty()
            && (host_matches_domain(req_host, init_host)
                || host_matches_domain(init_host, req_host));
        match domain_type {
            DomainType::FirstParty if !same_site => return false,
            DomainType::ThirdParty if same_site => return false,
            _ => {}
        }
    }

    let case_sensitive = cond.is_url_filter_case_sensitive.unwrap_or(false);
    if let Some(filter) = &cond.url_filter {
        if !matches_url_filter(filter, &req.url, case_sensitive) {
            return false;
        }
    }
    if let Some(regex_str) = &cond.regex_filter {
        let pattern = if case_sensitive {
            regex_str.clone()
        } else {
            format!("(?i){regex_str}")
        };
        match Regex::new(&pattern) {
            Ok(re) if re.is_match(&req.url) => {}
            _ => return false,
        }
    }

    true
}

fn host_matches_domain(host: &str, domain: &str) -> bool {
    let h = host.to_ascii_lowercase();
    let d = domain.to_ascii_lowercase();
    h == d || (h.len() > d.len() && h.ends_with(&d) && h.as_bytes()[h.len() - d.len() - 1] == b'.')
}

/// Evaluates a Chromium/WebExtension `urlFilter` pattern (`||`, `|`, `^`, `*`).
fn matches_url_filter(filter: &str, url: &str, case_sensitive: bool) -> bool {
    if filter.is_empty() || filter == "*" {
        return true;
    }

    let mut regex = String::new();
    if !case_sensitive {
        regex.push_str("(?i)");
    }

    let mut rest = filter;
    if let Some(after) = rest.strip_prefix("||") {
        // Domain anchor: matches start of domain after scheme:// or subdomain dot
        regex.push_str(r"^[a-zA-Z][a-zA-Z0-9+.-]*://([^/?#]*\.)?");
        rest = after;
    } else if let Some(after) = rest.strip_prefix('|') {
        regex.push('^');
        rest = after;
    }

    let anchored_end = if let Some(before) = rest.strip_suffix('|') {
        rest = before;
        true
    } else {
        false
    };

    for ch in rest.chars() {
        match ch {
            '*' => regex.push_str(".*"),
            '^' => regex.push_str(r"([^a-zA-Z0-9_.\-%]|$)"),
            other => regex.push_str(&regex::escape(&other.to_string())),
        }
    }

    if anchored_end {
        regex.push('$');
    }

    Regex::new(&regex)
        .map(|re| re.is_match(url))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{FrameId, TabId};

    fn sample_req(url: &str, rtype: ResourceType) -> WebRequestDetails {
        WebRequestDetails {
            request_id: "1".into(),
            url: url.into(),
            method: "GET".into(),
            frame_id: FrameId::TOP_LEVEL,
            parent_frame_id: FrameId(-1),
            tab_id: TabId(1),
            resource_type: rtype,
            time_stamp: 0,
            initiator: Some("https://news.example.com".into()),
            status_code: None,
            request_headers: None,
            response_headers: None,
        }
    }

    #[test]
    fn evaluates_block_allow_and_upgrade_priorities() {
        let ext = ExtensionId::new("blocker@test");
        let block_rule = DnrRule {
            id: RuleId(1),
            priority: 1,
            action: RuleAction {
                action_type: RuleActionType::Block,
                redirect: None,
                request_headers: None,
                response_headers: None,
            },
            condition: RuleCondition {
                url_filter: Some("||ads.tracker.net^".into()),
                resource_types: Some(vec![ResourceType::Script]),
                ..Default::default()
            },
        };
        let allow_rule = DnrRule {
            id: RuleId(2),
            priority: 1,
            action: RuleAction {
                action_type: RuleActionType::Allow,
                redirect: None,
                request_headers: None,
                response_headers: None,
            },
            condition: RuleCondition {
                url_filter: Some("||ads.tracker.net/safe.js|".into()),
                ..Default::default()
            },
        };

        let blocked = DnrEngine::evaluate(
            &sample_req("https://sub.ads.tracker.net/evil.js", ResourceType::Script),
            [(&ext, &block_rule), (&ext, &allow_rule)],
        )
        .unwrap();
        assert_eq!(blocked.action.action_type, RuleActionType::Block);

        // Equal priority: Allow beats Block per spec!
        let allowed = DnrEngine::evaluate(
            &sample_req("https://ads.tracker.net/safe.js", ResourceType::Script),
            [(&ext, &block_rule), (&ext, &allow_rule)],
        )
        .unwrap();
        assert_eq!(allowed.action.action_type, RuleActionType::Allow);
    }
}
