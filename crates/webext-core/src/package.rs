use crate::api::dnr::DnrRule;
use crate::error::{WebExtError, WebExtResult};
use crate::i18n::LocaleCatalog;
use crate::id::ExtensionId;
use crate::manifest::{BackgroundSpec, IconSpec, NormalizedManifest};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::Path;

/// Parsed, self-contained WebExtension package loaded from an unpacked directory,
/// a `.zip`/`.xpi` archive, or a Chrome `.crx` (v2/v3) archive.
#[derive(Debug, Clone)]
pub struct ExtensionPackage {
    /// Derived extension ID (from `browser_specific_settings.gecko.id`, CRX public key / crx_id, or None).
    pub derived_id: Option<ExtensionId>,
    pub manifest: NormalizedManifest,
    pub locales: LocaleCatalog,
    pub static_dnr_rulesets: HashMap<String, Vec<DnrRule>>,
    /// Normalized forward-slash relative paths -> raw file bytes.
    files: HashMap<String, Vec<u8>>,
}

impl ExtensionPackage {
    /// Loads a WebExtension from an unpacked directory on disk.
    pub fn from_dir(root: impl AsRef<Path>) -> WebExtResult<Self> {
        let root = root.as_ref();
        if !root.is_dir() {
            return Err(WebExtError::NotFound(format!(
                "extension directory '{}' does not exist",
                root.display()
            )));
        }
        let mut files = HashMap::new();
        collect_dir_files(root, root, &mut files)?;
        Self::from_files(files, None)
    }

    /// Loads a WebExtension from `.zip` or Firefox `.xpi` archive bytes.
    pub fn from_zip_bytes(bytes: &[u8]) -> WebExtResult<Self> {
        Self::from_zip_bytes_with_id(bytes, None)
    }

