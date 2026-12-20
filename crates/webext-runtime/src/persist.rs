use crate::manager::ExtensionManager;
use crate::snapshot::RuntimeSnapshot;
use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use webext_core::api::storage::{StorageAreaName, StorageChange, StorageKeys};
use webext_core::{ExtensionId, ExtensionPackage, WebExtError, WebExtResult};
use webext_host::{BrowserHost, StorageHost};

/// Sanitizes an [`ExtensionId`] into a safe single directory component (no `/`, `\`, `..`, or NUL).
fn safe_ext_dir(ext_id: &ExtensionId) -> String {
    ext_id
        .as_str()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Atomically writes `bytes` to `target` by writing a sibling temp file and renaming it into place.
fn atomic_write(target: &Path, bytes: &[u8]) -> WebExtResult<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            WebExtError::HostError(format!("failed to create '{}': {e}", parent.display()))
        })?;
    }
    let tmp = target.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| {
        WebExtError::HostError(format!("failed to write '{}': {e}", tmp.display()))
    })?;
    std::fs::rename(&tmp, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        WebExtError::HostError(format!(
            "failed to rename '{}' -> '{}': {e}",
            tmp.display(),
            target.display()
        ))
    })
}

/// Production on-disk [`StorageHost`] implementation for browser profiles.
///
/// - `storage.local` -> `<profile_dir>/storage/<ext_id>/local.json` (atomic writes)
/// - `storage.sync` -> `<profile_dir>/storage/<ext_id>/sync.json` (atomic writes)
/// - `storage.managed` -> `<profile_dir>/managed/<ext_id>.json` (read-only)
/// - `storage.session` -> in-memory only (cleared on browser restart per MV3 spec)
pub struct FileStorageHost {
    profile_dir: PathBuf,
    session: RwLock<HashMap<ExtensionId, HashMap<String, Value>>>,
}

impl FileStorageHost {
    pub fn open(profile_dir: impl AsRef<Path>) -> WebExtResult<Self> {
        let dir = profile_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|e| {
            WebExtError::HostError(format!(
                "failed to create profile storage dir '{}': {e}",
                dir.display()
            ))
        })?;
        Ok(Self {
            profile_dir: dir,
            session: RwLock::new(HashMap::new()),
        })
    }

    pub fn profile_dir(&self) -> &Path {
        &self.profile_dir
    }

    /// Writes a read-only enterprise policy file for `storage.managed`.
    pub fn write_managed_policy(
        &self,
        ext_id: &ExtensionId,
        items: &HashMap<String, Value>,
    ) -> WebExtResult<()> {
        let path = self.managed_path(ext_id);
        let bytes = serde_json::to_vec_pretty(items)?;
        atomic_write(&path, &bytes)
    }

    /// Deletes all on-disk and session storage belonging to an uninstalled extension.
    pub fn delete_extension_storage(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
        self.session.write().unwrap().remove(ext_id);
        let dir = self.ext_storage_dir(ext_id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| {
                WebExtError::HostError(format!("failed to remove '{}': {e}", dir.display()))
            })?;
        }
        Ok(())
    }

    fn ext_storage_dir(&self, ext_id: &ExtensionId) -> PathBuf {
        self.profile_dir.join("storage").join(safe_ext_dir(ext_id))
    }

    fn area_file(&self, ext_id: &ExtensionId, area: StorageAreaName) -> PathBuf {
        match area {
            StorageAreaName::Local => self.ext_storage_dir(ext_id).join("local.json"),
            StorageAreaName::Sync => self.ext_storage_dir(ext_id).join("sync.json"),
            StorageAreaName::Managed => self.managed_path(ext_id),
            StorageAreaName::Session => self.ext_storage_dir(ext_id).join("session.json"),
        }
    }

    fn managed_path(&self, ext_id: &ExtensionId) -> PathBuf {
        self.profile_dir
            .join("managed")
            .join(format!("{}.json", safe_ext_dir(ext_id)))
    }

    fn load_area(
        &self,
        ext_id: &ExtensionId,
        area: StorageAreaName,
    ) -> WebExtResult<HashMap<String, Value>> {
        if area == StorageAreaName::Session {
            return Ok(self
                .session
                .read()
                .unwrap()
                .get(ext_id)
                .cloned()
                .unwrap_or_default());
        }
        let path = self.area_file(ext_id, area);
        if !path.exists() {
            return Ok(HashMap::new());
        }
        let raw = std::fs::read(&path).map_err(|e| {
            WebExtError::HostError(format!("failed to read '{}': {e}", path.display()))
        })?;
        serde_json::from_slice(&raw).map_err(|e| {
            WebExtError::HostError(format!("corrupt storage file '{}': {e}", path.display()))
        })
    }

    fn save_area(
        &self,
        ext_id: &ExtensionId,
        area: StorageAreaName,
        map: &HashMap<String, Value>,
    ) -> WebExtResult<()> {
        if area == StorageAreaName::Session {
            self.session
                .write()
                .unwrap()
                .insert(ext_id.clone(), map.clone());
            return Ok(());
        }
        let path = self.area_file(ext_id, area);
        let bytes = serde_json::to_vec(map)?;
        atomic_write(&path, &bytes)
    }
}

