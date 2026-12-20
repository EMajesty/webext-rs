//! Core engine-agnostic WebExtension (MV2 & MV3) specification types, manifest parser,
//! match pattern matcher, permission model, i18n catalog, declarativeNetRequest engine,
//! extension package loader (dir/zip/xpi/crx), and JSON/Value RPC protocol.

pub mod api;
pub mod context;
pub mod error;
pub mod i18n;
pub mod id;
pub mod manifest;
pub mod match_pattern;
pub mod package;
pub mod permissions;
pub mod rpc;

pub use context::{CallerContext, ExecutionContextType};
pub use error::{ErrorCode, WebExtError, WebExtResult};
pub use i18n::{LocaleCatalog, LocaleMessages, MessageEntry, MessagePlaceholder};
pub use id::{
    BookmarkId, ContextId, CookieStoreId, ExtensionId, FrameId, MenuItemId, PortId, RuleId, TabId,
    WindowId,
};
pub use manifest::{
    ActionManifest, BackgroundSpec, ContentScriptManifest, DnrRulesetManifest, ManifestVersion,
    NormalizedManifest, OptionsUiManifest, WebAccessibleResourceRule,
};
pub use match_pattern::{MatchPattern, MatchPatternSet};
pub use package::{guess_mime_type, normalize_rel_path, ExtensionPackage};
pub use permissions::{ApiPermission, PermissionSet, PermissionState};
pub use rpc::{EventPacket, RpcErrorPayload, RpcRequest, RpcResponse, UntrustedRpcCall};