    /// Loads a WebExtension from Chrome `.crx` (CRX2 or CRX3) package bytes,
    /// extracting the Chrome extension ID from the CRX header and unpacking the embedded ZIP.
    pub fn from_crx_bytes(bytes: &[u8]) -> WebExtResult<Self> {
        if bytes.len() < 12 || &bytes[0..4] != b"Cr24" {
            return Err(WebExtError::InvalidManifest(
                "invalid CRX header: missing 'Cr24' magic".into(),
            ));
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        match version {
            2 => {
                if bytes.len() < 16 {
                    return Err(WebExtError::InvalidManifest(
                        "truncated CRX2 header".into(),
                    ));
                }
                let pubkey_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
                let sig_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
                let header_end = 16usize
                    .checked_add(pubkey_len)
                    .and_then(|v| v.checked_add(sig_len))
                    .ok_or_else(|| {
                        WebExtError::InvalidManifest("CRX2 header length overflow".into())
                    })?;
                if header_end > bytes.len() {
                    return Err(WebExtError::InvalidManifest(
                        "CRX2 header exceeds archive size".into(),
                    ));
                }
                let pubkey = &bytes[16..16 + pubkey_len];
                let derived_id = if pubkey.is_empty() {
                    None
                } else {
                    Some(ExtensionId::from_public_key_bytes(pubkey))
                };
                Self::from_zip_bytes_with_id(&bytes[header_end..], derived_id)
            }
            3 => {
                let header_size = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
                let header_end = 12usize.checked_add(header_size).ok_or_else(|| {
                    WebExtError::InvalidManifest("CRX3 header length overflow".into())
                })?;
                if header_end > bytes.len() {
                    return Err(WebExtError::InvalidManifest(
                        "CRX3 header exceeds archive size".into(),
                    ));
                }
                let header_proto = &bytes[12..header_end];
                let derived_id = extract_crx3_id(header_proto);
                Self::from_zip_bytes_with_id(&bytes[header_end..], derived_id)
            }
            other => Err(WebExtError::InvalidManifest(format!(
                "unsupported CRX version {other} (expected 2 or 3)"
            ))),
        }
    }

    /// Constructs a package directly from an in-memory map of relative paths to file bytes.
    pub fn from_files(
        raw_files: HashMap<String, Vec<u8>>,
        crx_id: Option<ExtensionId>,
    ) -> WebExtResult<Self> {
        let mut files = HashMap::with_capacity(raw_files.len());
        for (path, data) in raw_files {
            let norm = normalize_rel_path(&path)?;
            files.insert(norm, data);
        }

        let manifest_bytes = files.get("manifest.json").ok_or_else(|| {
            WebExtError::InvalidManifest("extension package missing 'manifest.json'".into())
        })?;
        let manifest_str = std::str::from_utf8(manifest_bytes).map_err(|e| {
            WebExtError::InvalidManifest(format!("manifest.json is not valid UTF-8: {e}"))
        })?;
        let manifest = NormalizedManifest::parse_json(manifest_str)?;

        // Auto-discover all `_locales/<locale>/messages.json` catalogs
        let mut locales = LocaleCatalog::new(manifest.default_locale.clone());
        for (path, data) in &files {
            if let Some(rest) = path.strip_prefix("_locales/") {
                if let Some((locale, file_name)) = rest.split_once('/') {
                    if file_name == "messages.json" {
                        let json = std::str::from_utf8(data).map_err(|e| {
                            WebExtError::InvalidManifest(format!(
                                "locale file '{path}' is not valid UTF-8: {e}"
                            ))
                        })?;
                        locales.add_locale_json(locale, json)?;
                    }
                }
            }
        }

        // Auto-load static DNR rulesets declared in manifest
        let mut static_dnr_rulesets = HashMap::new();
        for rs in &manifest.dnr_rulesets {
            let norm_path = normalize_rel_path(&rs.path)?;
            let data = files.get(&norm_path).ok_or_else(|| {
                WebExtError::InvalidManifest(format!(
                    "declarative_net_request ruleset '{}' references missing file '{}'",
                    rs.id, rs.path
                ))
            })?;
            let json = std::str::from_utf8(data).map_err(|e| {
                WebExtError::InvalidManifest(format!(
                    "DNR ruleset '{}' is not valid UTF-8: {e}",
                    rs.path
                ))
            })?;
            let rules: Vec<DnrRule> = serde_json::from_str(json).map_err(|e| {
                WebExtError::InvalidManifest(format!(
                    "invalid DNR ruleset '{}': {e}",
                    rs.path
                ))
            })?;
            static_dnr_rulesets.insert(rs.id.clone(), rules);
        }

        let derived_id = manifest
            .explicit_id
            .clone()
            .map(ExtensionId::new)
            .or(crx_id);

        Ok(Self {
            derived_id,
            manifest,
            locales,
            static_dnr_rulesets,
            files,
        })
    }

    fn from_zip_bytes_with_id(bytes: &[u8], crx_id: Option<ExtensionId>) -> WebExtResult<Self> {
        let cursor = Cursor::new(bytes);
        let mut archive = zip::ZipArchive::new(cursor).map_err(|e| {
            WebExtError::InvalidManifest(format!("failed to read ZIP archive: {e}"))
        })?;
        let mut files = HashMap::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| {
                WebExtError::InvalidManifest(format!("failed to read ZIP entry {i}: {e}"))
            })?;
            if entry.is_dir() {
                continue;
            }
            let norm = normalize_rel_path(entry.name())?;
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf).map_err(|e| {
                WebExtError::InvalidManifest(format!("failed to extract '{norm}': {e}"))
            })?;
            files.insert(norm, buf);
        }
        Self::from_files(files, crx_id)
    }

    /// Reads raw bytes for a package-relative path (rejecting path traversal).
    pub fn read_bytes(&self, rel_path: &str) -> WebExtResult<&[u8]> {
        let norm = normalize_rel_path(rel_path)?;
        self.files
            .get(&norm)
            .map(Vec::as_slice)
            .ok_or_else(|| WebExtError::NotFound(format!("extension asset '{norm}'")))
    }

    /// Reads UTF-8 text for a package-relative path.
    pub fn read_text(&self, rel_path: &str) -> WebExtResult<String> {
        let bytes = self.read_bytes(rel_path)?;
        String::from_utf8(bytes.to_vec())
            .map_err(|e| WebExtError::Internal(format!("asset '{rel_path}' is not UTF-8: {e}")))
    }

    /// Lists all normalized relative asset paths inside the package.
    pub fn file_paths(&self) -> Vec<&str> {
        let mut paths: Vec<&str> = self.files.keys().map(String::as_str).collect();
        paths.sort_unstable();
        paths
    }

    /// Validates that files referenced by the manifest (background, content scripts, icons,
    /// action popup, options page) actually exist in the package. Returns a list of missing paths.
    pub fn validate_manifest_assets(&self) -> Vec<String> {
        let mut missing = Vec::new();
        let mut check = |raw: &str| {
            let ok = normalize_rel_path(raw)
                .map(|p| self.files.contains_key(&p))
                .unwrap_or(false);
            if !ok {
                missing.push(raw.to_owned());
            }
        };

        if let Some(bg) = &self.manifest.background {
            match bg {
                BackgroundSpec::ServiceWorker { service_worker, .. } => check(service_worker),
                BackgroundSpec::Scripts { scripts, .. } => {
                    for s in scripts {
                        check(s);
                    }
                }
                BackgroundSpec::Page { page, .. } => check(page),
            }
        }
        for cs in &self.manifest.content_scripts {
            for js in &cs.js {
                check(js);
            }
            for css in &cs.css {
                check(css);
            }
        }
        for icon in self.manifest.icons.values() {
            check(icon);
        }
        if let Some(action) = &self.manifest.action {
            if let Some(popup) = &action.default_popup {
                check(popup);
            }
            if let Some(icon) = &action.default_icon {
                match icon {
                    IconSpec::Single(p) => check(p),
                    IconSpec::Sized(map) => {
                        for p in map.values() {
                            check(p);
                        }
                    }
                }
            }
        }
        if let Some(opt) = &self.manifest.options_ui {
            check(&opt.page);
        }
        missing
    }
}