#[async_trait(?Send)]
impl StorageHost for FileStorageHost {
    async fn get(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        keys: StorageKeys,
    ) -> WebExtResult<HashMap<String, Value>> {
        let area_map = self.load_area(extension_id, area)?;
        let mut out = HashMap::new();
        match keys {
            StorageKeys::All => out = area_map,
            StorageKeys::Single(k) => {
                if let Some(v) = area_map.get(&k) {
                    out.insert(k, v.clone());
                }
            }
            StorageKeys::List(list) => {
                for k in list {
                    if let Some(v) = area_map.get(&k) {
                        out.insert(k, v.clone());
                    }
                }
            }
            StorageKeys::Defaults(defaults) => {
                for (k, def) in defaults {
                    out.insert(k.clone(), area_map.get(&k).cloned().unwrap_or(def));
                }
            }
        }
        Ok(out)
    }

    async fn set(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        items: HashMap<String, Value>,
    ) -> WebExtResult<HashMap<String, StorageChange>> {
        let mut area_map = self.load_area(extension_id, area)?;
        let mut changes = HashMap::new();
        for (k, new_val) in items {
            let old_val = area_map.insert(k.clone(), new_val.clone());
            if old_val.as_ref() != Some(&new_val) {
                changes.insert(
                    k,
                    StorageChange {
                        old_value: old_val,
                        new_value: Some(new_val),
                    },
                );
            }
        }
        if !changes.is_empty() {
            self.save_area(extension_id, area, &area_map)?;
        }
        Ok(changes)
    }

    async fn remove(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        keys: Vec<String>,
    ) -> WebExtResult<HashMap<String, StorageChange>> {
        let mut area_map = self.load_area(extension_id, area)?;
        let mut changes = HashMap::new();
        for k in keys {
            if let Some(old) = area_map.remove(&k) {
                changes.insert(
                    k,
                    StorageChange {
                        old_value: Some(old),
                        new_value: None,
                    },
                );
            }
        }
        if !changes.is_empty() {
            self.save_area(extension_id, area, &area_map)?;
        }
        Ok(changes)
    }

    async fn clear(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
    ) -> WebExtResult<HashMap<String, StorageChange>> {
        let area_map = self.load_area(extension_id, area)?;
        if area_map.is_empty() {
            return Ok(HashMap::new());
        }
        let changes: HashMap<String, StorageChange> = area_map
            .into_iter()
            .map(|(k, old)| {
                (
                    k,
                    StorageChange {
                        old_value: Some(old),
                        new_value: None,
                    },
                )
            })
            .collect();
        self.save_area(extension_id, area, &HashMap::new())?;
        Ok(changes)
    }

    async fn get_bytes_in_use(
        &self,
        extension_id: &ExtensionId,
        area: StorageAreaName,
        keys: Option<Vec<String>>,
    ) -> WebExtResult<usize> {
        let area_map = self.load_area(extension_id, area)?;
        let total = match keys {
            None => area_map
                .iter()
                .map(|(k, v)| k.len() + serde_json::to_string(v).map(|s| s.len()).unwrap_or(0))
                .sum(),
            Some(list) => list
                .iter()
                .filter_map(|k| area_map.get(k).map(|v| (k, v)))
                .map(|(k, v)| k.len() + serde_json::to_string(v).map(|s| s.len()).unwrap_or(0))
                .sum(),
        };
        Ok(total)
    }
}

/// On-disk persistent registry storing installed extension packages and [`RuntimeSnapshot`] state
/// under a browser profile directory (`<profile_dir>/registry.json` + `<profile_dir>/packages/<id>/`).
pub struct ExtensionRegistry {
    profile_dir: PathBuf,
}

impl ExtensionRegistry {
    pub fn open(profile_dir: impl AsRef<Path>) -> WebExtResult<Self> {
        let dir = profile_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(dir.join("packages")).map_err(|e| {
            WebExtError::HostError(format!(
                "failed to initialize extension registry '{}': {e}",
                dir.display()
            ))
        })?;
        Ok(Self { profile_dir: dir })
    }

