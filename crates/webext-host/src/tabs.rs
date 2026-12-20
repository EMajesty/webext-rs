use async_trait::async_trait;
use webext_core::api::tabs::{
    CreateTabProperties, ReloadTabProperties, Tab, TabQueryInfo, UpdateTabProperties,
};
use webext_core::{TabId, WebExtResult};

/// Browser engine interface for the `tabs.*` WebExtension API.
#[async_trait]
pub trait TabsHost: Send + Sync {
    async fn get(&self, tab_id: TabId) -> WebExtResult<Tab>;

    async fn query(&self, query: TabQueryInfo) -> WebExtResult<Vec<Tab>>;

    async fn create(&self, props: CreateTabProperties) -> WebExtResult<Tab>;

    async fn update(&self, tab_id: TabId, props: UpdateTabProperties) -> WebExtResult<Tab>;

    async fn remove(&self, tab_ids: Vec<TabId>) -> WebExtResult<()>;

    async fn reload(&self, tab_id: TabId, props: ReloadTabProperties) -> WebExtResult<()>;

    async fn duplicate(&self, tab_id: TabId) -> WebExtResult<Tab>;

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
