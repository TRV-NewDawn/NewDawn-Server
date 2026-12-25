//! The way out of the news by mail (`crate::mailing`): the page of the link in each mail, and the post that mail
//! programs make by themselves (RFC 8058). The key is all it takes. It works while the feature is off too, so that no
//! mail sent before has a dead link.

use std::sync::Arc;

use libretrv_admin::http::{Method, Request, Response};
use tracing::info;

use super::form::Form;
use super::{failed, page};
use crate::server::Shared;

pub(super) async fn stop(shared: &Arc<Shared>, request: &Request) -> Response {
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let key = query.text("key").to_owned();
    let is_key = key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit());
    // A mail scanner opens every link, so opening it changes nothing.
    let done = request.method == Method::Post;
    let of = key.clone();
    let known = if is_key {
        let looked = shared.store.call(move |store| {
            if done {
                store.mailings().stop_by_key(&of)
            } else {
                store.mailings().knows(&of)
            }
        });
        match looked.await {
            Ok(Ok(known)) => known,
            _ => return failed(),
        }
    } else {
        false
    };
    if !known {
        return page::refusal_page(404, "");
    }
    if done {
        info!("a player ended the news by mail with its link");
    }
    page::stop_news_page(&key, done)
}
