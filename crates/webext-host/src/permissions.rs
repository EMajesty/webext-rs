use async_trait::async_trait;
use webext_core::{ExtensionId, PermissionSet, WebExtResult};

/// Browser engine UI/policy interface for confirming optional permission requests (`permissions.request`).
#[async_trait]
pub trait PermissionsHost: Send + Sync {
    /// Prompts the user (or consults policy) to grant the requested optional permissions.
    /// Returns `Ok(true)` if approved, `Ok(false)` if denied by the user.
    async fn prompt_optional_permissions(
        &self,
        extension_id: &ExtensionId,
        extension_name: &str,
        requested: &PermissionSet,
    ) -> WebExtResult<bool>;
}
