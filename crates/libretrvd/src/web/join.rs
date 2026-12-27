//! The web page's sign-up: the form, the human check, and the code mailed to the address, which
//! makes the account once typed back. And its form for a setup code, which needs no address.

use std::net::IpAddr;
use std::sync::Arc;

use libretrv_admin::http::{Request, Response};
use libretrv_store::auth::{AuthRefusal, SignedUp, digest, is_email};
use libretrv_store::{AccountId, NameRefusal, SignUpStep, StoreError};
use serde_json::json;
use time::OffsetDateTime;
use tokio::time::Instant;
use tracing::{info, warn};

use super::form::Form;
use super::invites;
use super::page::{self, FormName, Notice, Refusal};
use super::proofs::{NotAgain, Typed};
use super::session::{cookie, new_token, set_cookie, unset_cookie};
use super::setup::Joining;
use super::{Web, language, name_refused, refusal, refused_for, see, sign_ups, to};
use crate::auth::inappropriate;
use crate::captcha::Action;
use crate::config::SignupMode;
use crate::identity::{self, Proven, SignUpError, SignUpRules};
use crate::mail::Mail;
use crate::post::{News, cause};
use crate::server::Shared;
use crate::texts::{self, say, say_many, t};

/// The cookie of a browser whose sign-up waits for its code.
const COOKIE: &str = "__Host-trv-join";

/// The kind of the mails with a sign-up's code.
const SIGN_UP: &str = "sign-up";

/// `GET /join`.
pub(super) async fn form(shared: &Shared, request: &Request) -> Response {
    let query = Form::parse(request.query.as_deref().unwrap_or_default().as_bytes());
    let mut ups = sign_ups(shared);
    ups.by = invites::known(shared, query.text("by")).await;
    page::join_page(&ups, &Notice::None)
}

