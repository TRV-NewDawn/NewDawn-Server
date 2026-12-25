//! Passkeys (WebAuthn) on the web page: a fingerprint, a face, a screen lock or a security key signs a player in. The
//! device proves that its user was there, so no 2FA code is asked for.
//!
//! What a ceremony asked is held here alone, for a few minutes and one answer.

use std::collections::HashMap;
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use libretrv_admin::Feature;
use libretrv_admin::http::{Request, Response};
use libretrv_store::StoreError;
use libretrv_store::auth::{Login, digest};
use libretrv_store::passkeys::{NewPasskey, PASSKEY_NAME_MAX, PASSKEYS_MAX, PasskeyAdded};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::{debug, info, warn};
use webauthn_rs::prelude::{
    DiscoverableAuthentication, DiscoverableKey, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};

use super::account::{Done, TURNED_OFF, Visitor, enter, prove, visitor};
use super::form::Form;
use super::page::{self, FormName, Notice, Refusal, whole};
use super::session::{cookie, new_token, set_cookie, unset_cookie};
use super::{Web, failed, refusal, to};
use crate::net::lock;
use crate::post::News;
use crate::server::Shared;
use crate::token::fill_random;

/// The cookie of a browser that was asked for a passkey.
const COOKIE: &str = "__Host-trv-passkey";

/// How long an answer may take.
const LASTS: Duration = Duration::from_secs(5 * 60);

/// Most ceremonies held of each kind; past it the oldest ends.
const MOST: usize = 1024;

const NOT_KNOWN: &str = "That passkey did not sign you in. Use your password, or try again.";

/// What waits for one answer, by who may give it.
struct Waiting<K, T>(Mutex<HashMap<K, (Instant, T)>>);

impl<K: Hash + Eq + Copy, T> Waiting<K, T> {
    fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }

    fn put(&self, key: K, what: T, now: Instant) {
        let mut held = lock(&self.0);
        held.retain(|_, (since, _)| now.duration_since(*since) < LASTS);
        if held.len() >= MOST
            && let Some(oldest) = (held.iter().min_by_key(|(_, held)| held.0)).map(|(key, _)| *key)
        {
            held.remove(&oldest);
        }
        held.insert(key, (now, what));
    }

    fn take(&self, key: &K, now: Instant) -> Option<T> {
        let (since, what) = lock(&self.0).remove(key)?;
        (now.duration_since(since) < LASTS).then_some(what)
    }
}

/// A passkey that is being added.
struct Adding {
    login: Login,
    name: String,
    /// What the browser is asked.
    ask: String,
    state: PasskeyRegistration,
}

/// The ceremonies under way.
pub(super) struct Passkeys {
    /// By the key of the player's sign-in.
    adding: Waiting<[u8; 32], Adding>,
    /// By the digest of the browser's cookie, with the query that its consent page waits with.
    entering: Waiting<[u8; 32], (DiscoverableAuthentication, Option<String>)>,
}

impl Passkeys {
    pub(super) fn new() -> Self {
        Self {
            adding: Waiting::new(),
            entering: Waiting::new(),
        }
    }
}

/// The checks of this site's passkeys, which belong to the host of `auth.public_url`.
fn checks(shared: &Shared) -> Option<Webauthn> {
    let auth = &shared.auth;
    let origin = Url::parse(auth.public_url.as_deref()?).ok()?;
    let made = WebauthnBuilder::new(origin.host_str()?, &origin)
        .and_then(|builder| builder.rp_name(&auth.name).build());
    made.inspect_err(|error| warn!(%error, "auth.public_url takes no passkeys"))
        .ok()
}

/// The words a browser's `navigator.credentials` takes, of what the library `asks`.
fn asked(asks: &impl serde::Serialize) -> Option<Value> {
    serde_json::to_value(asks).ok()?.get("publicKey").cloned()
}

