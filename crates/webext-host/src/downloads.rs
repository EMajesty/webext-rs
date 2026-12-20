use async_trait::async_trait;
use webext_core::api::downloads::{DownloadItem, DownloadOptions, DownloadQuery};
use webext_core::WebExtResult;

/// Browser engine interface for `downloads.*`.
#[async_trait]
pub trait DownloadsHost: Send + Sync {
    async fn download(&self, options: DownloadOptions) -> WebExtResult<i64>;

    async fn search(&self, query: DownloadQuery) -> WebExtResult<Vec<DownloadItem>>;

    async fn pause(&self, download_id: i64) -> WebExtResult<()>;

    async fn resume(&self, download_id: i64) -> WebExtResult<()>;

    async fn cancel(&self, download_id: i64) -> WebExtResult<()>;

    async fn erase(&self, query: DownloadQuery) -> WebExtResult<Vec<i64>>;

    async fn open(&self, download_id: i64) -> WebExtResult<()>;

    async fn show(&self, download_id: i64) -> WebExtResult<()>;
}