/// `POST /register`: mails a code to the address typed, and asks for it.
pub(super) async fn register(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Response {
    let by = invites::known(shared, form.text("by")).await;
    match begin(shared, web, client, form, by.clone(), true).await {
        Ok(token) => to("/join/code").with_header("Set-Cookie", set_cookie(COOKIE, &token)),
        Err(refused) => again(shared, client, by, refused),
    }
}

/// The sign-up page after a refusal, of one who came by the invite link `by`.
fn again(shared: &Shared, client: IpAddr, by: Option<String>, refused: Refusal) -> Response {
    let field = refused.field.unwrap_or_default();
    info!(peer = %client, field, why = refused.why, "account page: a sign-up refused");
    let mut ups = sign_ups(shared);
    ups.by = by;
    page::join_page(&ups, &Notice::Refused(refused))
}

/// The refusal of `form` for `error`.
fn wrong(form: FormName, error: &SignUpError) -> Refusal {
    if let SignUpError::Refused(AuthRefusal::PlayerName(why)) = error {
        return refusal(400, form, Some("name"), name_refused(*why));
    }
    let field = match error {
        SignUpError::Name | SignUpError::Refused(AuthRefusal::NameTaken) => Some("login"),
        SignUpError::Password | SignUpError::CommonPassword | SignUpError::KnownPassword => {
            Some("password")
        }
        SignUpError::Mismatch => Some("password2"),
        SignUpError::Email | SignUpError::Refused(AuthRefusal::EmailTaken) => Some("email"),
        SignUpError::CodeForm
        | SignUpError::Refused(AuthRefusal::CodeRequired | AuthRefusal::CodeRefused) => {
            Some("code")
        }
        SignUpError::Refused(_) | SignUpError::Failed => None,
    };
    let status = if *error == SignUpError::Failed {
        503
    } else {
        400
    };
    refusal(status, form, field, refused_for(error))
}

/// Whether the web page makes new accounts now under `rules`.
pub(super) fn is_open_to_new(shared: &Shared, rules: SignUpRules) -> bool {
    shared.web_joins() && rules.admission().invites
}

/// Checks the sign-up of `form` and mails its code; returns the browser's cookie. The human check
/// is for the page alone (`on_page`): the launcher cannot show it.
async fn begin(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
    by: Option<String>,
    on_page: bool,
) -> Result<String, Refusal> {
    let login_name = form.text("login").trim();
    let player_name = form.text("name").trim();
    let email = form.text("email").trim();
    let typed = |refused: Refusal| Refusal {
        typed: login_name.to_owned(),
        player_name: player_name.to_owned(),
        email: email.to_owned(),
        ..refused
    };
    let refuse = |status, field, why| Err(typed(refusal(status, FormName::SignUp, field, why)));
    let wrong = |error: SignUpError| typed(wrong(FormName::SignUp, &error));
    let rules = shared.sign_up_rules();
    if shared.auth.ticket_key.is_none() {
        return refuse(503, None, t!("why.sign_up_off"));
    }
    if !is_open_to_new(shared, rules) {
        return refuse(403, None, t!("why.sign_ups_closed"));
    }
    let now = Instant::now();
    if web.sign_ups.full(client, now) {
        return refuse(429, None, t!("why.too_many_sign_ups"));
    }
    let checked = identity::read_sign_up(
        login_name,
        form.text("password"),
        form.text("password2"),
        form.text("code"),
        &[player_name, email, &shared.auth.name],
    )
    .map_err(wrong)?;
    if !is_email(email) {
        return Err(wrong(SignUpError::Email));
    }
    let of_form = NameRefusal::of_form(player_name).or_else(|| inappropriate(player_name));
    if let Some(why) = of_form {
        return Err(wrong(SignUpError::Refused(AuthRefusal::PlayerName(why))));
    }
    let open = rules.open();
    if checked.code.is_none() && !open {
        return Err(wrong(SignUpError::Refused(AuthRefusal::CodeRequired)));
    }
    web.sign_ups.note(client, now);
    if on_page && let Err((status, why)) = super::human(shared, form, Action::SignUp).await {
        return refuse(status, None, why);
    }
    let invite = checked.code;
    let (name, address) = (login_name.to_owned(), email.to_owned());
    let wanted = player_name.to_owned();
    let read = shared
        .store
        .call(move |store| {
            let at = OffsetDateTime::now_utc();
            store.auth().purge_provisional(at)?;
            let auth = store.auth();
            if let Some(invite) = &invite
                && !auth.is_live_invite(invite, at)?
            {
                return Err(StoreError::Auth(AuthRefusal::CodeRefused));
            }
            if auth.login(&name)?.is_some() {
                return Err(StoreError::Auth(AuthRefusal::NameTaken));
            }
            if store.accounts().is_name_taken(&wanted)? {
                let why = AuthRefusal::PlayerName(NameRefusal::Taken);
                return Err(StoreError::Auth(why));
            }
            let auth = store.auth();
            Ok(auth.email_owner(&address)?.is_some())
        })
        .await;
    let taken = match read {
        Ok(read) => read.map_err(|error| wrong(error.into()))?,
        Err(_) => return Err(wrong(SignUpError::Failed)),
    };
    let Some(hash) = web.hash(checked.password).await else {
        return Err(wrong(SignUpError::Failed));
    };
    if let Err(why) = shared.web_sign_ups.count(email) {
        return refuse(429, None, why);
    }
    let joining = Joining {
        login_name: login_name.to_owned(),
        player_name: player_name.to_owned(),
        hash,
        invite,
        by,
        client,
        taken,
    };
    let failed = |_| wrong(SignUpError::Failed);
    let token = new_token().map_err(failed)?;
    let key = digest(&token);
    let waiting = &shared.web_sign_ups.joining;
    let started = waiting.start(key, joining, email, Instant::now());
    let Some(code) = started.map_err(failed)? else {
        let why = t!("why.too_many_people");
        return refuse(429, None, why);
    };
    if !send(
        shared,
        SIGN_UP,
        None,
        code_mail(shared, email, &code, taken),
    )
    .await
    {
        waiting.end(&key);
        return refuse(503, None, t!("why.mail_not_sent"));
    }
    info!(peer = %client, "account page: a sign-up's code is mailed");
    count(shared, SignUpStep::Started).await;
    Ok(token.to_string())
}

/// Counts a sign-up's `step` for the admins (`signups.numbers`); the sign-up goes on without it.
async fn count(shared: &Shared, step: SignUpStep) {
    let now = OffsetDateTime::now_utc();
    let counted = shared
        .store
        .call(move |store| store.auth().count_sign_up(step, now))
        .await;
    if !matches!(counted, Ok(Ok(()))) {
        warn!("account page: a sign-up was not counted");
    }
}

/// Sends `mail` to a player; whether it went.
pub(super) async fn send(
    shared: &Shared,
    kind: &'static str,
    account: Option<AccountId>,
    mail: Mail,
) -> bool {
    let sent = shared.send_mail(kind, account, mail).await;
    if let Err(why) = &sent {
        warn!(why = cause(why), "account page: a mail could not be sent");
    }
    sent.is_ok()
}

/// Where the web page is, as a mail says it.
pub(crate) fn place_of(shared: &Shared) -> String {
    let host = shared.auth.public_host.as_ref();
    host.unwrap_or(&shared.auth.name).clone()
}

/// The mail with a sign-up's `code`; one that says so when another account has the address
/// (`taken`), as the page may not.
fn code_mail(shared: &Shared, to: &str, code: &str, taken: bool) -> Mail {
    let place = place_of(shared);
    if taken {
        return Mail {
            language: texts::language(),
            unsubscribe: None,
            to: to.to_owned(),
            title: t!("mail.have_one_title").to_owned(),
            lines: vec![
                say!("mail.have_one", place).into(),
                match shared.mails_back() {
                    true => t!("mail.have_one_by_mail"),
                    false => t!("mail.have_one_by_admin"),
                }
                .to_owned(),
            ],
            code: None,
            link: None,
            unasked: t!("mail.ignore").to_owned(),
        };
    }
    Mail {
        language: texts::language(),
        unsubscribe: None,
        to: to.to_owned(),
        title: t!("mail.finish_title").to_owned(),
        lines: vec![say!("mail.finish", place).into()],
        code: Some(code.to_owned()),
        link: None,
        unasked: t!("mail.finish_ignore").to_owned(),
    }
}

/// The key of the sign-up `request`'s browser waits with.
fn key(request: &Request) -> Option<[u8; 32]> {
    cookie(request, COOKIE).map(digest)
}

/// `GET /join/code`: asks for the code, once one was mailed.
pub(super) fn code_form(shared: &Shared, request: &Request) -> Response {
    let query = request.query.as_deref().unwrap_or_default();
    let notice = match Form::parse(query.as_bytes()).text("done") {
        "again" => Notice::Done(t!("why.new_code")),
        _ => Notice::None,
    };
    show_code_form(shared, request, &notice)
}

fn show_code_form(shared: &Shared, request: &Request, notice: &Notice) -> Response {
    let waiting = &shared.web_sign_ups.joining;
    let address = key(request).and_then(|key| waiting.address(&key, Instant::now()));
    match address {
        Some(address) => page::code_page(&address, notice),
        None => to("/join"),
    }
}

/// `POST /join/code`: the right code makes the account.
pub(super) async fn prove(shared: &Arc<Shared>, client: IpAddr, request: &Request) -> Response {
    let form = Form::parse(&request.body);
    let answer = match finish(shared, client, key(request), form.text("code")).await {
        Ok(made) => see(signed_up(made)),
        Err(NotYet::Wrong(refused)) => {
            return show_code_form(shared, request, &Notice::Refused(*refused));
        }
        Err(NotYet::Over(by, refused)) => again(shared, client, by, *refused),
    };
    answer.with_header("Set-Cookie", unset_cookie(COOKIE))
}

/// Why a code typed made no account.
enum NotYet {
    /// Another code may be right.
    Wrong(Box<Refusal>),
    /// The sign-up begins again, by the invite link of the one it ends.
    Over(Option<String>, Box<Refusal>),
}

/// Makes the account that waits under `key` for the code `typed`.
async fn finish(
    shared: &Arc<Shared>,
    client: IpAddr,
    key: Option<[u8; 32]>,
    typed: &str,
) -> Result<SignedUp, NotYet> {
    let typed = match key {
        Some(key) => {
            let waiting = &shared.web_sign_ups.joining;
            waiting.typed(&key, typed, Instant::now())
        }
        None => Typed::Gone,
    };
    let start_again = |why| {
        let refused = refusal(400, FormName::SignUp, None, why);
        Err(NotYet::Over(None, Box::new(refused)))
    };
    let (joining, email) = match typed {
        Typed::Right(joining, email) => {
            count(shared, SignUpStep::Proven).await;
            (joining, email)
        }
        Typed::Wrong(0) => return start_again(t!("why.too_many_codes_sign_up")),
        Typed::Wrong(left) => {
            info!(peer = %client, left, "account page: a wrong code from a mail");
            let why = say_many!(left, "why.tries_left");
            let refused = refusal(400, FormName::Proof, Some("code"), &why);
            return Err(NotYet::Wrong(Box::new(refused)));
        }
        Typed::Gone => return start_again(t!("why.code_gone_sign_up")),
    };
    let rules = shared.sign_up_rules();
    if !is_open_to_new(shared, rules) {
        return start_again(t!("why.sign_ups_closed"));
    }
    let name = joining.login_name.clone();
    let shown = joining.player_name.clone();
    let address = email.clone();
    let by = joining.by.clone();
    let inviter = match &by {
        Some(by) => invites::inviter(shared, by).await,
        None => None,
    };
    let invited = inviter.map(|inviter| (inviter, [joining.client, client]));
    let done = shared
        .store
        .call(move |store| {
            let Joining {
                login_name,
                player_name,
                hash,
                invite,
                ..
            } = joining;
            let proven = Proven {
                email: &address,
                player_name: &player_name,
                invited,
            };
            identity::finish_sign_up(store, rules, &login_name, invite, Some(proven), &hash)
        })
        .await
        .unwrap_or(Err(SignUpError::Failed));
    match done {
        Ok(made) => {
            language::keep(shared, made.account()).await;
            Ok(made)
        }
        Err(error) => {
            let refused = Refusal {
                typed: name,
                player_name: shown,
                email,
                ..wrong(FormName::SignUp, &error)
            };
            Err(NotYet::Over(by, Box::new(refused)))
        }
    }
}

/// What the launcher reads of a refusal: `error`, and the `field` that it is about.
fn told(refused: &Refusal) -> Response {
    let answer = json!({ "error": refused.why, "field": refused.field });
    Response::json(refused.status, &answer)
}

/// `POST /launcher/join`: the page's form, answered with the `wait` of the code that is mailed.
pub(super) async fn register_in_launcher(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Response {
    match begin(shared, web, client, form, None, false).await {
        Ok(token) => Response::json(200, &json!({ "wait": token })),
        Err(refused) => told(&refused),
    }
}

/// `POST /launcher/join/code`: `wait` and `code`. The answer says whether the account waits for an
/// admin; one that does not can sign in at once. A `field` of `code` lets the player try again.
pub(super) async fn prove_in_launcher(
    shared: &Arc<Shared>,
    client: IpAddr,
    form: &Form,
) -> Response {
    let key = Some(digest(form.text("wait")));
    match finish(shared, client, key, form.text("code")).await {
        Ok(made) => Response::json(200, &json!({ "waits": signed_up(made) == "waiting" })),
        Err(NotYet::Wrong(refused) | NotYet::Over(_, refused)) => told(&refused),
    }
}

/// `POST /join/again`: mails another code.
pub(super) async fn send_again(shared: &Arc<Shared>, request: &Request) -> Response {
    let refuse = |status, why| {
        let refused = refusal(status, FormName::Proof, None, why);
        show_code_form(shared, request, &Notice::Refused(refused))
    };
    let Some(key) = key(request) else {
        return to("/join");
    };
    let waiting = &shared.web_sign_ups.joining;
    let (joining, email, code) = match waiting.again(&key, Instant::now()) {
        Ok(again) => again,
        Err(NotAgain::Gone) => return to("/join"),
        Err(NotAgain::Soon) => {
            return refuse(429, t!("why.code_too_soon"));
        }
        Err(NotAgain::Spent) => {
            let why = t!("why.no_more_codes");
            return refuse(429, why);
        }
    };
    if let Err(why) = shared.web_sign_ups.count(&email) {
        return refuse(429, why);
    }
    if send(
        shared,
        SIGN_UP,
        None,
        code_mail(shared, &email, &code, joining.taken),
    )
    .await
    {
        to("/join/code?done=again")
    } else {
        refuse(503, t!("why.mail_not_sent"))
    }
}

/// `POST /code`: a setup or reset code sets the login of the account it is for.
pub(super) async fn set_up(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Response {
    match with_code(shared, web, client, form).await {
        Ok(done) => see(done),
        Err(refused) => again(shared, client, None, refused),
    }
}

async fn with_code(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &Form,
) -> Result<&'static str, Refusal> {
    let login_name = form.text("login").trim();
    let typed = |refused: Refusal| Refusal {
        typed: login_name.to_owned(),
        ..refused
    };
    let wrong = |error: SignUpError| typed(wrong(FormName::Code, &error));
    let refuse = |status, why| Err(typed(refusal(status, FormName::Code, None, why)));
    if shared.auth.ticket_key.is_none() {
        return refuse(503, t!("why.sign_up_off"));
    }
    let now = Instant::now();
    if web.sign_ups.full(client, now) {
        return refuse(429, t!("why.too_many_sign_ups"));
    }
    let checked = identity::read_sign_up(
        login_name,
        form.text("password"),
        form.text("password2"),
        form.text("code"),
        &[&shared.auth.name],
    )
    .map_err(wrong)?;
    web.sign_ups.note(client, now);
    let Some(code) = checked.code else {
        return Err(wrong(SignUpError::CodeForm));
    };
    let Some(hash) = web.hash(checked.password).await else {
        return Err(wrong(SignUpError::Failed));
    };
    let name = checked.login_name.to_owned();
    // A setup code needs no sign-up to be on, and an invite makes no account without an address.
    let rules = SignUpRules {
        mode: SignupMode::Off,
        approval: false,
    };
    let done = shared
        .store
        .call(move |store| identity::finish_sign_up(store, rules, &name, Some(code), None, &hash))
        .await
        .unwrap_or(Err(SignUpError::Failed));
    let done = done.map_err(wrong)?;
    language::keep(shared, done.account()).await;
    if let SignedUp::SetUp { account } = done {
        shared.tell(account, News::PasswordByCode, None).await;
    }
    Ok(signed_up(done))
}

/// Logs a finished sign-up; the word [`see`] takes.
fn signed_up(done: SignedUp) -> &'static str {
    match done {
        SignedUp::Created { account, approved } => {
            info!(account = %account, approved, "sign-up: account made");
            if approved { "made" } else { "waiting" }
        }
        SignedUp::SetUp { account } => {
            info!(account = %account, "sign-up: a setup code set a login");
            "set"
        }
    }
}
