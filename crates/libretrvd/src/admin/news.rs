//! The admin methods of the website's news (`crate::web::open`).

use std::sync::Arc;

use libretrv_admin::results::{NewsPost, NewsPosts};
use libretrv_admin::{
    AdminError, NewsDeleteParams, NewsKind, NewsSaveParams, Timestamp, to_result,
};
use libretrv_store::{Actor, Store};
use serde_json::Value;

use super::Backend;

/// The posts the store keeps, the newest first.
pub(crate) fn load(store: &mut Store) -> libretrv_store::Result<Vec<NewsPost>> {
    let at = |ms: i64| Timestamp::from_unix_seconds(ms.div_euclid(1000));
    let posts = store.news().all()?.into_iter().filter_map(|post| {
        Some(NewsPost {
            number: post.id,
            kind: match post.kind {
                libretrv_store::NewsKind::News => NewsKind::News,
                libretrv_store::NewsKind::PatchNotes => NewsKind::PatchNotes,
            },
            title: post.title,
            text: post.text,
            posted_at: at(post.posted_at)?,
            changed_at: post.changed_at.and_then(at),
        })
    });
    Ok(posts.collect())
}

impl Backend {
    /// `news.list`.
    pub(super) fn news(&self) -> Result<Value, AdminError> {
        to_result(&NewsPosts {
            posts: self.shared.moderation.site().news.to_vec(),
        })
    }

    /// `news.save`.
    pub(super) async fn save_news(
        &self,
        actor: Actor,
        params: NewsSaveParams,
    ) -> Result<Value, AdminError> {
        self.change_news(move |store| {
            let kind = match params.kind {
                NewsKind::News => libretrv_store::NewsKind::News,
                NewsKind::PatchNotes => libretrv_store::NewsKind::PatchNotes,
            };
            let (title, text) = (params.title.as_str(), params.text.as_str());
            store.news().save(actor, params.number, kind, title, text)
        })
        .await
    }

    /// `news.delete`.
    pub(super) async fn delete_news(
        &self,
        actor: Actor,
        params: NewsDeleteParams,
    ) -> Result<Value, AdminError> {
        self.change_news(move |store| store.news().delete(actor, params.number))
            .await
    }

    async fn change_news(
        &self,
        change: impl FnOnce(&mut Store) -> libretrv_store::Result<bool> + Send + 'static,
    ) -> Result<Value, AdminError> {
        let read = self.store(move |store| {
            let found = change(store)?;
            Ok(found.then(|| load(store)).transpose()?)
        });
        let posts = read.await?;
        let posts = posts.ok_or_else(|| AdminError::not_found("no post has that number"))?;
        self.shared
            .moderation
            .set_site(|site| site.news = Arc::new(posts));
        self.news()
    }
}