/// `POST /passkeys`: the right password begins to add a passkey.
pub(super) async fn begin(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let refuse = |status, field, why: &str| Err(refusal(status, FormName::Passkey, field, why));
    let name = form.text("name").trim();
    let name = match name {
        "" => visitor.session.signed_in().name,
        name => name.to_owned(),
    };
    if name.chars().count() > PASSKEY_NAME_MAX || name.chars().any(char::is_control) {
        let why = format!("Use a name of at most {PASSKEY_NAME_MAX} characters.");
        return refuse(400, Some("name"), &why);
    }
    let typed = form.text("password");
    let login = prove(shared, web, client, visitor, FormName::Passkey, typed).await?;
    let mut fresh = [0u8; 16];
    let (Some(checks), Ok(())) = (checks(shared), fill_random(&mut fresh)) else {
        return Ok(Done::Failed);
    };
    let account = login.account;
    let read = shared
        .store
        .call(move |store| {
            let mut auth = store.auth();
            let handle = auth.passkey_handle(account, &fresh)?;
            let held = auth.passkeys_of(account)?;
            let called = store.accounts().get(account)?;
            Ok::<_, StoreError>((
                handle,
                held,
                called.and_then(|account| account.display_name),
            ))
        })
        .await;
    let Ok(Ok((handle, held, called))) = read else {
        return Ok(Done::Failed);
    };
    if held.len() >= PASSKEYS_MAX as usize {
        let why = format!("You have {PASSKEYS_MAX} passkeys already; remove one first.");
        return refuse(409, None, &why);
    }
    let known = held.into_iter().map(|key| key.credential_id);
    let begun = checks.start_passkey_registration(
        Uuid::from_bytes(handle),
        &login.login_name,
        called.as_deref().unwrap_or(&login.login_name),
        Some(known.collect()),
    );
    let (asks, state) = match begun {
        Ok(begun) => begun,
        Err(error) => {
            warn!(%account, %error, "account page: a passkey could not be begun");
            return Ok(Done::Failed);
        }
    };
    let Some(mut ask) = asked(&asks) else {
        return Ok(Done::Failed);
    };
    // The sign-in asks for no name, so the device has to keep whose passkey it is.
    ask["authenticatorSelection"]["residentKey"] = "required".into();
    ask["authenticatorSelection"]["requireResidentKey"] = true.into();
    let adding = Adding {
        login,
        name,
        ask: ask.to_string(),
        state,
    };
    let key = visitor.session.key();
    (web.passkeys.adding).put(key, adding, Instant::now());
    Ok(Done::PasskeyBegun)
}

/// `GET /passkeys/new`: asks the browser to make the passkey that [`begin`] began.
pub(super) async fn new_page(shared: &Shared, web: &Web, request: &Request) -> Response {
    let visitor = match visitor(shared, request).await {
        Ok(Some(visitor)) => visitor,
        Ok(None) => return to("/signin"),
        Err(answer) => return answer,
    };
    let ask = {
        let held = lock(&web.passkeys.adding.0);
        held.get(&visitor.session.key())
            .map(|(_, adding)| adding.ask.clone())
    };
    match ask {
        Some(ask) => page::new_passkey_page(&ask, &visitor.session.csrf()),
        None => to("/#passkeys"),
    }
}

/// `POST /passkeys/new`: takes the passkey that the browser made.
pub(super) async fn add(
    shared: &Arc<Shared>,
    web: &Web,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let refuse = |why: &str| Err(refusal(400, FormName::Passkey, None, why));
    let account = visitor.login.account;
    let taken = (web.passkeys.adding).take(&visitor.session.key(), Instant::now());
    let Some(adding) = taken.filter(|adding| adding.login.account == account) else {
        return refuse("That took too long; start again.");
    };
    let answer = serde_json::from_str::<RegisterPublicKeyCredential>(form.text("answer"));
    let (Ok(answer), Some(checks)) = (answer, checks(shared)) else {
        return refuse("Your browser made no passkey; start again.");
    };
    let made = match checks.finish_passkey_registration(&answer, &adding.state) {
        Ok(made) => made,
        Err(error) => {
            info!(%account, %error, "account page: a passkey refused");
            return refuse("Your browser made no passkey that this site can use; start again.");
        }
    };
    let Ok(credential) = serde_json::to_string(&made) else {
        return Ok(Done::Failed);
    };
    let new = NewPasskey {
        credential_id: made.cred_id().as_slice().to_vec(),
        credential,
        name: adding.name,
    };
    let added = shared
        .store
        .call(move |store| {
            let now = OffsetDateTime::now_utc();
            store.auth().add_passkey(&adding.login, &new, now)
        })
        .await;
    match added {
        Ok(Ok(PasskeyAdded::Added)) => {
            info!(%account, "account page: a passkey added");
            shared.tell(account, News::PasskeyAdded, None).await;
            Ok(Done::Said("passkey"))
        }
        Ok(Ok(PasskeyAdded::Known)) => refuse("That passkey is in use already."),
        Ok(Ok(PasskeyAdded::Full)) => refuse("You have too many passkeys; remove one first."),
        Ok(Ok(PasskeyAdded::Changed)) => refuse("Your password changed; start again."),
        _ => Ok(Done::Failed),
    }
}

/// `POST /passkeys/remove`.
pub(super) async fn remove(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let typed = form.text("password");
    let login = prove(shared, web, client, visitor, FormName::PasskeyOff, typed).await?;
    let (account, id) = (login.account, form.text("passkey").parse().unwrap_or(0));
    let removed = shared
        .store
        .call(move |store| store.auth().remove_passkey(account, id))
        .await;
    match removed {
        Ok(Ok(true)) => {
            info!(%account, "account page: a passkey removed");
            Ok(Done::Said("passkey-off"))
        }
        Ok(Ok(false)) => {
            let why = "That passkey is gone already.";
            Err(refusal(404, FormName::PasskeyOff, None, why))
        }
        _ => Ok(Done::Failed),
    }
}

