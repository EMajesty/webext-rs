use async_trait::async_trait;
use webext_core::api::web_navigation::FrameDetails;
use webext_core::{FrameId, TabId, WebExtResult};

/// Browser engine interface for `webNavigation.*` frame inspection.
#[async_trait(?Send)]
pub trait WebNavigationHost {
    async fn get_frame(&self, tab_id: TabId, frame_id: FrameId) -> WebExtResult<Option<FrameDetails>>;

    async fn get_all_frames(&self, tab_id: TabId) -> WebExtResult<Vec<FrameDetails>>;
}
