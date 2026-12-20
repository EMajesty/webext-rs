use crate::error::WebExtResult;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Placeholder definition inside `_locales/<lang>/messages.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePlaceholder {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<String>,
}

/// Single localized message entry inside `_locales/<lang>/messages.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageEntry {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub placeholders: HashMap<String, MessagePlaceholder>,
}

/// Full message table for a single locale (keys stored lowercase for case-insensitive lookup per spec).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocaleMessages {
    entries: HashMap<String, MessageEntry>,
}

impl LocaleMessages {
    pub fn from_json(json: &str) -> WebExtResult<Self> {
        let raw: HashMap<String, MessageEntry> = serde_json::from_str(json)?;
        let entries = raw
            .into_iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v))
            .collect();
        Ok(Self { entries })
    }

    pub fn insert(&mut self, key: impl Into<String>, entry: MessageEntry) {
        self.entries.insert(key.into().to_ascii_lowercase(), entry);
    }

    pub fn get(&self, key: &str) -> Option<&MessageEntry> {
        self.entries.get(&key.to_ascii_lowercase())
    }
}

/// Multi-locale i18n catalog for an extension supporting WebExtension fallback rules
/// and `__MSG_<name>__` manifest/CSS template expansion.
#[derive(Debug, Clone, Default)]
pub struct LocaleCatalog {
    default_locale: Option<String>,
    locales: HashMap<String, LocaleMessages>,
}

impl LocaleCatalog {
    pub fn new(default_locale: Option<String>) -> Self {
        Self {
            default_locale: default_locale.map(|l| normalize_locale(&l)),
            locales: HashMap::new(),
        }
    }

    pub fn add_locale(&mut self, locale: &str, messages: LocaleMessages) {
        self.locales.insert(normalize_locale(locale), messages);
    }

    pub fn add_locale_json(&mut self, locale: &str, json: &str) -> WebExtResult<()> {
        let msgs = LocaleMessages::from_json(json)?;
        self.add_locale(locale, msgs);
        Ok(())
    }

    pub fn default_locale(&self) -> Option<&str> {
        self.default_locale.as_deref()
    }

    /// Resolves a message key with optional positional substitutions and predefined `@@` messages.
    pub fn get_message(
        &self,
        key: &str,
        substitutions: &[String],
        ui_locale: &str,
        extension_id: &str,
    ) -> Option<String> {
        // Predefined WebExtension messages
        match key {
            "@@extension_id" => return Some(extension_id.to_owned()),
            "@@ui_locale" => return Some(ui_locale.to_owned()),
            "@@bidi_dir" => {
                let rtl = is_rtl_locale(ui_locale);
                return Some(if rtl { "rtl" } else { "ltr" }.to_owned());
            }
            "@@bidi_reversed_dir" => {
                let rtl = is_rtl_locale(ui_locale);
                return Some(if rtl { "ltr" } else { "rtl" }.to_owned());
            }
            "@@bidi_start_edge" => {
                let rtl = is_rtl_locale(ui_locale);
                return Some(if rtl { "right" } else { "left" }.to_owned());
            }
            "@@bidi_end_edge" => {
                let rtl = is_rtl_locale(ui_locale);
                return Some(if rtl { "left" } else { "right" }.to_owned());
            }
            _ => {}
        }

        let entry = self.lookup_entry(key, ui_locale)?;
        Some(format_message(entry, substitutions))
    }

    /// Replaces all `__MSG_<key>__` tokens in a string (used for manifest fields and CSS).
    pub fn localize_string(&self, input: &str, ui_locale: &str, extension_id: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut rest = input;

        while let Some(start) = rest.find("__MSG_") {
            out.push_str(&rest[..start]);
            let after_prefix = &rest[start + 6..];
            if let Some(end) = after_prefix.find("__") {
                let key = &after_prefix[..end];
                if let Some(val) = self.get_message(key, &[], ui_locale, extension_id) {
                    out.push_str(&val);
                } else {
                    out.push_str(&rest[start..start + 6 + end + 2]);
                }
                rest = &after_prefix[end + 2..];
            } else {
                out.push_str(&rest[start..]);
                return out;
            }
        }
        out.push_str(rest);
        out
    }

