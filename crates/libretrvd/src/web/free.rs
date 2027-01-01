//! Whether a name typed on the sign-up form is free, asked by the page's script as it is typed.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::http::Response;
use libretrv_store::auth::{AuthRefusal, LOGIN_NAME_MAX, is_login_name};
use libretrv_store::{CHOSEN_NAME_LEN, NameRefusal, Store, StoreError};
use serde::Serialize;
use time::OffsetDateTime;
use tokio::time::Instant;

use super::form::Form;
use super::{Web, join, name_refused, refused_for};
use crate::auth::inappropriate;
use crate::identity::SignUpError;
use crate::server::Shared;

/// Names an address may ask about in a minute.
pub(super) const ASKED_PER_MINUTE: usize = 40;

/// Names offered in place of a taken one, at most.
const OFFERED: usize = 3;

/// What is put before and after a taken name for another.
const AROUND: [(&str, &str); 8] = [
    ("", "_"),
    ("The", ""),
    ("", "7"),
    ("Its", ""),
    ("", "42"),
    ("", "_TRV"),
    ("", "88"),
    ("Real", ""),
];

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Player,
    Login,
}

#[derive(Default, Serialize)]
pub(super) struct Answer {
    /// Why the name cannot be had; none when it is free.
    pub(super) why: Option<String>,
    /// Free names like it.
    pub(super) others: Vec<String>,
}

impl Kind {
    /// Why `name` can be nobody's.
    pub(super) fn refuses(self, name: &str) -> Option<String> {
        match self {
            Self::Player => NameRefusal::of_form(name)
                .or_else(|| inappropriate(name))
                .map(|why| name_refused(why).to_owned()),
            Self::Login => {
                (!is_login_name(name)).then(|| refused_for(&SignUpError::Name).to_owned())
            }
        }
    }

    fn is_taken(self, store: &mut Store, name: &str) -> Result<bool, StoreError> {
        match self {
            Self::Player => store.accounts().is_name_taken(name),
            Self::Login => Ok(store.auth().login(name)?.is_some()),
        }
    }

    fn taken(self) -> String {
        match self {
            Self::Player => name_refused(NameRefusal::Taken).to_owned(),
            Self::Login => refused_for(&SignUpError::Refused(AuthRefusal::NameTaken)).to_owned(),
        }
    }

    fn longest(self) -> usize {
        match self {
            Self::Player => *CHOSEN_NAME_LEN.end(),
            Self::Login => LOGIN_NAME_MAX,
        }
    }

    /// Names like the taken `name`, which is ASCII, cut where they would be too long.
    fn like(self, name: &str) -> impl Iterator<Item = String> {
        AROUND.iter().filter_map(move |(before, after)| {
            let room = self.longest() - before.len() - after.len();
            let kept = &name[..name.len().min(room)];
            let other = format!("{before}{kept}{after}");
            self.refuses(&other).is_none().then_some(other)
        })
    }

    fn look_up(self, store: &mut Store, name: &str, taken: String) -> Result<Answer, StoreError> {
        store.auth().purge_provisional(OffsetDateTime::now_utc())?;
        if !self.is_taken(store, name)? {
            return Ok(Answer::default());
        }
        let mut others = Vec::new();
        for other in self.like(name) {
            if others.len() < OFFERED && !self.is_taken(store, &other)? {
                others.push(other);
            }
        }
        Ok(Answer {
            why: Some(taken),
            others,
        })
    }
}

/// `POST /join/free`: about the `name` or the `login` typed.
pub(super) async fn ask(shared: &Arc<Shared>, web: &Web, client: IpAddr, form: &Form) -> Response {
    if !join::is_open_to_new(shared, shared.sign_up_rules()) {
        return Response::text(403, "sign-ups are closed");
    }
    let (kind, typed) = match (form.get("name"), form.get("login")) {
        (Some(name), None) => (Kind::Player, name),
        (None, Some(login)) => (Kind::Login, login),
        _ => return Response::text(400, "one name at a time"),
    };
    let answer = match about(shared, web, client, kind, typed).await {
        Ok(answer) => serde_json::to_string(&answer),
        Err((status, why)) => return Response::text(status, why),
    };
    match answer {
        Ok(body) => Response::new(200, "application/json", body),
        Err(_) => Response::text(503, "the server failed"),
    }
}

/// Whether the name `typed` is free, unless `client` asked about too many; else the refusal's
/// status and why.
pub(super) async fn about(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    kind: Kind,
    typed: &str,
) -> Result<Answer, (u16, &'static str)> {
    let now = Instant::now();
    if web.asked.full(client, now) {
        return Err((429, "too many names asked about; try again in a minute"));
    }
    web.asked.note(client, now);
    let name = typed.trim().to_owned();
    if let Some(why) = kind.refuses(&name) {
        return Ok(Answer {
            why: Some(why),
            others: Vec::new(),
        });
    }
    let taken = kind.taken();
    let look = move |store: &mut Store| kind.look_up(store, &name, taken);
    match shared.store.call(look).await {
        Ok(Ok(answer)) => Ok(answer),
        _ => Err((503, "the server failed")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn others_fit_and_are_allowed() {
        for (kind, longest) in [(Kind::Player, 19), (Kind::Login, 24)] {
            for name in ["Hero", &"x".repeat(longest)] {
                let others: Vec<String> = kind.like(name).collect();
                assert!(others.len() >= OFFERED, "{others:?}");
                for other in others {
                    assert!(other.len() <= longest && other != name, "{other}");
                    assert_eq!(kind.refuses(&other), None);
                }
            }
        }
    }
}
