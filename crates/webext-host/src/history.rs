use async_trait::async_trait;
use webext_core::api::history::{
    AddHistoryUrlDetails, HistoryDeleteRange, HistoryItem, HistorySearchQuery, VisitItem,
};
use webext_core::WebExtResult;

/// Browser engine interface for `history.*`.
#[async_trait]
pub trait HistoryHost: Send + Sync {
    async fn search(&self, query: HistorySearchQuery) -> WebExtResult<Vec<HistoryItem>>;

    async fn get_visits(&self, url: &str) -> WebExtResult<Vec<VisitItem>>;

    async fn add_url(&self, details: AddHistoryUrlDetails) -> WebExtResult<()>;

    async fn delete_url(&self, url: &str) -> WebExtResult<()>;

    async fn delete_range(&self, range: HistoryDeleteRange) -> WebExtResult<()>;

    async fn delete_all(&self) -> WebExtResult<()>;
}
