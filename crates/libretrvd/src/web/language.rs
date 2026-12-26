//! Which language a page and a player's mails are in: what the visitor picked, else the signed-in player's, else what the
//! browser asks for, else the server's.

use std::time::Instant;

use libretrv_admin::Feature;
use libretrv_admin::http::{Method, Request, Response};
use libretrv_store::{AccountId, Store, StoreError};
use tracing::warn;

use super::form::Form;
use super::page::escape;
use super::session::{cookie, set_cookie};
use super::to;
use crate::server::Shared;
use crate::texts::{self, Language, t};

/// Where the picker posts.
pub(super) const PATH: &str = "/language";
const COOKIE: &str = "__Host-trv-language";
const YEAR_S: u32 = 31_536_000;
/// The longest address the picker leads back to.
const BACK_MAX: usize = 1000;

/// What programs read, which stays English.
const FOR_PROGRAMS: [&str; 4] = ["/api/v1", "/auth/", "/launcher", "/oauth/token"];

/// The languages of a mail, for who knows the account only in the store.
#[derive(Clone)]
pub(crate) struct Speaks {
    offered: Vec<Language>,
    /// The page's language now, else the server's.
    here: Language,
}

impl Speaks {
    /// The language of `account`.
    pub(crate) fn to(&self, store: &mut Store, account: AccountId) -> Result<Language, StoreError> {
        let theirs = store.auth().language(account)?;
        Ok(self.known(theirs.as_deref()).unwrap_or(self.here))
    }

    fn known(&self, tag: Option<&str>) -> Option<Language> {
        let language = Language::of(tag?)?;
        self.offered.contains(&language).then_some(language)
    }
}

impl Shared {
    /// The language of what is for nobody in particular.
    pub(crate) fn own_language(&self) -> Language {
        match self.feature_on(Feature::Languages) {
            true => self.site.language,
            false => Language::English,
        }
    }

    fn offered(&self) -> Vec<Language> {
        if !self.feature_on(Feature::Languages) {
            return vec![Language::English];
        }
        let all = Language::ALL.into_iter();
        all.filter(|one| self.site.offers(*one)).collect()
    }

    /// Who speaks what, taken where the page is made.
    pub(crate) fn speaks(&self) -> Speaks {
        Speaks {
            offered: self.offered(),
            here: texts::set().unwrap_or_else(|| self.own_language()),
        }
    }

    /// The language of the mails to `account`.
    pub(crate) async fn language_of(&self, account: AccountId) -> Language {
        let speaks = self.speaks();
        let here = speaks.here;
        if !self.feature_on(Feature::Languages) {
            return here;
        }
        let read = self.store.call(move |store| speaks.to(store, account));
        match read.await {
            Ok(Ok(language)) => language,
            Ok(Err(error)) => {
                warn!(%account, %error, "a player's language was not read");
                here
            }
            Err(_) => here,
        }
    }
}

fn picked(speaks: &Speaks, request: &Request) -> Option<Language> {
    speaks.known(cookie(request, COOKIE))
}

/// The language that `request` is answered in.
pub(super) async fn of(shared: &Shared, request: &Request) -> Language {
    let programs = |path: &&str| request.path.starts_with(*path);
    if !shared.feature_on(Feature::Languages) || FOR_PROGRAMS.iter().any(programs) {
        return Language::English;
    }
    let mut speaks = shared.speaks();
    if let Some(language) = picked(&speaks, request) {
        return language;
    }
    let asked = request.header("accept-language");
    if let Some(language) = asked.and_then(|asked| Language::accepted(asked, &speaks.offered)) {
        speaks.here = language;
    }
    let here = speaks.here;
    let Some(session) = shared.web_sessions.of(request, Instant::now()) else {
        return here;
    };
    let read = shared
        .store
        .call(move |store| speaks.to(store, session.account));
    match read.await {
        Ok(Ok(language)) => language,
        _ => here,
    }
}

/// Keeps the page's language for `account`, unless it has one.
pub(super) async fn keep(shared: &Shared, account: AccountId) {
    set(shared, account, texts::language(), false).await;
}

async fn set(shared: &Shared, account: AccountId, language: Language, picked: bool) {
    if !shared.feature_on(Feature::Languages) {
        return;
    }
    let kept = shared.store.call(move |store| {
        let mut auth = store.auth();
        auth.set_language(account, language.tag(), picked)
    });
    if let Ok(Err(error)) = kept.await {
        warn!(%account, %error, "a player's language was not kept");
    }
}

/// `POST /language`: keeps the visitor's pick, for the account too when one is signed in.
pub(super) async fn pick(shared: &Shared, request: &Request) -> Response {
    let form = Form::parse(&request.body);
    let answer = to(back(form.text("back")));
    let speaks = shared.speaks();
    let Some(language) = speaks.known(Some(form.text("language"))) else {
        return answer;
    };
    if let Some(session) = shared.web_sessions.of(request, Instant::now()) {
        set(shared, session.account, language, true).await;
    }
    let cookie = set_cookie(COOKIE, language.tag());
    answer.with_header("Set-Cookie", format!("{cookie}; Max-Age={YEAR_S}"))
}

/// `typed` when it is an address of this site, else the front page.
fn back(typed: &str) -> &str {
    let ours = typed.starts_with('/')
        && !typed.starts_with("//")
        && typed.len() <= BACK_MAX
        && typed.bytes().all(|b| b.is_ascii_graphic() && b != b'\\');
    if ours { typed } else { "/" }
}

/// The picker at the foot of the page that answers `request`; empty while there is nothing to pick.
pub(super) fn form(shared: &Shared, request: &Request) -> String {
    let offered = shared.offered();
    if offered.len() < 2 || request.method != Method::Get {
        return String::new();
    }
    let now = texts::language();
    let options: String = offered
        .iter()
        .map(|one| {
            let on = if *one == now { " selected" } else { "" };
            let (tag, name) = (one.tag(), one.name());
            format!("<option value=\"{tag}\" lang=\"{tag}\"{on}>{name}</option>")
        })
        .collect();
    let query = request.query.as_deref().map(|query| format!("?{query}"));
    let address = format!("{}{}", request.path, query.unwrap_or_default());
    format!(
        "<form class=\"look\" method=\"post\" action=\"{PATH}\"><input type=\"hidden\" name=\"back\" value=\"{}\">\
<label for=\"language\">{}</label><select id=\"language\" name=\"language\">{options}</select>\
<button>{}</button></form>",
        escape(back(&address)),
        t!("look.language"),
        t!("look.use")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_leads_back_to_this_site_only() {
        for ours in ["/", "/news?page=2", "/players/Zq%3C"] {
            assert_eq!(back(ours), ours);
        }
        let long = format!("/{}", "a".repeat(BACK_MAX));
        for other in [
            "",
            "news",
            "//example.org",
            "/\\example.org",
            "/a\r\nb",
            "https://example.org",
            &long,
        ] {
            assert_eq!(back(other), "/", "{other}");
        }
    }
}
