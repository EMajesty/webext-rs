use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// WebExtension storage areas (`storage.local`, `storage.sync`, `storage.session`, `storage.managed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageAreaName {
    Local,
    Sync,
    Session,
    Managed,
}

impl StorageAreaName {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Sync => "sync",
            Self::Session => "session",
            Self::Managed => "managed",
        }
    }
}

/// Represents a single key delta emitted on `storage.onChanged`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_value: Option<Value>,
}

/// Key selector passed to `storage.<area>.get(keys)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StorageKeys {
    /// Fetch all stored items (`null` / `undefined`).
    All,
    /// Single key name.
    Single(String),
    /// Multiple key names.
    List(Vec<String>),
    /// Map of key -> default value if missing.
    Defaults(HashMap<String, Value>),
}

/// Quota limits for a storage area.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct StorageQuota {
    pub quota_bytes: usize,
    pub quota_bytes_per_item: Option<usize>,
    pub max_items: Option<usize>,
}

impl StorageAreaName {
    /// Standard WebExtension default quotas per storage area.
    pub fn default_quota(&self, unlimited_storage: bool) -> StorageQuota {
        match self {
            Self::Local => StorageQuota {
                quota_bytes: if unlimited_storage {
                    usize::MAX
                } else {
                    10 * 1024 * 1024
                },
                quota_bytes_per_item: None,
                max_items: None,
            },
            Self::Sync => StorageQuota {
                quota_bytes: 102_400,
                quota_bytes_per_item: Some(8_192),
                max_items: Some(512),
            },
            Self::Session => StorageQuota {
                quota_bytes: 10 * 1024 * 1024,
                quota_bytes_per_item: None,
                max_items: None,
            },
            Self::Managed => StorageQuota {
                quota_bytes: usize::MAX,
                quota_bytes_per_item: None,
                max_items: None,
            },
        }
    }
}
