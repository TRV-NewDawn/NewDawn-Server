//! The second step (`crate::two_factor`) on the web page: the code after the password, and the
//! account page's part that sets it up and takes it away.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::Feature;
use libretrv_admin::http::{Request, Response};
use libretrv_store::auth::{Login, digest};
use libretrv_store::trusts::TRUSTED_FOR;
use libretrv_store::{AccountId, Actor};
use time::OffsetDateTime;
use tracing::{info, warn};

use super::account::{Done, Visitor, enter, prove as prove_password};
use super::devices::{Changer, browser_of};
use super::form::Form;
use super::page::{self, FormName, Notice, Refusal};
use super::session::{cookie, new_token, set_cookie};
use super::{Web, failed, refusal, to};
use crate::post::News;
use crate::server::Shared;
use crate::two_factor::{Method, SettingUp, Waiting, new_recovery_codes, new_secret};

/// The cookie of a sign-in that waits for its code.
const COOKIE: &str = "__Host-trv-code";

const CODE_PAGE: &str = "/signin/code";

/// The cookie of a browser that skips the code of `account`; each account of a browser has its own.
fn trust_cookie(account: AccountId) -> String {
    format!("__Host-trv-trust-{account}")
}

/// Whether the browser of `request` skips the code of `account`.
async fn trusted(shared: &Shared, request: &Request, account: AccountId) -> bool {
    if !shared.feature_on(Feature::TrustedBrowsers) {
        return false;
    }
    let Some(token) = cookie(request, &trust_cookie(account)).map(digest) else {
        return false;
    };
    let now = OffsetDateTime::now_utc();
    let read = shared
        .store
        .call(move |store| store.auth().is_trusted(account, &token, now))
        .await;
    matches!(read, Ok(Ok(true)))
}

/// Has the browser of `request` skip the code of `login` from now; the `Set-Cookie` that says so.
async fn trust(shared: &Shared, request: &Request, login: &Login) -> Option<String> {
    let name = trust_cookie(login.account);
    let token = new_token().ok()?;
    let (hash, before) = (digest(&token), cookie(request, &name).map(digest));
    let (login, device) = (login.clone(), browser_of(request));
    let account = login.account;
    let kept = shared
        .store
        .call(move |store| {
            let now = OffsetDateTime::now_utc();
            (store.auth()).trust_browser(&login, &hash, before.as_ref(), &device, now)
        })
        .await;
    if !matches!(kept, Ok(Ok(true))) {
        warn!(%account, "account page: a browser was not trusted");
        return None;
    }
    info!(%account, "account page: a browser skips the code from now");
    let lasts = TRUSTED_FOR.whole_seconds();
    Some(format!("{}; Max-Age={lasts}", set_cookie(&name, &token)))
}

/// Holds a sign-in whose password was right until its code comes; `None` when it needs none.
pub(super) async fn hold(
    shared: &Shared,
    request: &Request,
    login: &Login,
    next: Option<&str>,
) -> Option<Response> {
    let Ok(method) = shared.second_step(login.account).await else {
        return Some(failed());
    };
    let method = method?;
    if trusted(shared, request, login.account).await {
        return None;
    }
    let Ok(token) = new_token() else {
        return Some(failed());
    };
    let steps = &shared.web_sign_ups.two_factor;
    steps.wait(digest(&token), login.clone(), next.map(str::to_owned));
    let unsent = match &method {
        Method::App => false,
        Method::Email(address) => {
            let sent = shared.mail_second_step(login.account, address).await;
            sent.is_err()
        }
    };
    let page = if unsent {
        to("/signin/code?done=unsent")
    } else {
        to(CODE_PAGE)
    };
    Some(page.with_header("Set-Cookie", set_cookie(COOKIE, &token)))
}

fn waiting(shared: &Shared, request: &Request) -> Option<([u8; 32], Waiting)> {
    let key = digest(cookie(request, COOKIE)?);
    let waits = shared.web_sign_ups.two_factor.waits(&key)?;
    Some((key, waits))
}

async fn ask(shared: &Shared, waits: &Waiting, notice: &Notice) -> Response {
    match shared.second_step(waits.login.account).await {
        Ok(Some(method)) => {
            let trusts = shared.feature_on(Feature::TrustedBrowsers);
            page::second_step_page(&method, trusts, notice)
        }
        // Switched off since: the password signs in again.
        Ok(None) => to("/signin"),
        Err(_) => failed(),
    }
}

/// `GET /signin/code`.
pub(super) async fn form(shared: &Shared, request: &Request) -> Response {
    let Some((_, waits)) = waiting(shared, request) else {
        return to("/signin");
    };
    let query = request.query.as_deref().unwrap_or_default();
    let notice = match Form::parse(query.as_bytes()).text("done") {
        "again" => Notice::Done("A code is on its way."),
        "unsent" => page::whole(200, "Your code could not be mailed; try again in a minute."),
        _ => Notice::None,
    };
    ask(shared, &waits, &notice).await
}

/// `POST /signin/code`: the right code signs the browser in.
pub(super) async fn prove(shared: &Shared, client: IpAddr, request: &Request) -> Response {
    let Some((key, waits)) = waiting(shared, request) else {
        return to("/signin");
    };
    let account = waits.login.account;
    let form = Form::parse(&request.body);
    if let Err(why) = shared.check_second_step(account, form.text("code")).await {
        info!(peer = %client, %account, "account page: a sign-in's code refused");
        let refused = refusal(401, FormName::SecondStep, Some("code"), why);
        return ask(shared, &waits, &Notice::Refused(refused)).await;
    }
    shared.web_sign_ups.two_factor.end_wait(&key);
    let trusts = shared.feature_on(Feature::TrustedBrowsers) && form.get("trust").is_some();
    let trust = match trusts {
        true => trust(shared, request, &waits.login).await,
        false => None,
    };
    let answer = enter(shared, client, request, &waits.login, waits.next.as_deref()).await;
    match trust {
        Some(cookie) => answer.with_header("Set-Cookie", cookie),
        None => answer,
    }
}