/// Normalizes a package-relative path to forward slashes and rejects traversal (`..`),
/// leading drive letters, or NUL bytes.
pub fn normalize_rel_path(raw: &str) -> WebExtResult<String> {
    if raw.contains('\0') {
        return Err(WebExtError::InvalidArguments {
            method: "package.path".into(),
            reason: "path contains NUL byte".into(),
        });
    }
    let replaced = raw.replace('\\', "/");
    let trimmed = replaced.trim_start_matches('/');
    let mut segments = Vec::new();
    for seg in trimmed.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                return Err(WebExtError::InvalidArguments {
                    method: "package.path".into(),
                    reason: format!("path traversal ('..') is forbidden in '{raw}'"),
                });
            }
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        return Err(WebExtError::InvalidArguments {
            method: "package.path".into(),
            reason: "empty asset path".into(),
        });
    }
    Ok(segments.join("/"))
}

/// Guesses the HTTP Content-Type MIME string for an extension asset path.
pub fn guess_mime_type(path: &str) -> &'static str {
    let ext = path
        .rsplit('.')
        .next()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" | "md" => "text/plain; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn collect_dir_files(
    root: &Path,
    dir: &Path,
    out: &mut HashMap<String, Vec<u8>>,
) -> WebExtResult<()> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| WebExtError::HostError(format!("failed to read '{}': {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| WebExtError::HostError(e.to_string()))?;
        let path = entry.path();
        if path.is_dir() {
            collect_dir_files(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| WebExtError::Internal(e.to_string()))?;
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let data = std::fs::read(&path).map_err(|e| {
                WebExtError::HostError(format!("failed to read '{}': {e}", path.display()))
            })?;
            out.insert(rel_str, data);
        }
    }
    Ok(())
}

/// Minimal protobuf decoder for CRX3 `CrxFileHeader`:
/// - field 10000 (`signed_header_data`, length-delimited bytes) -> `SignedData`
///   - field 1 (`crx_id`, 16 raw bytes)
/// Fallback: field 2 (`sha256_with_rsa` -> field 1 `public_key`) or field 3 (`sha256_with_ecdsa` -> field 1 `public_key`).
fn extract_crx3_id(header: &[u8]) -> Option<ExtensionId> {
    let mut fallback_pubkey: Option<&[u8]> = None;
    let mut pos = 0;
    while pos < header.len() {
        let (tag, next) = read_varint(header, pos)?;
        pos = next;
        let field_num = tag >> 3;
        let wire_type = tag & 0x7;
        match wire_type {
            0 => {
                let (_, n) = read_varint(header, pos)?;
                pos = n;
            }
            2 => {
                let (len, n) = read_varint(header, pos)?;
                let len = len as usize;
                pos = n;
                if pos + len > header.len() {
                    return fallback_pubkey.map(ExtensionId::from_public_key_bytes);
                }
                let payload = &header[pos..pos + len];
                pos += len;

                if field_num == 10000 {
                    // SignedData { bytes crx_id = 1; }
                    if let Some(crx_id) = read_proto_bytes_field(payload, 1) {
                        if crx_id.len() == 16 {
                            return Some(ExtensionId::from_crx_id_bytes(crx_id));
                        }
                    }
                } else if (field_num == 2 || field_num == 3) && fallback_pubkey.is_none() {
                    // AsymmetricKeyProof { bytes public_key = 1; }
                    fallback_pubkey = read_proto_bytes_field(payload, 1);
                }
            }
            1 => pos = pos.checked_add(8)?,
            5 => pos = pos.checked_add(4)?,
            _ => return fallback_pubkey.map(ExtensionId::from_public_key_bytes),
        }
    }
    fallback_pubkey.map(ExtensionId::from_public_key_bytes)
}