    fn lookup_entry(&self, key: &str, ui_locale: &str) -> Option<&MessageEntry> {
        let normalized = normalize_locale(ui_locale);
        if let Some(entry) = self.locales.get(&normalized).and_then(|m| m.get(key)) {
            return Some(entry);
        }
        // Fallback from `en_us` -> `en`
        if let Some((lang, _)) = normalized.split_once('_') {
            if let Some(entry) = self.locales.get(lang).and_then(|m| m.get(key)) {
                return Some(entry);
            }
        }
        // Fallback to manifest default_locale
        if let Some(default) = &self.default_locale {
            if let Some(entry) = self.locales.get(default).and_then(|m| m.get(key)) {
                return Some(entry);
            }
        }
        None
    }
}

fn normalize_locale(locale: &str) -> String {
    locale.trim().replace('-', "_").to_ascii_lowercase()
}

fn is_rtl_locale(locale: &str) -> bool {
    let norm = normalize_locale(locale);
    let lang = norm.split('_').next().unwrap_or("");
    matches!(lang, "ar" | "fa" | "he" | "iw" | "ur" | "yi")
}

fn format_message(entry: &MessageEntry, substitutions: &[String]) -> String {
    // Build case-insensitive placeholder map with $1..$9 applied to placeholder content.
    let mut placeholders: HashMap<String, String> = HashMap::new();
    for (name, ph) in &entry.placeholders {
        let resolved = apply_positional(&ph.content, substitutions);
        placeholders.insert(name.to_ascii_lowercase(), resolved);
    }

    // First expand named `$PLACEHOLDER$` references and escaped `$$`.
    let mut intermediate = String::with_capacity(entry.message.len());
    let bytes = entry.message.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                intermediate.push('$');
                i += 2;
                continue;
            }
            if let Some(rel_end) = entry.message[i + 1..].find('$') {
                let candidate = &entry.message[i + 1..i + 1 + rel_end];
                if !candidate.is_empty()
                    && candidate
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'@')
                {
                    if let Some(replacement) = placeholders.get(&candidate.to_ascii_lowercase()) {
                        intermediate.push_str(replacement);
                        i += rel_end + 2;
                        continue;
                    }
                }
            }
        }
        let ch = entry.message[i..].chars().next().unwrap();
        intermediate.push(ch);
        i += ch.len_utf8();
    }

    apply_positional(&intermediate, substitutions)
}

fn apply_positional(input: &str, substitutions: &[String]) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            if let Some(digit) = chars[i + 1].to_digit(10) {
                if (1..=9).contains(&digit) {
                    if let Some(sub) = substitutions.get((digit - 1) as usize) {
                        out.push_str(sub);
                    }
                    i += 2;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_placeholders_and_fallbacks() {
        let mut cat = LocaleCatalog::new(Some("en".to_owned()));
        cat.add_locale_json(
            "en",
            r#"{
                "extName": { "message": "Super Blocker" },
                "greeting": {
                    "message": "Hello, $USER$! Blocked $COUNT$ ads.",
                    "placeholders": {
                        "user": { "content": "$1" },
                        "count": { "content": "$2" }
                    }
                }
            }"#,
        )
        .unwrap();
        cat.add_locale_json("en_GB", r#"{ "colour": { "message": "Colour" } }"#)
            .unwrap();

        let msg = cat
            .get_message(
                "greeting",
                &["Alice".to_owned(), "42".to_owned()],
                "en-GB",
                "ext-1",
            )
            .unwrap();
        assert_eq!(msg, "Hello, Alice! Blocked 42 ads.");
        assert_eq!(
            cat.get_message("colour", &[], "en-GB", "ext-1").as_deref(),
            Some("Colour")
        );
        assert_eq!(
            cat.localize_string("Title: __MSG_extName__", "fr-FR", "ext-1"),
            "Title: Super Blocker"
        );
        assert_eq!(
            cat.get_message("@@bidi_dir", &[], "ar-EG", "ext-1").as_deref(),
            Some("rtl")
        );
    }
}