/// `POST /signin/again`: mails another code.
pub(super) async fn send_again(shared: &Shared, request: &Request) -> Response {
    let Some((_, waits)) = waiting(shared, request) else {
        return to("/signin");
    };
    let account = waits.login.account;
    match shared.second_step(account).await {
        Ok(Some(Method::Email(address))) => {
            match shared.mail_second_step(account, &address).await {
                Ok(()) => to("/signin/code?done=again"),
                Err(why) => ask(shared, &waits, &page::whole(429, why)).await,
            }
        }
        _ => to(CODE_PAGE),
    }
}

/// `POST /two-factor`: begins to set up a second step, `how` being `app` or `email`.
pub(super) async fn set_up(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let refuse = |status, why: &str| Err(refusal(status, FormName::TwoFactor, None, why));
    if !shared.two_factor_on() {
        return refuse(403, "2FA is off on this server.");
    }
    let typed = form.text("password");
    let login = prove_password(shared, web, client, visitor, FormName::TwoFactor, typed).await?;
    let account = login.account;
    let what = if form.text("how") == "email" {
        let read = shared
            .store
            .call(move |store| store.auth().email(account))
            .await;
        let Ok(Ok(address)) = read else {
            return Ok(Done::Failed);
        };
        let Some(address) = address else {
            return refuse(400, "Add an email address to your account first.");
        };
        if let Err(why) = shared.mail_second_step(account, &address).await {
            return refuse(503, why);
        }
        SettingUp::Email(address)
    } else {
        let Ok(secret) = new_secret() else {
            return Ok(Done::Failed);
        };
        SettingUp::App(secret)
    };
    let steps = &shared.web_sign_ups.two_factor;
    steps.set_up(visitor.session.key(), what);
    Ok(Done::SettingUp)
}

/// `POST /two-factor/code`: the code that proves what was set up turns it on.
pub(super) async fn turn_on(
    shared: &Arc<Shared>,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let gone = |why| Err(refusal(400, FormName::TwoFactor, None, why));
    let (account, key) = (visitor.login.account, visitor.session.key());
    let steps = &shared.web_sign_ups.two_factor;
    let Some(what) = steps.being_set_up(&key).filter(|_| shared.two_factor_on()) else {
        return gone("That took too long; start again.");
    };
    let step = shared
        .check_set_up(account, &what, form.text("code"))
        .await
        .map_err(|why| refusal(400, FormName::TwoFactorCode, Some("code"), why))?;
    steps.end_set_up(&key);
    let Ok((codes, digests)) = new_recovery_codes() else {
        return Ok(Done::Failed);
    };
    let by = Changer::of(visitor);
    let set = shared
        .store
        .call(move |store| {
            let auth = store.auth();
            let secret = match &what {
                SettingUp::App(secret) => Some((secret, step)),
                SettingUp::Email(address) if auth.email(account)?.as_ref() == Some(address) => None,
                SettingUp::Email(_) => return Ok(false),
            };
            if !by.may_change(store)? {
                return Ok(false);
            }
            store.auth().by_device(by.device_since).set_two_factor(
                Actor::server(),
                account,
                secret,
                &digests,
            )?;
            Ok::<_, libretrv_store::StoreError>(true)
        })
        .await;
    match set {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return gone("Your email address or password changed; start again."),
        _ => return Ok(Done::Failed),
    }
    shared.web_sessions.end_others(&visitor.session);
    info!(%account, "account page: 2FA turned on");
    shared.tell(account, News::TwoFactorOn, None).await;
    Ok(Done::Codes(codes, true))
}

/// `POST /two-factor/recovery`: new recovery codes in place of the old ones.
pub(super) async fn recovery(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let typed = form.text("password");
    let login = prove_password(shared, web, client, visitor, FormName::Recovery, typed).await?;
    let account = login.account;
    let Ok((codes, digests)) = new_recovery_codes() else {
        return Ok(Done::Failed);
    };
    let by = Changer::of(visitor);
    let set = shared
        .store
        .call(move |store| {
            let has = store.auth().two_factor(account)?.is_some() && by.may_change(store)?;
            if has {
                store.auth().by_device(by.device_since).set_recovery_codes(
                    Actor::server(),
                    account,
                    &digests,
                )?;
            }
            Ok::<_, libretrv_store::StoreError>(has)
        })
        .await;
    match set {
        Ok(Ok(true)) => Ok(Done::Codes(codes, false)),
        Ok(Ok(false)) => Ok(Done::Nothing),
        _ => Ok(Done::Failed),
    }
}

/// `POST /two-factor/off`.
pub(super) async fn turn_off(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let typed = form.text("password");
    let login = prove_password(shared, web, client, visitor, FormName::TwoFactorOff, typed).await?;
    let account = login.account;
    let ended = shared
        .store
        .call(move |store| store.auth().end_two_factor(Actor::server(), account))
        .await;
    let Ok(Ok(had)) = ended else {
        return Ok(Done::Failed);
    };
    if had {
        info!(%account, "account page: 2FA turned off");
        shared.tell(account, News::TwoFactorOff, None).await;
    }
    Ok(Done::Said("two-factor-off"))
}