/// `GET /signin/passkey`: asks the browser for a passkey of this site.
pub(super) fn ask(shared: &Shared, web: &Web, client: IpAddr, request: &Request) -> Response {
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let next = query
        .get("next")
        .filter(|next| super::account::is_query(next));
    let now = Instant::now();
    if !web.pages.take(client, web.pages.max(), now).passed {
        return Response::text(429, "too many requests; wait a minute");
    }
    ask_again(shared, web, next, &Notice::None)
}

fn ask_again(shared: &Shared, web: &Web, next: Option<&str>, notice: &Notice) -> Response {
    let begun = checks(shared).and_then(|checks| checks.start_discoverable_authentication().ok());
    let Some((asks, state)) = begun else {
        return failed();
    };
    let (Some(ask), Ok(token)) = (asked(&asks), new_token()) else {
        return failed();
    };
    let held = (state, next.map(str::to_owned));
    (web.passkeys.entering).put(digest(&token), held, Instant::now());
    page::passkey_page(&ask.to_string(), notice)
        .with_header("Set-Cookie", set_cookie(COOKIE, &token))
}

/// `POST /signin/passkey`: a passkey signs the browser in, as its password and 2FA code do.
pub(super) async fn sign_in(
    shared: &Shared,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Response {
    let now = Instant::now();
    if web.failures.full(client, now) {
        let why = "Too many tries from this address; wait a minute and try again.";
        return ask_again(shared, web, None, &whole(429, why));
    }
    let key = cookie(request, COOKIE).map(digest);
    let taken = key.and_then(|key| web.passkeys.entering.take(&key, now));
    let Some((state, next)) = taken else {
        return ask_again(
            shared,
            web,
            None,
            &whole(400, "That took too long; try again."),
        );
    };
    let next = next.as_deref();
    let form = Form::parse(&request.body);
    let login = match identified(shared, state, form.text("answer")).await {
        Ok(login) => login,
        Err(why) => {
            web.failures.note(client, now);
            info!(peer = %client, why, "account page: a passkey refused");
            return ask_again(shared, web, next, &whole(401, NOT_KNOWN));
        }
    };
    if !login.allowed || login.is_provisional() {
        return ask_again(shared, web, next, &whole(403, TURNED_OFF));
    }
    info!(account = %login.account, "account page: a passkey accepted");
    enter(shared, client, request, &login, next)
        .await
        .with_header("Set-Cookie", unset_cookie(COOKIE))
}

/// Whose passkey gave the `answer` to what `state` asked; else why it is nobody's.
async fn identified(
    shared: &Shared,
    state: DiscoverableAuthentication,
    answer: &str,
) -> Result<Login, &'static str> {
    let answer: PublicKeyCredential =
        serde_json::from_str(answer).map_err(|_| "the answer does not read")?;
    let checks = checks(shared).ok_or("the site takes none")?;
    let (handle, id) = (checks.identify_discoverable_authentication(&answer))
        .map_err(|_| "it names no account")?;
    let (handle, id) = (handle.into_bytes(), id.to_vec());
    let wanted = id.clone();
    let found = shared
        .store
        .call(move |store| store.auth().passkey_with(&handle, &wanted))
        .await;
    let (login, credential) = match found {
        Ok(Ok(Some(found))) => found,
        Ok(Ok(None)) => return Err("no account has it"),
        _ => return Err("the store failed"),
    };
    let mut passkey: Passkey =
        serde_json::from_str(&credential).map_err(|_| "its credential does not read")?;
    let proven = checks
        .finish_discoverable_authentication_v2(&answer, state, DiscoverableKey::from(&passkey))
        .map_err(|error| {
            debug!(%error, "a passkey's answer");
            "the answer is wrong"
        })?;
    if !proven.user_verified() {
        return Err("its user was not verified");
    }
    passkey.update_credential(&proven);
    let credential = serde_json::to_string(&passkey).map_err(|_| "it does not write")?;
    let account = login.account;
    let kept = shared
        .store
        .call(move |store| {
            let now = OffsetDateTime::now_utc();
            store.auth().passkey_used(account, &id, &credential, now)
        })
        .await;
    match kept {
        Ok(Ok(true)) => Ok(login),
        _ => Err("it was removed meanwhile"),
    }
}

/// Whether passkeys sign in now.
pub(super) fn on(shared: &Shared) -> bool {
    shared.feature_on(Feature::Passkeys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_taken_once_and_in_time() {
        let waiting = Waiting::new();
        let now = Instant::now();
        waiting.put(1, "zq", now);
        assert_eq!(waiting.take(&2, now), None);
        assert_eq!(waiting.take(&1, now), Some("zq"));
        assert_eq!(waiting.take(&1, now), None, "once");
        waiting.put(1, "zq", now);
        assert_eq!(waiting.take(&1, now + LASTS), None, "in time");
        for key in 0..=MOST {
            let at = now + Duration::from_millis(u64::try_from(key).unwrap());
            waiting.put(key, "zq", at);
        }
        assert_eq!(waiting.take(&0, now), None, "the oldest goes");
    }
}
