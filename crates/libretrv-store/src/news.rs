//! The news and patch notes an admin writes for the website and the launcher.

use rusqlite::params;

use crate::Store;
use crate::audit::{self, Actor};
use crate::error::{Result, StoreError};
use crate::ts;

/// Most posts kept.
pub const NEWS_MAX: i64 = 500;

text_enum! {
    /// What a post is about.
    pub enum NewsKind("kind of post") {
        News => "news",
        PatchNotes => "patch_notes",
    }
}

/// A post as an admin wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewsPost {
    pub id: i64,
    pub kind: NewsKind,
    pub title: String,
    pub text: String,
    /// Unix ms.
    pub posted_at: i64,
    pub changed_at: Option<i64>,
}

/// The posts; obtained from [`Store::news`].
pub struct News<'s> {
    pub(crate) store: &'s mut Store,
}

impl News<'_> {
    /// Every post, the newest first.
    pub fn all(&self) -> Result<Vec<NewsPost>> {
        let sql = "SELECT id, kind, title, text, posted_at, changed_at FROM news ORDER BY id DESC";
        let mut statement = self.store.conn.prepare_cached(sql)?;
        let posts = statement.query_map([], |row| {
            Ok(NewsPost {
                id: row.get(0)?,
                kind: row.get(1)?,
                title: row.get(2)?,
                text: row.get(3)?,
                posted_at: row.get(4)?,
                changed_at: row.get(5)?,
            })
        })?;
        Ok(posts.collect::<rusqlite::Result<_>>()?)
    }

    /// Posts `title` and `text`, or changes the post numbered `id`; whether there was one to change.
    pub fn save(
        &mut self,
        actor: Actor,
        id: Option<i64>,
        kind: NewsKind,
        title: &str,
        text: &str,
    ) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let now = i64::try_from(ts::now().unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX);
        let note = match id {
            Some(id) => {
                let sql = "UPDATE news SET kind = ?2, title = ?3, text = ?4, changed_at = ?5 WHERE id = ?1";
                if tx.execute(sql, params![id, kind, title, text, now])? == 0 {
                    return Ok(false);
                }
                format!("changed {title}")
            }
            None => {
                let kept: i64 = tx.query_row("SELECT count(*) FROM news", [], |row| row.get(0))?;
                if kept >= NEWS_MAX {
                    let full = format!("there are {NEWS_MAX} posts already; delete an old one");
                    return Err(StoreError::InvalidInput(full));
                }
                let sql = "INSERT INTO news (kind, title, text, posted_at) VALUES (?1, ?2, ?3, ?4)";
                tx.execute(sql, params![kind, title, text, now])?;
                format!("posted {title}")
            }
        };
        audit::note(&tx, actor, "news.save", "server", &note)?;
        tx.commit()?;
        Ok(true)
    }

    /// Deletes the post numbered `id`; whether there was one.
    pub fn delete(&mut self, actor: Actor, id: i64) -> Result<bool> {
        let tx = self.store.conn.transaction()?;
        let mut deleted = tx.prepare("DELETE FROM news WHERE id = ?1 RETURNING title")?;
        let title: Option<String> = deleted
            .query_map([id], |row| row.get(0))?
            .next()
            .transpose()?;
        drop(deleted);
        let Some(title) = title else {
            return Ok(false);
        };
        audit::note(
            &tx,
            actor,
            "news.delete",
            "server",
            &format!("deleted {title}"),
        )?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posts_are_written_changed_and_deleted() {
        let mut store = Store::open_in_memory().unwrap();
        let mut news = store.news();
        let system = Actor::server();
        let kind = NewsKind::News;
        assert!(news.save(system, None, kind, "Zq one", "a").unwrap());
        assert!(news.save(system, None, kind, "Zq two", "b").unwrap());
        let patch = NewsKind::PatchNotes;
        assert!(news.save(system, Some(1), patch, "Zq 1", "c").unwrap());
        assert!(!news.save(system, Some(9), kind, "x", "y").unwrap());
        let posts = news.all().unwrap();
        let titles: Vec<_> = posts.iter().map(|post| post.title.as_str()).collect();
        assert_eq!(titles, ["Zq two", "Zq 1"]);
        assert_eq!((posts[1].kind, posts[1].text.as_str()), (patch, "c"));
        assert!(posts[1].changed_at.is_some() && posts[0].changed_at.is_none());
        assert!(news.delete(system, 2).unwrap() && !news.delete(system, 2).unwrap());
        news.save(system, None, kind, "Zq three", "d").unwrap();
        assert_eq!(news.all().unwrap()[0].id, 3, "a number is not used again");
    }
}
