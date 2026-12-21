use async_trait::async_trait;
use webext_core::api::tabs::{
    CaptureVisibleTabOptions, CreateTabProperties, MoveTabProperties, ReloadTabProperties, Tab,
    TabQueryInfo, UpdateTabProperties,
};
use webext_core::{TabId, WebExtError, WebExtResult, WindowId};

/// Browser engine interface for the `tabs.*` WebExtension API.
#[async_trait(?Send)]
pub trait TabsHost {
    async fn get(&self, tab_id: TabId) -> WebExtResult<Tab>;

    async fn query(&self, query: TabQueryInfo) -> WebExtResult<Vec<Tab>>;

    async fn create(&self, props: CreateTabProperties) -> WebExtResult<Tab>;

    async fn update(&self, tab_id: TabId, props: UpdateTabProperties) -> WebExtResult<Tab>;

    async fn remove(&self, tab_ids: Vec<TabId>) -> WebExtResult<()>;

    async fn reload(&self, tab_id: TabId, props: ReloadTabProperties) -> WebExtResult<()>;

    async fn duplicate(&self, tab_id: TabId) -> WebExtResult<Tab>;

    /// Discards (unloads) a tab from memory while preserving its metadata in the tab strip.
    async fn discard(&self, _tab_id: Option<TabId>) -> WebExtResult<Option<Tab>> {
        Err(WebExtError::UnsupportedApi {
            api: "tabs.discard".into(),
        })
    }

    /// Moves one or more tabs to a new index (and optionally another window).
    async fn move_tabs(
        &self,
        _tab_ids: Vec<TabId>,
        _props: MoveTabProperties,
    ) -> WebExtResult<Vec<Tab>> {
        Err(WebExtError::UnsupportedApi {
            api: "tabs.move".into(),
        })
    }

    /// Captures the visible area of the active tab in the specified (or current) window as a data URL.
    async fn capture_visible_tab(
        &self,
        _window_id: Option<WindowId>,
        _options: CaptureVisibleTabOptions,
    ) -> WebExtResult<String> {
        Err(WebExtError::UnsupportedApi {
            api: "tabs.captureVisibleTab".into(),
        })
    }

    async fn get_active_tab(&self) -> WebExtResult<Option<Tab>> {
        let tabs = self
            .query(TabQueryInfo {
                active: Some(true),
                current_window: Some(true),
                ..Default::default()
            })
            .await?;
        Ok(tabs.into_iter().next())
    }
}
