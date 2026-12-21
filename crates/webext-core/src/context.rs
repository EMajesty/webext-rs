use crate::id::{ContextId, ExtensionId, FrameId, TabId, WindowId};
use serde::{Deserialize, Serialize};

/// Type of JS execution realm making an API call or receiving events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionContextType {
    /// Background service worker (MV3) or background page (MV2).
    Background,
    /// Action / browserAction popup view.
    Popup,
    /// Extension options page.
    Options,
    /// Content script injected into a web page (restricted API surface!).
    ContentScript,
    /// Full extension page opened in a browser tab.
    Tab,
    /// DevTools extension page.
    DevTools,
    /// Side panel / sidebar view.
    SidePanel,
    /// Offscreen document (MV3).
    Offscreen,
}

impl ExecutionContextType {
    /// Returns true if this context is a privileged extension origin context (not a content script).
    pub fn is_privileged(&self) -> bool {
        !matches!(self, Self::ContentScript)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Popup => "popup",
            Self::Options => "options",
            Self::ContentScript => "content_script",
            Self::Tab => "tab",
            Self::DevTools => "devtools",
            Self::SidePanel => "side_panel",
            Self::Offscreen => "offscreen",
        }
    }
}

/// Identifies the caller context of every incoming WebExtension RPC invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallerContext {
    pub extension_id: ExtensionId,
    pub context_id: ContextId,
    pub context_type: ExecutionContextType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<TabId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<WindowId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<FrameId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub incognito: bool,
}

impl CallerContext {
    pub fn background(extension_id: impl Into<ExtensionId>) -> Self {
        let ext = extension_id.into();
        let ctx_id = ContextId::new(format!("{}:background", ext.as_str()));
        Self {
            extension_id: ext,
            context_id: ctx_id,
            context_type: ExecutionContextType::Background,
            tab_id: None,
            window_id: None,
            frame_id: None,
            url: None,
            incognito: false,
        }
    }

    pub fn content_script(
        extension_id: impl Into<ExtensionId>,
        tab_id: TabId,
        frame_id: FrameId,
        url: impl Into<String>,
    ) -> Self {
        let ext = extension_id.into();
        let ctx_id = ContextId::new(format!(
            "{}:cs:{}:{}",
            ext.as_str(),
            tab_id.0,
            frame_id.0
        ));
        Self {
            extension_id: ext,
            context_id: ctx_id,
            context_type: ExecutionContextType::ContentScript,
            tab_id: Some(tab_id),
            window_id: None,
            frame_id: Some(frame_id),
            url: Some(url.into()),
            incognito: false,
        }
    }

    pub fn popup(extension_id: impl Into<ExtensionId>, window_id: Option<WindowId>) -> Self {
        let ext = extension_id.into();
        let ctx_id = ContextId::new(format!("{}:popup", ext.as_str()));
        Self {
            extension_id: ext,
            context_id: ctx_id,
            context_type: ExecutionContextType::Popup,
            tab_id: None,
            window_id,
            frame_id: None,
            url: None,
            incognito: false,
        }
    }

    pub fn extension_page(
        extension_id: impl Into<ExtensionId>,
        url: impl Into<String>,
    ) -> Self {
        let ext = extension_id.into();
        let url_str = url.into();
        let ctx_id = ContextId::new(format!("{}:page:{}", ext.as_str(), url_str));
        Self {
            extension_id: ext,
            context_id: ctx_id,
            context_type: ExecutionContextType::Tab,
            tab_id: None,
            window_id: None,
            frame_id: Some(FrameId::TOP_LEVEL),
            url: Some(url_str),
            incognito: false,
        }
    }
}
