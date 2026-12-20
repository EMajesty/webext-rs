use crate::error::{WebExtError, WebExtResult};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;
use url::Url;

/// Scheme part of a WebExtension match pattern.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MatchScheme {
    /// `*` matches `http` and `https` (and `ws`/`wss` in some browsers; per W3C/Chrome/MDN spec `*` matches `http` and `https`).
    WildcardHttpHttps,
    Http,
    Https,
    Ws,
    Wss,
    Ftp,
    File,
    Data,
}

impl MatchScheme {
    fn matches(&self, scheme: &str) -> bool {
        match self {
            Self::WildcardHttpHttps => matches!(scheme, "http" | "https"),
            Self::Http => scheme == "http",
            Self::Https => scheme == "https",
            Self::Ws => scheme == "ws",
            Self::Wss => scheme == "wss",
            Self::Ftp => scheme == "ftp",
            Self::File => scheme == "file",
            Self::Data => scheme == "data",
        }
    }

    fn as_str(&self) -> &'static str {
        match self {
            Self::WildcardHttpHttps => "*",
            Self::Http => "http",
            Self::Https => "https",
            Self::Ws => "ws",
            Self::Wss => "wss",
            Self::Ftp => "ftp",
            Self::File => "file",
            Self::Data => "data",
        }
    }
}

/// Host part of a WebExtension match pattern.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MatchHost {
    /// `*` matches any host.
    Any,
    /// `*.example.com` matches `example.com` and any subdomain (`a.b.example.com`).
    Subdomain(String),
    /// Exact hostname match (case-insensitive).
    Exact(String),
    /// Empty host (allowed for `file:///` and `data:` schemes).
    Empty,
}

impl MatchHost {
    fn matches(&self, host: Option<&str>) -> bool {
        match self {
            Self::Any => host.is_some(),
            Self::Empty => host.is_none() || host == Some(""),
            Self::Exact(expected) => host.is_some_and(|h| h.eq_ignore_ascii_case(expected)),
            Self::Subdomain(domain) => match host {
                Some(h) => {
                    let h_lower = h.to_ascii_lowercase();
                    h_lower == *domain
                        || (h_lower.len() > domain.len()
                            && h_lower.ends_with(domain)
                            && h_lower.as_bytes()[h_lower.len() - domain.len() - 1] == b'.')
                }
                None => false,
            },
        }
    }
}

/// Parsed WebExtension match pattern per W3C WebExtensions / MDN / Chromium specification.
///
/// Examples:
/// - `<all_urls>`
/// - `*://*.example.com/*`
/// - `https://developer.mozilla.org/en-US/docs/*`
/// - `file:///*`
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MatchPattern {
    AllUrls,
    Pattern {
        scheme: MatchScheme,
        host: MatchHost,
        /// Optional port (rarely used in MV3, supported for compatibility).
        port: Option<String>,
        /// Path pattern starting with `/` (or arbitrary for `data:`), where `*` matches zero or more chars.
        path: String,
    },
}

impl MatchPattern {
    pub fn parse(raw: &str) -> WebExtResult<Self> {
        let trimmed = raw.trim();
        if trimmed == "<all_urls>" {
            return Ok(Self::AllUrls);
        }

        let err = |reason: &str| WebExtError::InvalidMatchPattern {
            pattern: raw.to_owned(),
            reason: reason.to_owned(),
        };

        // Special case: data:<path>
        if let Some(rest) = trimmed.strip_prefix("data:") {
            return Ok(Self::Pattern {
                scheme: MatchScheme::Data,
                host: MatchHost::Empty,
                port: None,
                path: rest.to_owned(),
            });
        }

        let (scheme_str, rest) = trimmed
            .split_once("://")
            .ok_or_else(|| err("missing '://' separator"))?;

        let scheme = match scheme_str.to_ascii_lowercase().as_str() {
            "*" => MatchScheme::WildcardHttpHttps,
            "http" => MatchScheme::Http,
            "https" => MatchScheme::Https,
            "ws" => MatchScheme::Ws,
            "wss" => MatchScheme::Wss,
            "ftp" => MatchScheme::Ftp,
            "file" => MatchScheme::File,
            _ => return Err(err("unsupported scheme")),
        };

        let slash_idx = rest
            .find('/')
            .ok_or_else(|| err("missing path component starting with '/'"))?;
        let authority = &rest[..slash_idx];
        let path = &rest[slash_idx..];

        let (host_str, port) = if authority.starts_with('[') {
            // IPv6 literal host like [::1] or [::1]:8080
            let close = authority
                .find(']')
                .ok_or_else(|| err("unterminated IPv6 host literal"))?;
            let host_part = &authority[..=close];
            let port_part = authority[close + 1..].strip_prefix(':').map(str::to_owned);
            (host_part, port_part)
        } else if let Some((h, p)) = authority.rsplit_once(':') {
            (h, Some(p.to_owned()))
        } else {
            (authority, None)
        };

        let host = if host_str.is_empty() {
            if scheme == MatchScheme::File {
                MatchHost::Empty
            } else {
                return Err(err("host cannot be empty for non-file schemes"));
            }
        } else if host_str == "*" {
            MatchHost::Any
        } else if let Some(domain) = host_str.strip_prefix("*.") {
            if domain.is_empty() || domain.contains('*') {
                return Err(err("wildcard '*' may only appear as leading '*.' in host"));
            }
            MatchHost::Subdomain(domain.to_ascii_lowercase())
        } else if host_str.contains('*') {
            return Err(err("wildcard '*' is only allowed as '*' or leading '*.'"));
        } else {
            MatchHost::Exact(host_str.to_ascii_lowercase())
        };

        Ok(Self::Pattern {
            scheme,
            host,
            port,
            path: path.to_owned(),
        })
    }

