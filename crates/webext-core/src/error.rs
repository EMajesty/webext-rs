use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Machine-readable error codes returned across the RPC bridge to JavaScript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    InvalidManifest,
    InvalidMatchPattern,
    InvalidArguments,
    PermissionDenied,
    HostPermissionDenied,
    ExtensionNotFound,
    ExtensionDisabled,
    AlreadyInstalled,
    NotFound,
    UnsupportedApi,
    UnsupportedMethod,
    QuotaExceeded,
    ContextNotAllowed,
    HostError,
    Internal,
}

/// Unified error type for all WebExtension core, host, and runtime operations.
#[derive(Debug, Error)]
pub enum WebExtError {
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),

    #[error("invalid match pattern '{pattern}': {reason}")]
    InvalidMatchPattern { pattern: String, reason: String },

    #[error("invalid arguments for '{method}': {reason}")]
    InvalidArguments { method: String, reason: String },

    #[error("missing required API permission '{permission}' for '{method}'")]
    PermissionDenied { permission: String, method: String },

    #[error("missing host permission for URL '{url}'")]
    HostPermissionDenied { url: String },

    #[error("extension not found: {0}")]
    ExtensionNotFound(String),

    #[error("extension is disabled: {0}")]
    ExtensionDisabled(String),

    #[error("extension is already installed: {0}")]
    AlreadyInstalled(String),

    #[error("resource not found: {0}")]
    NotFound(String),

    #[error("browser host does not support API '{api}'")]
    UnsupportedApi { api: String },

    #[error("unknown or unsupported method '{method}'")]
    UnsupportedMethod { method: String },

    #[error("storage quota exceeded in area '{area}': {reason}")]
    QuotaExceeded { area: String, reason: String },

    #[error("method '{method}' is not allowed in execution context '{context}'")]
    ContextNotAllowed { method: String, context: String },

    #[error("browser host error: {0}")]
    HostError(String),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("internal error: {0}")]
    Internal(String),
}

impl WebExtError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::InvalidManifest(_) => ErrorCode::InvalidManifest,
            Self::InvalidMatchPattern { .. } => ErrorCode::InvalidMatchPattern,
            Self::InvalidArguments { .. } => ErrorCode::InvalidArguments,
            Self::PermissionDenied { .. } => ErrorCode::PermissionDenied,
            Self::HostPermissionDenied { .. } => ErrorCode::HostPermissionDenied,
            Self::ExtensionNotFound(_) => ErrorCode::ExtensionNotFound,
            Self::ExtensionDisabled(_) => ErrorCode::ExtensionDisabled,
            Self::AlreadyInstalled(_) => ErrorCode::AlreadyInstalled,
            Self::NotFound(_) => ErrorCode::NotFound,
            Self::UnsupportedApi { .. } => ErrorCode::UnsupportedApi,
            Self::UnsupportedMethod { .. } => ErrorCode::UnsupportedMethod,
            Self::QuotaExceeded { .. } => ErrorCode::QuotaExceeded,
            Self::ContextNotAllowed { .. } => ErrorCode::ContextNotAllowed,
            Self::HostError(_) => ErrorCode::HostError,
            Self::Serialization(_) => ErrorCode::InvalidArguments,
            Self::Internal(_) => ErrorCode::Internal,
        }
    }

    pub fn invalid_args(method: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::InvalidArguments {
            method: method.into(),
            reason: reason.into(),
        }
    }

    pub fn host(msg: impl Into<String>) -> Self {
        Self::HostError(msg.into())
    }
}

pub type WebExtResult<T> = Result<T, WebExtError>;