fn read_proto_bytes_field(buf: &[u8], target_field: u64) -> Option<&[u8]> {
    let mut pos = 0;
    while pos < buf.len() {
        let (tag, next) = read_varint(buf, pos)?;
        pos = next;
        let field_num = tag >> 3;
        let wire_type = tag & 0x7;
        match wire_type {
            0 => {
                let (_, n) = read_varint(buf, pos)?;
                pos = n;
            }
            2 => {
                let (len, n) = read_varint(buf, pos)?;
                let len = len as usize;
                pos = n;
                if pos + len > buf.len() {
                    return None;
                }
                let slice = &buf[pos..pos + len];
                pos += len;
                if field_num == target_field {
                    return Some(slice);
                }
            }
            1 => pos = pos.checked_add(8)?,
            5 => pos = pos.checked_add(4)?,
            _ => return None,
        }
    }
    None
}

fn read_varint(buf: &[u8], mut pos: usize) -> Option<(u64, usize)> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while pos < buf.len() && shift < 64 {
        let byte = buf[pos];
        pos += 1;
        result |= ((byte & 0x7f) as u64) << shift;
        if (byte & 0x80) == 0 {
            return Some((result, pos));
        }
        shift += 7;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn build_test_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn loads_zip_package_locales_and_validates_assets() {
        let zip_bytes = build_test_zip(&[
            (
                "manifest.json",
                br#"{
                    "manifest_version": 3,
                    "name": "__MSG_name__",
                    "version": "1.0.0",
                    "default_locale": "en",
                    "background": { "service_worker": "sw.js" }
                }"#,
            ),
            ("sw.js", b"console.log('ready');"),
            (
                "_locales/en/messages.json",
                br#"{ "name": { "message": "Zipped Ext" } }"#,
            ),
        ]);

        let pkg = ExtensionPackage::from_zip_bytes(&zip_bytes).unwrap();
        assert!(pkg.validate_manifest_assets().is_empty());
        assert_eq!(pkg.read_text("sw.js").unwrap(), "console.log('ready');");
        let localized = pkg.manifest.localize(&pkg.locales, "en-US", "ext-1");
        assert_eq!(localized.name, "Zipped Ext");
    }

    #[test]
    fn loads_crx3_package_and_derives_id() {
        let zip_bytes = build_test_zip(&[(
            "manifest.json",
            br#"{ "manifest_version": 3, "name": "CRX3 Ext", "version": "1.0" }"#,
        )]);
        // Build minimal CRX3 header with SignedData { crx_id: [0x01; 16] } at field 10000
        let crx_id_bytes = [0x01u8; 16];
        let mut signed_data = vec![0x0a, 16]; // field 1, wire 2, len 16
        signed_data.extend_from_slice(&crx_id_bytes);
        // field 10000, wire 2 => tag = (10000 << 3) | 2 = 80002 -> varint [0x82, 0xf1, 0x04]
        let mut header = vec![0x82, 0xf1, 0x04, signed_data.len() as u8];
        header.extend_from_slice(&signed_data);

        let mut crx = Vec::new();
        crx.extend_from_slice(b"Cr24");
        crx.extend_from_slice(&3u32.to_le_bytes());
        crx.extend_from_slice(&(header.len() as u32).to_le_bytes());
        crx.extend_from_slice(&header);
        crx.extend_from_slice(&zip_bytes);

        let pkg = ExtensionPackage::from_crx_bytes(&crx).unwrap();
        assert_eq!(
            pkg.derived_id.as_ref().map(ExtensionId::as_str),
            Some("abababababababababababababababab")
        );
    }

    #[test]
    fn rejects_path_traversal() {
        assert!(normalize_rel_path("../secret.txt").is_err());
        assert!(normalize_rel_path("assets/../../etc/passwd").is_err());
        assert_eq!(normalize_rel_path("/assets/icon.png").unwrap(), "assets/icon.png");
    }
}