    /// Returns true if the parsed `Url` matches this pattern.
    pub fn matches_url(&self, url: &Url) -> bool {
        match self {
            Self::AllUrls => matches!(
                url.scheme(),
                "http" | "https" | "ws" | "wss" | "ftp" | "file"
            ),
            Self::Pattern {
                scheme,
                host,
                port,
                path,
            } => {
                if !scheme.matches(url.scheme()) {
                    return false;
                }
                if !host.matches(url.host_str()) {
                    return false;
                }
                if let Some(expected_port) = port {
                    if expected_port != "*" {
                        let actual_port = url.port_or_known_default().map(|p| p.to_string());
                        if actual_port.as_deref() != Some(expected_port.as_str()) {
                            return false;
                        }
                    }
                }
                // Match against path + query (per WebExtension spec, query string is part of path matching).
                let full_path = match url.query() {
                    Some(q) => format!("{}?{q}", url.path()),
                    None => url.path().to_owned(),
                };
                glob_match(path, &full_path)
            }
        }
    }

    /// Convenience helper accepting a URL string. Returns `false` if the URL cannot be parsed.
    pub fn matches_str(&self, url_str: &str) -> bool {
        Url::parse(url_str)
            .map(|u| self.matches_url(&u))
            .unwrap_or(false)
    }

    /// Returns true if the given raw string looks like a host match pattern (used to separate
    /// MV2 mixed `permissions` entries into API permissions vs host permissions).
    pub fn looks_like_pattern(raw: &str) -> bool {
        raw == "<all_urls>" || raw.contains("://") || raw.starts_with("data:")
    }
}

/// Simple wildcard glob matcher where `*` matches zero or more arbitrary characters.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }

    pi == p.len()
}

impl fmt::Display for MatchPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AllUrls => f.write_str("<all_urls>"),
            Self::Pattern {
                scheme,
                host,
                port,
                path,
            } => {
                if *scheme == MatchScheme::Data {
                    return write!(f, "data:{path}");
                }
                write!(f, "{}://", scheme.as_str())?;
                match host {
                    MatchHost::Any => f.write_str("*")?,
                    MatchHost::Subdomain(d) => write!(f, "*.{d}")?,
                    MatchHost::Exact(h) => f.write_str(h)?,
                    MatchHost::Empty => {}
                }
                if let Some(p) = port {
                    write!(f, ":{p}")?;
                }
                f.write_str(path)
            }
        }
    }
}

impl FromStr for MatchPattern {
    type Err = WebExtError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for MatchPattern {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for MatchPattern {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Collection of match patterns with deduplication and fast URL evaluation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MatchPatternSet {
    patterns: Vec<MatchPattern>,
}

impl MatchPatternSet {
    pub fn new() -> Self {
        Self {
            patterns: Vec::new(),
        }
    }

    pub fn from_patterns(patterns: impl IntoIterator<Item = MatchPattern>) -> Self {
        let mut set = Self::new();
        for p in patterns {
            set.insert(p);
        }
        set
    }

    pub fn parse_all<I, S>(raw: I) -> WebExtResult<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut set = Self::new();
        for item in raw {
            set.insert(MatchPattern::parse(item.as_ref())?);
        }
        Ok(set)
    }

    pub fn insert(&mut self, pattern: MatchPattern) {
        if !self.patterns.contains(&pattern) {
            self.patterns.push(pattern);
        }
    }

    pub fn remove(&mut self, pattern: &MatchPattern) -> bool {
        if let Some(pos) = self.patterns.iter().position(|p| p == pattern) {
            self.patterns.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn extend(&mut self, other: &Self) {
        for p in &other.patterns {
            self.insert(p.clone());
        }
    }

    pub fn contains(&self, pattern: &MatchPattern) -> bool {
        self.patterns.contains(pattern)
    }

    pub fn matches_url(&self, url: &Url) -> bool {
        self.patterns.iter().any(|p| p.matches_url(url))
    }

    pub fn matches_str(&self, url_str: &str) -> bool {
        Url::parse(url_str)
            .map(|u| self.matches_url(&u))
            .unwrap_or(false)
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    pub fn len(&self) -> usize {
        self.patterns.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &MatchPattern> {
        self.patterns.iter()
    }

    pub fn as_slice(&self) -> &[MatchPattern] {
        &self.patterns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_matches_patterns() {
        let p = MatchPattern::parse("*://*.example.com/app/*").unwrap();
        assert!(p.matches_str("https://example.com/app/index.html"));
        assert!(p.matches_str("http://sub.example.com/app/v2/run?x=1"));
        assert!(!p.matches_str("https://badexample.com/app/index.html"));
        assert!(!p.matches_str("ftp://example.com/app/index.html"));

        let all = MatchPattern::parse("<all_urls>").unwrap();
        assert!(all.matches_str("https://anything.org/path"));
        assert!(all.matches_str("file:///tmp/test.html"));
        assert!(!all.matches_str("about:blank"));

        let file_pat = MatchPattern::parse("file:///home/*").unwrap();
        assert!(file_pat.matches_str("file:///home/user/doc.txt"));
        assert!(!file_pat.matches_str("file:///etc/passwd"));
    }

    #[test]
    fn rejects_invalid_patterns() {
        assert!(MatchPattern::parse("http://exa*mple.com/*").is_err());
        assert!(MatchPattern::parse("http://example.com").is_err());
        assert!(MatchPattern::parse("chrome://extensions/*").is_err());
        assert!(MatchPattern::parse("https:///path").is_err());
    }
}
