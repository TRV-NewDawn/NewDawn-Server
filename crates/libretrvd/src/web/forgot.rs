//! A forgotten login name or password: `/forgot` mails both ways back to the address an account
//! proved, its login name and a link that sets a new password at `/reset`. The link's key comes
//! after its `#`, which no browser sends: `reset.js` posts it.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::http::Response;
use libretrv_store::Actor;
use libretrv_store::auth::{Login, digest, is_email, is_login_name};
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::{info, warn};

use super::account::password_refusal;
use super::form::Form;
use super::page::{self, FormName, Notice, Refusal, whole};
use super::{Web, failed, refusal, refused_for, see, sign_ups};
use crate::captcha::Action;
use crate::identity::SignUpError;
use crate::post::News;
use crate::server::Shared;
use crate::texts::t;
use crate::two_factor::Method;

/// Mails an address may ask for in an hour.
pub(super) const ASKED_PER_HOUR: usize = 5;

/// `GET /forgot`.
pub(super) fn form(shared: &Shared, query: Option<&str>) -> Response {
    let query = Form::parse(query.unwrap_or_default().as_bytes());
    let notice = match query.text("done") {
        "sent" => Notice::Done(t!("forgot.sent")),
        _ if !shared.mails_back() => whole(200, t!("why.no_mail_ask_admin")),
        _ => Notice::None,
    };
    page::forgot_page(&sign_ups(shared), &notice)
}

/// `POST /forgot`: the answer comes before anyone looks whether there is such an account.
pub(super) async fn ask(shared: &Arc<Shared>, web: &Web, client: IpAddr, form: &Form) -> Response {
    let who = form.text("who").trim().to_owned();
    let refuse = |status, field, why: &str| {
        let mut refused = refusal(status, FormName::Forgot, field, why);
        refused.typed.clone_from(&who);
        page::forgot_page(&sign_ups(shared), &Notice::Refused(refused))
    };
    if !shared.mails_back() {
        return refuse(503, None, t!("why.no_mail_ask_admin"));
    }
    let now = Instant::now();
    if web.forgot.full(client, now) {
        let why = t!("why.too_many_mails");
        return refuse(429, None, why);
    }
    if !is_login_name(&who) && !is_email(&who) {
        let why = t!("why.no_login_or_address");
        return refuse(400, Some("who"), why);
    }
    web.forgot.note(client, now);
    if let Err((status, why)) = super::human(shared, form, Action::Forgot).await {
        return refuse(status, None, why);
    }
    info!(peer = %client, "account page: a way back is asked for");
    let (task, speaks) = (Arc::clone(shared), shared.speaks());
    shared
        .tracker
        .spawn(async move { task.mail_way_back(who, speaks).await });
    super::to("/forgot?done=sent")
}

/// `GET /reset`: where the mailed link leads.
pub(super) fn link() -> Response {
    page::link_page()
}

/// The login whose password the link of key `token` sets.
async fn login_of(shared: &Shared, token: &str) -> Result<Login, Response> {
    let (hash, now) = (digest(token), OffsetDateTime::now_utc());
    let read = shared
        .store
        .call(move |store| store.auth().reset_of(&hash, now))
        .await;
    match read {
        Ok(Ok(Some(login))) => Ok(login),
        Ok(Ok(None)) => Err(gone(shared)),
        _ => Err(failed()),
    }
}

fn gone(shared: &Shared) -> Response {
    page::forgot_page(&sign_ups(shared), &whole(400, t!("why.link_gone")))
}

/// `POST /reset`, `POST /reset/code` and `POST /reset/password`, each with the link's key.
pub(super) async fn act(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    path: &str,
    form: &Form,
) -> Response {
    let token = form.text("token").trim();
    let login = match login_of(shared, token).await {
        Ok(login) => login,
        Err(answer) => return answer,
    };
    let Ok(method) = shared.second_step(login.account).await else {
        return failed();
    };
    let done = match path {
        "/reset/code" => mail_code(shared, &login, method.as_ref()).await,
        "/reset/password" => match set(shared, web, client, &login, method.is_some(), form).await {
            Ok(Some(answer)) => return answer,
            Ok(None) => return gone(shared),
            Err(refused) => Notice::Refused(refused),
        },
        _ => Notice::None,
    };
    page::reset_page(token, &login.login_name, method.as_ref(), &done)
}

async fn mail_code(shared: &Shared, login: &Login, method: Option<&Method>) -> Notice {
    let Some(Method::Email(address)) = method else {
        return Notice::None;
    };
    match shared.mail_second_step(login.account, address).await {
        Ok(()) => Notice::Done(t!("why.code_on_its_way")),
        Err(why) => whole(429, why),
    }
}

/// Sets the password typed, once the account's second step is proven, and ends what signed in with
/// the one before; `None` when the link was spent meanwhile.
async fn set(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    login: &Login,
    needs_code: bool,
    form: &Form,
) -> Result<Option<Response>, Refusal> {
    let account = login.account;
    let refuse = |status, field, why: &str| Err(refusal(status, FormName::Reset, field, why));
    let new = form.text("password");
    let Ok(refused) = password_refusal(shared, login, new).await else {
        return Ok(Some(failed()));
    };
    if let Some(refused) = refused {
        let why = refused_for(&refused);
        return refuse(400, Some("password"), why);
    }
    if new != form.text("password2") {
        let why = refused_for(&SignUpError::Mismatch);
        return refuse(400, Some("password2"), why);
    }
    if needs_code && let Err(why) = shared.check_second_step(account, form.text("code")).await {
        info!(peer = %client, %account, "account page: a mailed link's code refused");
        return refuse(401, Some("code"), why);
    }
    let Some(hash) = web.hash(new).await else {
        return Ok(Some(failed()));
    };
    let (token, now) = (digest(form.text("token").trim()), OffsetDateTime::now_utc());
    let set = shared
        .store
        .call(move |store| (store.auth()).reset_by_link(Actor::server(), &token, &hash, now))
        .await;
    match set {
        Ok(Ok(Some(_))) => {}
        Ok(Ok(None)) => return Ok(None),
        _ => {
            warn!(%account, "account page: a password could not be reset");
            return Ok(Some(failed()));
        }
    }
    shared.registry.end_account(account, "its password changed");
    shared.web_sessions.end_account(account);
    web.guesses.forget((account, client));
    info!(peer = %client, %account, "account page: password reset with a mailed link");
    shared.tell(account, News::PasswordReset, None).await;
    Ok(Some(see("reset")))
}
