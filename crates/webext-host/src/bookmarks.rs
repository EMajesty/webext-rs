use async_trait::async_trait;
use webext_core::api::bookmarks::{
    BookmarkSearchQuery, BookmarkTreeNode, CreateBookmarkDetails, MoveBookmarkDestination,
    UpdateBookmarkDetails,
};
use webext_core::{BookmarkId, WebExtResult};

/// Browser engine interface for `bookmarks.*`.
#[async_trait]
pub trait BookmarksHost: Send + Sync {
    async fn get(&self, ids: Vec<BookmarkId>) -> WebExtResult<Vec<BookmarkTreeNode>>;

    async fn get_children(&self, id: &BookmarkId) -> WebExtResult<Vec<BookmarkTreeNode>>;

    async fn get_tree(&self) -> WebExtResult<Vec<BookmarkTreeNode>>;

    async fn get_sub_tree(&self, id: &BookmarkId) -> WebExtResult<Vec<BookmarkTreeNode>>;

    async fn search(&self, query: BookmarkSearchQuery) -> WebExtResult<Vec<BookmarkTreeNode>>;

    async fn create(&self, details: CreateBookmarkDetails) -> WebExtResult<BookmarkTreeNode>;

    async fn update(
        &self,
        id: &BookmarkId,
        changes: UpdateBookmarkDetails,
    ) -> WebExtResult<BookmarkTreeNode>;

    async fn move_bookmark(
        &self,
        id: &BookmarkId,
        destination: MoveBookmarkDestination,
    ) -> WebExtResult<BookmarkTreeNode>;

    async fn remove(&self, id: &BookmarkId) -> WebExtResult<()>;

    async fn remove_tree(&self, id: &BookmarkId) -> WebExtResult<()>;
}