    pub fn profile_dir(&self) -> &Path {
        &self.profile_dir
    }

    fn registry_file(&self) -> PathBuf {
        self.profile_dir.join("registry.json")
    }

    fn package_dir(&self, ext_id: &ExtensionId) -> PathBuf {
        self.profile_dir.join("packages").join(safe_ext_dir(ext_id))
    }

    /// Writes an [`ExtensionPackage`]'s files unpacked into `<profile_dir>/packages/<ext_id>/`.
    pub fn persist_package(
        &self,
        ext_id: &ExtensionId,
        pkg: &ExtensionPackage,
    ) -> WebExtResult<()> {
        let pkg_root = self.package_dir(ext_id);
        if pkg_root.exists() {
            std::fs::remove_dir_all(&pkg_root).map_err(|e| {
                WebExtError::HostError(format!("failed to clean '{}': {e}", pkg_root.display()))
            })?;
        }
        std::fs::create_dir_all(&pkg_root).map_err(|e| {
            WebExtError::HostError(format!("failed to create '{}': {e}", pkg_root.display()))
        })?;
        for rel in pkg.file_paths() {
            let bytes = pkg.read_bytes(rel)?;
            let dest = pkg_root.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    WebExtError::HostError(format!("failed to create '{}': {e}", parent.display()))
                })?;
            }
            std::fs::write(&dest, bytes).map_err(|e| {
                WebExtError::HostError(format!("failed to write '{}': {e}", dest.display()))
            })?;
        }
        Ok(())
    }

    /// Loads a previously persisted [`ExtensionPackage`] from `<profile_dir>/packages/<ext_id>/`.
    pub fn load_package(&self, ext_id: &ExtensionId) -> WebExtResult<Option<ExtensionPackage>> {
        let pkg_root = self.package_dir(ext_id);
        if !pkg_root.is_dir() {
            return Ok(None);
        }
        Ok(Some(ExtensionPackage::from_dir(&pkg_root)?))
    }

    /// Deletes a persisted extension package from disk.
    pub fn remove_package(&self, ext_id: &ExtensionId) -> WebExtResult<()> {
        let pkg_root = self.package_dir(ext_id);
        if pkg_root.exists() {
            std::fs::remove_dir_all(&pkg_root).map_err(|e| {
                WebExtError::HostError(format!("failed to remove '{}': {e}", pkg_root.display()))
            })?;
        }
        Ok(())
    }

    /// Saves the current [`ExtensionManager`] snapshot (and any attached non-temporary packages)
    /// atomically to `<profile_dir>/registry.json`.
    pub fn save_manager<H: BrowserHost>(&self, manager: &ExtensionManager<H>) -> WebExtResult<()> {
        for ext in manager.list_extensions() {
            if !ext.temporary {
                if let Some(pkg) = &ext.package {
                    if !self.package_dir(&ext.id).exists() {
                        self.persist_package(&ext.id, pkg)?;
                    }
                }
            }
        }
        let snapshot = manager.export_snapshot();
        let bytes = serde_json::to_vec_pretty(&snapshot)?;
        atomic_write(&self.registry_file(), &bytes)
    }

    /// Restores all persisted extensions, packages, locales, static/dynamic DNR rules,
    /// enabled state, and granted optional permissions into `manager`.
    /// Returns the number of extensions restored.
    pub async fn restore_into<H: BrowserHost>(
        &self,
        manager: &ExtensionManager<H>,
    ) -> WebExtResult<usize> {
        let file = self.registry_file();
        if !file.exists() {
            return Ok(0);
        }
        let raw = std::fs::read(&file).map_err(|e| {
            WebExtError::HostError(format!("failed to read '{}': {e}", file.display()))
        })?;
        let snapshot: RuntimeSnapshot = serde_json::from_slice(&raw).map_err(|e| {
            WebExtError::HostError(format!("corrupt registry '{}': {e}", file.display()))
        })?;
        let count = snapshot.extensions.len();
        let ext_ids: Vec<ExtensionId> = snapshot.extensions.iter().map(|e| e.id.clone()).collect();
        manager.restore_snapshot(snapshot).await?;

        // Re-attach persisted ExtensionPackages (locales, static DNR rulesets, asset bundles)
        for ext_id in ext_ids {
            if let Some(pkg) = self.load_package(&ext_id)? {
                manager.attach_package(&ext_id, Arc::new(pkg))?;
            }
        }
        Ok(count)
    }
}
