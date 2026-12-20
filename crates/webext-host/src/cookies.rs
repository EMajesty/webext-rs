use async_trait::async_trait;
use webext_core::api::cookies::{Cookie, CookieDetails, CookieFilter, SetCookieDetails};
use webext_core::{CookieStoreId, WebExtResult};

/// Browser engine interface for `cookies.*`.
#[async_trait]
pub trait CookiesHost: Send + Sync {
    async fn get(&self, details: CookieDetails) -> WebExtResult<Option<Cookie>>;

    async fn get_all(&self, filter: CookieFilter) -> WebExtResult<Vec<Cookie>>;

    async fn set(&self, details: SetCookieDetails) -> WebExtResult<Cookie>;

    async fn remove(&self, details: CookieDetails) -> WebExtResult<Option<CookieDetails>>;

    async fn get_all_cookie_stores(&self) -> WebExtResult<Vec<CookieStoreId>> {
        Ok(vec![CookieStoreId::default()])
    }
}
