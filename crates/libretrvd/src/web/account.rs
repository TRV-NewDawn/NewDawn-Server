//! What a player does on the account page: signs in and out, sees its account, renames itself,
//! changes its password and its email address, downloads its data and deletes its account.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use libretrv_admin::Feature;
use libretrv_admin::http::{Request, Response};
use libretrv_store::auth::{AuthRefusal, Login, is_email};
use libretrv_store::{
    AccountId, Actor, NameRefusal, SanctionKind, Shows, Store, StoreError, WorldKind,
};
use time::OffsetDateTime;
use tracing::info;
use zeroize::Zeroizing;

use super::devices;
use super::form::Form;
use super::invites;
use super::join::{at_host, send};
use super::overlay;
use super::page::{self, FormName, Invites, Landing, Notice, Overview, Playing, Refusal};
use super::passkeys;
use super::proofs::Typed;
use super::session::{Session, SignedIn, new_token, no_cookie, sign_in_cookie};
use super::two_factor;
use super::{Web, check, failed, name_refused, refusal, see, sentence, sign_ups, to};
use crate::identity::{SignUpError, Verdict, password};
use crate::mail::Mail;
use crate::post::News;
use crate::server::Shared;
use crate::two_factor::{Method, StoreFailed};
use crate::world::Instance;

/// A signed-in browser or launcher.
pub(super) struct Visitor {
    pub(super) session: Session,
    pub(super) login: Login,
}

/// What a form of the account page did, which the page and the launcher each tell their own way.
pub(super) enum Done {
    /// The word that [`done`] tells.
    Said(&'static str),
    /// The password is another; the key of the sign-in made anew, if one was.
    Password(Option<Zeroizing<String>>),
    /// A code is mailed.
    Mailed,
    /// A page asks the browser to make a passkey.
    PasskeyBegun,
    /// A second step waits for the code that proves it.
    SettingUp,
    /// New recovery codes; whether 2FA came on with them.
    Codes(Vec<String>, bool),
    /// The player's data, and a name for its file.
    Data(Vec<u8>, String),
    Nothing,
    /// Nothing: trvd failed.
    Failed,
}

/// The browser `request`'s cookie signs in ([`still`]).
pub(super) async fn visitor(
    shared: &Shared,
    request: &Request,
) -> Result<Option<Visitor>, Response> {
    match shared.web_sessions.of(request, Instant::now()) {
        Some(session) => still(shared, session).await,
        None => Ok(None),
    }
}

/// Who `session` signs in. Its login is read again: a sign-in ends once the login is gone, denied
/// or under another password. `Err` answers for a store that failed.
pub(super) async fn still(shared: &Shared, session: Session) -> Result<Option<Visitor>, Response> {
    let account = session.account;
    let read = shared
        .store
        .call(move |store| store.auth().login_of(account))
        .await;
    match read {
        Ok(Ok(Some(login))) if session.fits(&login) => Ok(Some(Visitor { session, login })),
        Ok(Ok(_)) => {
            shared.web_sessions.end(&session);
            Ok(None)
        }
        _ => Err(failed()),
    }
}

/// What `/?done=` says to a browser signed in or not; a word trvd does not send says nothing.
pub(super) fn done(word: &str, signed_in: bool) -> Notice {
    let text = match (word, signed_in) {
        ("name", true) => "Your In-Game Name is changed.",
        ("password", true) => {
            "Your password is changed, and the game, your other browsers and your apps are signed \
             out."
        }
        ("email-sent", true) => "A code is on its way to the new address.",
        ("email", true) => "Your email address is changed.",
        ("everywhere", true) => "The game, your other browsers and your apps are signed out.",
        ("two-factor-off", true) => "2FA is off. Your password alone signs you in.",
        ("redeemed", true) => "Code redeemed. Its gift waits in your Claims window in the game.",
        ("invite-link", true) => "Your new link is ready.",
        ("overlay", true) => "Your stream overlay is saved.",
        ("overlay-link", true) => "Your stream overlay has a new link. The old one has stopped.",
        ("overlay-end", true) => "Your stream overlay has ended.",
        ("appeal", true) => "Your appeal is sent.",
        ("news-mail", true) => "You get news by mail from now on.",
        ("no-news-mail", true) => "You get no news by mail.",
        ("privacy", true) => "What others see of you is saved.",
        ("device", true) => "That device is signed out.",
        ("untrusted", true) => "That browser is asked for a code again.",
        ("passkey", true) => "Your passkey is ready. It signs you in on this site.",
        ("passkey-off", true) => "That passkey is removed. Delete it on your device too.",
        ("withdrawn", true) => "That app can no longer read your data.",
        ("signed-out", false) => "You are signed out.",
        ("delete-asked", true) => {
            "Your account will be deleted in 7 days. You can still change your mind here."
        }
        ("kept", true) => "Your account stays.",
        ("made", false) => {
            "Your account is made. Log in to the game with your login name and password, not your \
             In-Game Name."
        }
        ("waiting", false) => {
            "Your account is made and waits for the admin's approval; then log in to the \
             game with your login name and password, not your In-Game Name."
        }
        ("reset", false) => "Your new password is set. Sign in with it.",
        ("set", false) => "Your login is set. Log in with it in the game's window.",
        _ => return Notice::None,
    };
    Notice::Done(text)
}

/// `GET /` and `GET /signin`: the player's page when signed in, else the sign-in page, with what the
/// form that led here did, unless another site did. A visitor no form led to `/` gets the site's
/// front page (`landing`).
pub(super) async fn front(shared: &Shared, request: &Request, landing: bool) -> Response {
    let query = request.query.as_deref().unwrap_or_default();
    let query = Form::parse(query.as_bytes());
    let word = if super::from_elsewhere(request) {
        ""
    } else {
        query.text("done")
    };
    match visitor(shared, request).await {
        Ok(Some(visitor)) => show(shared, &visitor, &done(word, true)).await,
        Ok(None) => match done(word, false) {
            Notice::None if landing => page::landing_page(&Landing {
                name: &shared.auth.name,
                site: &shared.site,
                ups: &sign_ups(shared),
                files: (shared.launcher.as_ref()).is_some_and(super::launcher::Details::has_files),
                playing: shared.registry.summaries().len(),
                today: OffsetDateTime::now_utc().to_julian_day(),
                open: &super::open::nav(shared, None),
                goals: &super::open::goals::front(shared),
                showcase: &super::open::showcase::front(shared).await,
            }),
            notice => page::sign_in_page(&sign_ups(shared), &notice),
        },
        Err(answer) => answer,
    }
}

/// The player's page with `notice`.
async fn show(shared: &Shared, visitor: &Visitor, notice: &Notice) -> Response {
    match view(shared, visitor).await {
        Some(view) => page::account_page(&view, &visitor.session.csrf(), notice),
        None => failed(),
    }
}

/// What the player's page shows; `None` when trvd failed.
pub(super) async fn view(shared: &Shared, visitor: &Visitor) -> Option<Overview> {
    let login = visitor.login.clone();
    let now = OffsetDateTime::now_utc();
    let playing = playing(shared, login.account);
    let trusts = shared.feature_on(Feature::TrustedBrowsers);
    let invites = shared.feature_on(Feature::InviteLinks);
    let passkeys = shared.feature_on(Feature::Passkeys);
    let overlays = shared.feature_on(Feature::StreamOverlay);
    let read = shared
        .store
        .call(move |store| {
            let kept = store.auth().kept_of(login.account, now)?;
            let trusts = match trusts {
                true => store.auth().trusts_of(login.account, now)?,
                false => Vec::new(),
            };
            let link = match invites {
                true => Some(store.auth().invite_link(login.account)?),
                false => None,
            };
            let mut view = overview(store, login, playing, now)?;
            if passkeys {
                view.passkeys = store.auth().passkeys_of(view.account)?;
            }
            let overlay = match overlays {
                true => store.overlays().of(view.account)?,
                false => None,
            };
            Ok::<_, StoreError>((view, kept, trusts, link, overlay))
        })
        .await;
    let (mut view, kept, trusts, link, overlay) = read.ok()?.ok()?;
    view.overlay = overlay.map(|overlay| overlay::Mine::of(shared, overlay));
    view.devices = devices::list(shared, visitor, (kept, trusts), &view.tickets, now);
    let ups = &shared.web_sign_ups;
    let setup = ups.setup();
    view.mails = setup.proven;
    view.invites = link.map(|link| Invites {
        link: link.token.and_then(|token| {
            let site = shared.auth.public_url.as_deref()?;
            Some(format!("{}/join?by={token}", site.trim_end_matches('/')))
        }),
        friends: [link.open, link.paid, link.shared],
        reward: (setup.invite_reward).map(|reward| (reward.minutes, reward.mastery, reward.most)),
        needs_code: !shared.sign_up_rules().open(),
    });
    let now = tokio::time::Instant::now();
    view.proving = ups.addresses.address(&visitor.session.key(), now);
    view.two_factor_on = shared.two_factor_on();
    view.features = (Feature::ALL.iter().copied())
        .filter(|feature| shared.feature_on(*feature))
        .collect();
    view.setting_up = ups.two_factor.being_set_up(&visitor.session.key());
    view.server.clone_from(&shared.auth.name);
    view.pages = shared.moderation.site().pages.written();
    Some(view)
}

fn overview(
    store: &mut Store,
    login: Login,
    playing: Option<Playing>,
    now: OffsetDateTime,
) -> Result<Overview, StoreError> {
    let id = login.account;
    let account = store
        .accounts()
        .get(id)?
        .ok_or(StoreError::AccountNotFound(id))?;
    let wallet = store.wallets().get(id)?;
    let mut clubs = Vec::new();
    for member in store.clubs().clubs_of(id)? {
        if let Some(club) = store.clubs().get(member.club)? {
            clubs.push((club.name, member.rank));
        }
    }
    let mut sanctions = Vec::new();
    for kind in [SanctionKind::Ban, SanctionKind::Mute, SanctionKind::Trade] {
        sanctions.extend(store.moderation().in_force(id, kind, now)?);
    }
    Ok(Overview {
        now,
        account: id,
        next_rename: store
            .accounts()
            .next_rename(id)?
            .filter(|_| !account.rename_due),
        name: account.display_name,
        login_name: login.login_name,
        email: store.auth().email(id)?,
        proving: None,
        mails: false,
        erased_at: store.erasure_of(id)?,
        pages: Vec::new(),
        server: String::new(),
        two_factor_on: false,
        features: Vec::new(),
        two_factor: store.auth().two_factor(id)?,
        setting_up: None,
        approved: login.approved,
        member_since: account.created_at,
        last_login: account.last_login,
        playing,
        mastery: crate::friends::mastery_in(store, id),
        credits: wallet.credits,
        cubits: wallet.cubits,
        clubs,
        tickets: store.auth().live_tickets(Some(id), now)?,
        devices: Vec::new(),
        history: store.events().of(id, page::HISTORY)?,
        apps: store.oauth().grants_of(id)?,
        shows: store.visibility().shows(id)?,
        sanctions,
        appeals: store.appeals().of(id)?,
        invites: None,
        overlay: None,
        passkeys: Vec::new(),
        news_mail: store.mailings().agreed(id)?,
    })
}

/// `account`'s session in the game, if it has one.
fn playing(shared: &Shared, account: AccountId) -> Option<Playing> {
    let sessions = shared.registry.summaries();
    let session = sessions.iter().find(|s| s.account.id == account)?;
    let place = session.world_name.is_some().then(|| {
        let world = shared.worlds.of_account(account);
        world.map_or_else(|| "a world".to_owned(), |(_, world)| place(shared, &world))
    });
    Some(Playing {
        since: session.started.into(),
        place,
    })
}

/// What a player calls `instance`'s world.
fn place(shared: &Shared, instance: &Instance) -> String {
    let world = &instance.world;
    let place = match world.kind {
        WorldKind::Hub => "the hub",
        WorldKind::Adventure => "an adventure world",
        WorldKind::Cornerstone => "a cornerstone",
        WorldKind::Run | WorldKind::TowerLobby => "the Shadow Tower",
        WorldKind::SkyRealm => "the Sky Realm",
        WorldKind::Minigame => "a coin game",
        WorldKind::GeodeHub => "the Geode hub",
        WorldKind::GeodeCave => "a Geode cave",
        WorldKind::Tutorial => "the tutorial",
        WorldKind::Delve => "a delve",
        WorldKind::Club | WorldKind::VaultClub => {
            let book = shared.clubs.read();
            let club = book
                .club_of_world(world.id)
                .and_then(|club| book.club(club));
            return club.map_or_else(
                || "a club world".to_owned(),
                |club| format!("the club world of {}", club.name),
            );
        }
    };
    place.to_owned()
}

/// Whether `next` may be the query of a page that a sign-in leads on to.
pub(super) fn is_query(next: &str) -> bool {
    next.bytes().all(|b| b.is_ascii_graphic())
}

/// `POST /signin`: a right password signs the browser in, in place of who was.
pub(super) async fn sign_in(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Response {
    let form = Form::parse(&request.body);
    let login_name = form.text("login").trim();
    // The question of an app that waits for the sign-in.
    let next = form.get("next").filter(|next| is_query(next));
    let refuse = |status, field, why: &str| {
        let mut refused = refusal(status, FormName::SignIn, field, why);
        refused.typed = login_name.to_owned();
        page::sign_in_on(&sign_ups(shared), &Notice::Refused(refused), next)
    };
    let typed = form.text("password");
    let login = match proven(
        shared,
        web,
        client,
        FormName::SignIn.word(),
        login_name,
        typed,
    )
    .await
    {
        Ok(login) if login.is_provisional() => {
            info!(peer = %client, account = %login.account, "account page: an unfinished sign-up may not sign in");
            let why = "Finish signing up in the game first, then sign in here.";
            return refuse(403, None, why);
        }
        Ok(login) => login,
        Err((status, field, why)) => return refuse(status, field, why),
    };
    if let Some(held) = two_factor::hold(shared, request, &login, next).await {
        return held;
    }
    enter(shared, client, request, &login, next).await
}

/// Signs the browser of `request` in, in place of who was, and leads it to the consent page of the
/// query `next` ([`super::api::onward`]) or to its account.
pub(super) async fn enter(
    shared: &Shared,
    client: IpAddr,
    request: &Request,
    login: &Login,
    next: Option<&str>,
) -> Response {
    let (mark, known) = devices::known_cookie(request).unzip();
    let name = devices::browser_of(request);
    let device_since = devices::signed_in(shared, login, client, mark, &name).await;
    let browser = SignedIn {
        launcher: false,
        name,
        address: client.to_string(),
        device_since,
    };
    let Ok(token) = (shared.web_sessions).start(login, browser, Instant::now()) else {
        return failed();
    };
    if let Some(before) = shared.web_sessions.of(request, Instant::now()) {
        shared.web_sessions.end(&before);
    }
    info!(account = %login.account, "account page: signed in");
    let answer = Response::new(303, "text/plain; charset=utf-8", "")
        .with_header(
            "Location",
            next.map_or_else(|| "/".to_owned(), super::api::onward),
        )
        .with_header("Set-Cookie", sign_in_cookie(&token));
    match known {
        Some(known) => answer.with_header("Set-Cookie", known),
        None => answer,
    }
}

/// What a denied account's player is told.
pub(super) const TURNED_OFF: &str = "This account is turned off; ask your admin.";

/// The login `login_name` and `typed` are right for, else the refusal's status, the field at fault
/// and why.
pub(super) async fn proven(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    form: &'static str,
    login_name: &str,
    typed: &str,
) -> Result<Login, (u16, Option<&'static str>, &'static str)> {
    match check(shared, web, client, form, login_name, typed).await {
        Some(Verdict::Accepted(login)) => Ok(login),
        Some(Verdict::NotAuthorized { .. }) => Err((403, None, TURNED_OFF)),
        Some(Verdict::Refused | Verdict::Locked) => {
            let why = "That login name and password do not match, or the login is locked for 15 \
                 minutes after too many tries.";
            Err((401, Some("password"), why))
        }
        None => {
            let (status, why) = unchecked(web, client);
            Err((status, None, why))
        }
    }
}

/// Why [`check`] gave no verdict to `client`.
fn unchecked(web: &Web, client: IpAddr) -> (u16, &'static str) {
    if web.failures.full(client, tokio::time::Instant::now()) {
        let why = "Too many wrong passwords from this address; wait a minute and try again.";
        (429, why)
    } else {
        (503, "The server failed; try again later.")
    }
}

/// A form of the player's page: refused unless the browser is signed in and the page sent it.
pub(super) async fn act(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Response {
    let visitor = match visitor(shared, request).await {
        Ok(Some(visitor)) => visitor,
        Ok(None) => {
            let notice = page::whole(401, "You were signed out; sign in again.");
            return page::sign_in_page(&sign_ups(shared), &notice);
        }
        Err(answer) => return answer,
    };
    let form = Form::parse(&request.body);
    if !visitor.session.asked_by(form.text("csrf")) {
        let notice = page::whole(
            403,
            "This page was out of date and nothing changed; try again.",
        );
        return show(shared, &visitor, &notice).await;
    }
    if request.path == "/signout" {
        shared.web_sessions.end(&visitor.session);
        info!(account = %visitor.login.account, "account page: signed out");
        return see("signed-out").with_header("Set-Cookie", no_cookie());
    }
    let answer = match perform(shared, web, client, &visitor, &request.path, &form).await {
        Ok(done) => done,
        Err(refused) => return show(shared, &visitor, &Notice::Refused(refused)).await,
    };
    match answer {
        Done::Said(word) => see(word),
        Done::Password(token) => {
            let cookie = token.map_or_else(no_cookie, |token| sign_in_cookie(&token));
            see("password").with_header("Set-Cookie", cookie)
        }
        Done::Mailed => show(shared, &visitor, &Notice::Done("A code is on its way.")).await,
        Done::PasskeyBegun => to("/passkeys/new"),
        Done::SettingUp => to("/#two-factor"),
        Done::Codes(codes, turned_on) => page::recovery_page(&codes, turned_on),
        Done::Data(data, name) => file(data, &name),
        Done::Nothing => to("/"),
        Done::Failed => failed(),
    }
}

/// `data` as the download of a file called `name`.
pub(super) fn file(data: Vec<u8>, name: &str) -> Response {
    Response::new(200, "application/json; charset=utf-8", data).with_header(
        "Content-Disposition",
        format!("attachment; filename=\"{name}\""),
    )
}

/// Does what the form that the page posts to `path` asks for.
pub(super) async fn perform(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    path: &str,
    form: &Form,
) -> Result<Done, Refusal> {
    let needs = match path {
        "/name" => Some(Feature::NameChange),
        "/news-mail" => Some(Feature::PlayerMail),
        "/data" => Some(Feature::DataDownload),
        "/appeal" => Some(Feature::Appeals),
        "/redeem" => Some(Feature::RedeemPage),
        "/invite-link" => Some(Feature::InviteLinks),
        "/stream-overlay" | "/stream-overlay/link" | "/stream-overlay/end" => {
            Some(Feature::StreamOverlay)
        }
        "/devices/end" => Some(Feature::Devices),
        "/passkeys" | "/passkeys/new" | "/passkeys/remove" => Some(Feature::Passkeys),
        "/delete" | "/delete/code" => Some(Feature::AccountDeletion),
        _ => None,
    };
    if needs.is_some_and(|feature| !shared.feature_on(feature)) {
        return Err(Refusal::of_page(404, "This server has that switched off."));
    }
    match path {
        "/signout-everywhere" => sign_out_everywhere(shared, visitor).await,
        "/password" => change_password(shared, web, client, visitor, form).await,
        "/email" => new_address(shared, web, client, visitor, form).await,
        "/email/code" => prove_address(shared, visitor, form).await,
        "/name" => rename(shared, visitor, form).await,
        "/data" => download(shared, visitor).await,
        "/privacy" => show_or_hide(shared, visitor, form).await,
        "/news-mail" => agree(shared, visitor, form).await,
        "/apps/withdraw" => withdraw(shared, visitor, form).await,
        "/devices/end" => devices::end(shared, visitor, form).await,
        "/delete" => delete(shared, web, client, visitor, form).await,
        "/delete/code" => mail_delete_code(shared, visitor).await,
        "/keep" => keep(shared, visitor).await,
        "/redeem" => invites::redeem(shared, web, client, visitor, form).await,
        "/invite-link" => invites::new_link(shared, visitor).await,
        "/stream-overlay" => overlay::save(shared, visitor, form).await,
        "/stream-overlay/link" => overlay::new_link(shared, visitor).await,
        "/stream-overlay/end" => overlay::end(shared, visitor).await,
        "/appeal" => super::appeal::send(shared, web, client, visitor, form).await,
        // The launcher's window asks no browser for a passkey.
        "/passkeys" if !visitor.session.signed_in().launcher => {
            passkeys::begin(shared, web, client, visitor, form).await
        }
        "/passkeys/new" => passkeys::add(shared, web, visitor, form).await,
        "/passkeys/remove" => passkeys::remove(shared, web, client, visitor, form).await,
        "/two-factor" => two_factor::set_up(shared, web, client, visitor, form).await,
        "/two-factor/code" => two_factor::turn_on(shared, visitor, form).await,
        "/two-factor/recovery" => two_factor::recovery(shared, web, client, visitor, form).await,
        "/two-factor/off" => two_factor::turn_off(shared, web, client, visitor, form).await,
        _ => Err(Refusal::of_page(404, "There is nothing here.")),
    }
}

pub(super) const WRONG_PASSWORD: &str =
    "That is not your password, or your login is locked for 15 minutes after too many tries.";

/// `Ok` when `typed` is the visitor's password ([`check`]); else the refusal of `form`.
pub(super) async fn prove(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: FormName,
    typed: &str,
) -> Result<Login, Refusal> {
    let mine = &visitor.login;
    match check(shared, web, client, form.word(), &mine.login_name, typed).await {
        Some(Verdict::Accepted(login)) if login.account == mine.account => Ok(login),
        Some(_) => Err(refusal(401, form, Some("password"), WRONG_PASSWORD)),
        None => {
            let (status, why) = unchecked(web, client);
            Err(refusal(status, form, None, why))
        }
    }
}

/// Ends the account's tickets, its session in the game and its other browsers.
async fn sign_out_everywhere(shared: &Arc<Shared>, visitor: &Visitor) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    let revoked = shared
        .store
        .call(move |store| store.auth().sign_out_everywhere(account))
        .await;
    if !matches!(revoked, Ok(Ok(_))) {
        return Ok(Done::Failed);
    }
    shared
        .registry
        .end_account(account, "its player signed out everywhere");
    shared.web_sessions.end_others(&visitor.session);
    info!(account = %account, "account page: signed out everywhere");
    Ok(Done::Said("everywhere"))
}

/// Sets the password typed, which ends the tickets, the session in the game and every browser but
/// this one, whose sign-in is made anew.
async fn change_password(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let refuse = |field, error: SignUpError| {
        let why = sentence(&error.to_string());
        Err(refusal(400, FormName::Password, Some(field), &why))
    };
    let new = form.text("new_password");
    let Ok(refused) = password_refusal(shared, &visitor.login, new).await else {
        return Ok(Done::Failed);
    };
    if let Some(refused) = refused {
        return refuse("new_password", refused);
    }
    if new != form.text("new_password2") {
        return refuse("new_password2", SignUpError::Mismatch);
    }
    let typed = form.text("password");
    let login = prove(shared, web, client, visitor, FormName::Password, typed).await?;
    let Some(hash) = web.hash(new).await else {
        return Ok(Done::Failed);
    };
    let (account, set) = (login.account, hash.clone());
    let changed = shared
        .store
        .call(move |store| store.auth().set_password(Actor::server(), account, &set))
        .await;
    let Ok(Ok(revoked)) = changed else {
        return Ok(Done::Failed);
    };
    shared.registry.end_account(account, "its password changed");
    shared.web_sessions.end_account(account);
    info!(account = %account, revoked, "account page: password changed");
    shared.tell(account, News::PasswordChanged, None).await;
    let renewed = Login {
        password_hash: hash,
        ..login
    };
    let from = visitor.session.signed_in();
    let token = (shared.web_sessions).start(&renewed, from, Instant::now());
    Ok(Done::Password(token.ok()))
}

/// Why the account of `login` may not have the password `new`, if so ([`password::refusal`]).
pub(super) async fn password_refusal(
    shared: &Shared,
    login: &Login,
    new: &str,
) -> Result<Option<SignUpError>, StoreFailed> {
    let account = login.account;
    let read = shared
        .store
        .call(move |store| {
            let called = store.accounts().get(account)?;
            let called = called.and_then(|account| account.display_name);
            Ok::<_, StoreError>([called, store.auth().email(account)?])
        })
        .await;
    let Ok(Ok(theirs)) = read else {
        return Err(StoreFailed);
    };
    let mut known = vec![login.login_name.as_str(), &shared.auth.name];
    known.extend(theirs.iter().flatten().map(String::as_str));
    Ok(password::refusal(new, &known))
}

/// Mails a code to the address typed, which proves it.
async fn new_address(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let email = form.text("email").trim().to_owned();
    let typed = |refused: Refusal| Refusal {
        email: email.clone(),
        ..refused
    };
    let refuse = |status, field, why: &str| {
        let refused = refusal(status, FormName::Email, field, why);
        Err(typed(refused))
    };
    let ups = &shared.web_sign_ups;
    if !ups.setup().proven {
        return refuse(
            503,
            None,
            "This site cannot send mail now; try again later.",
        );
    }
    if !is_email(&email) {
        let why = sentence(&SignUpError::Email.to_string());
        return refuse(400, Some("email"), &why);
    }
    let login = prove(
        shared,
        web,
        client,
        visitor,
        FormName::Email,
        form.text("password"),
    )
    .await
    .map_err(typed)?;
    let (account, address) = (login.account, email.clone());
    let owner = shared
        .store
        .call(move |store| store.auth().email_owner(&address))
        .await;
    let Ok(Ok(owner)) = owner else {
        return Ok(Done::Failed);
    };
    if owner == Some(account) {
        return refuse(400, Some("email"), "That is your address already.");
    }
    if let Err(why) = ups.count(&email) {
        return refuse(429, None, why);
    }
    let (key, taken) = (visitor.session.key(), owner.is_some());
    let now = tokio::time::Instant::now();
    let code = match ups.addresses.start(key, taken, &email, now) {
        Ok(Some(code)) => code,
        Ok(None) => {
            return refuse(
                429,
                None,
                "Too many addresses wait for a code; try again later.",
            );
        }
        Err(_) => return Ok(Done::Failed),
    };
    let at = at_host(shared);
    // The page may not say that another account has the address; the mail does.
    let (title, line, code) = if taken {
        let line = format!(
            "Someone, maybe you, asked to use this address for another account{at}. An account \
             has it already, so nothing changes."
        );
        ("another account has this address", line, None)
    } else {
        let line = format!(
            "Type this code on your account page{at} to use this address for your account."
        );
        ("check your new address", line, Some(code))
    };
    let mail = Mail {
        unsubscribe: None,
        to: email.clone(),
        title: title.to_owned(),
        lines: vec![line],
        code,
        link: None,
        unasked: "If it was not you, ignore this mail.".to_owned(),
    };
    if !send(shared, "new-address", Some(account), mail).await {
        ups.addresses.end(&key);
        return refuse(
            503,
            None,
            "The mail with your code could not be sent; try again later.",
        );
    }
    info!(account = %account, "account page: a new address's code is mailed");
    Ok(Done::Said("email-sent"))
}

/// Takes the code of a new address, and tells the one before.
async fn prove_address(
    shared: &Arc<Shared>,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let refuse = |form, field, why: &str| Err(refusal(400, form, field, why));
    let account = visitor.login.account;
    let now = tokio::time::Instant::now();
    let addresses = &shared.web_sign_ups.addresses;
    let email = match addresses.typed(&visitor.session.key(), form.text("code"), now) {
        Typed::Right(_, email) => email,
        Typed::Wrong(0) => {
            let why = "Too many wrong codes; ask for another one.";
            return refuse(FormName::Email, None, why);
        }
        Typed::Wrong(_) => {
            let why = "That is not the code in the mail.";
            return refuse(FormName::EmailProof, Some("code"), why);
        }
        Typed::Gone => {
            let why = "That code no longer works; ask for another one.";
            return refuse(FormName::Email, None, why);
        }
    };
    let by = devices::Changer::of(visitor);
    let set = shared
        .store
        .call(move |store| {
            if !by.may_change(store)? {
                return Err(StoreError::AccountNotFound(account));
            }
            let mut auth = store.auth().by_device(by.device_since);
            auth.set_email(Actor::server(), account, &email)
        })
        .await;
    let before = match set {
        Ok(Ok(before)) => before,
        Ok(Err(StoreError::Auth(AuthRefusal::EmailTaken))) => {
            let why = "Another account has this email address.";
            return refuse(FormName::Email, None, why);
        }
        _ => return Ok(Done::Failed),
    };
    info!(account = %account, "account page: email address changed");
    if let Some(before) = before {
        shared
            .tell(account, News::AddressChanged, Some(before))
            .await;
    }
    Ok(Done::Said("email"))
}

/// Gives the player the name typed.
async fn rename(shared: &Arc<Shared>, visitor: &Visitor, form: &Form) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    let name = form.text("name").trim().to_owned();
    let wanted = name.clone();
    let renamed = match crate::auth::inappropriate(&name) {
        Some(refused) => Err(refused),
        None => {
            let renamed = shared
                .store
                .call(move |store| store.accounts().rename_on_page(account, &wanted))
                .await;
            match renamed {
                Ok(Ok(renamed)) => renamed,
                _ => return Ok(Done::Failed),
            }
        }
    };
    if let Err(refused) = renamed {
        let why = match refused {
            NameRefusal::Taken => "That name is yours already or another player's.",
            refused => name_refused(refused),
        };
        let mut refused = refusal(400, FormName::Name, Some("name"), why);
        refused.typed = name;
        return Err(refused);
    }
    crate::renames::renamed_outside(shared, account, Some(&name));
    info!(account = %account, "account page: name changed");
    Ok(Done::Said("name"))
}

/// Keeps what the player ticked under "Privacy".
async fn show_or_hide(
    shared: &Arc<Shared>,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    let shows = Shows {
        profile: form.get("public_profile").is_some(),
        off_boards: form.get("off_boards").is_some(),
        on_maps: form.get("on_maps").is_some(),
    };
    // A form without that choice, as while maps are off, leaves it as it was.
    let asks_maps = form.get("asks_maps").is_some() && shared.feature_on(Feature::WorldMap);
    let kept = shared
        .store
        .call(move |store| {
            let mut visibility = store.visibility();
            let before = visibility.shows(account)?.on_maps;
            let on_maps = if asks_maps { shows.on_maps } else { before };
            let shows = Shows { on_maps, ..shows };
            visibility.choose(account, shows)?;
            Ok::<_, StoreError>((shows, on_maps != before))
        })
        .await;
    let Ok(Ok((shows, placed))) = kept else {
        return Ok(Done::Failed);
    };
    if placed {
        shared.maps.renew();
    }
    info!(account = %account, ?shows, "account page: what others see changed");
    Ok(Done::Said("privacy"))
}

/// Keeps whether the player agrees to news by mail.
async fn agree(shared: &Arc<Shared>, visitor: &Visitor, form: &Form) -> Result<Done, Refusal> {
    let (account, agrees) = (visitor.login.account, form.get("news").is_some());
    let Ok(key) = new_token() else {
        return Ok(Done::Failed);
    };
    let now = OffsetDateTime::now_utc();
    let kept = shared
        .store
        .call(move |store| store.mailings().agree(account, agrees, &key, now))
        .await;
    if !matches!(kept, Ok(Ok(()))) {
        return Ok(Done::Failed);
    }
    info!(account = %account, agrees, "account page: news by mail");
    Ok(Done::Said(if agrees {
        "news-mail"
    } else {
        "no-news-mail"
    }))
}

/// Takes back what the player allowed the app named.
async fn withdraw(shared: &Arc<Shared>, visitor: &Visitor, form: &Form) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    let app: i64 = form.text("app").parse().unwrap_or_default();
    let ended = shared
        .store
        .call(move |store| store.oauth().withdraw(account, app))
        .await;
    let Ok(Ok(ended)) = ended else {
        return Ok(Done::Failed);
    };
    if ended {
        info!(account = %account, app, "account page: an app withdrawn");
    }
    Ok(Done::Said("withdrawn"))
}

/// The player's data ([`Store::export_for_player`]) as a file.
async fn download(shared: &Arc<Shared>, visitor: &Visitor) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    let read = shared
        .store
        .call(move |store| {
            let export = store.export_for_player(account)?;
            let note = "downloaded by its player on the account page";
            let target = format!("account:{}", account.0);
            crate::admin::audit(store, Actor::server(), "account.export", &target, note)?;
            Ok::<_, StoreError>(export)
        })
        .await;
    let Ok(Ok(export)) = read else {
        return Ok(Done::Failed);
    };
    let Ok(body) = serde_json::to_vec_pretty(&export) else {
        return Ok(Done::Failed);
    };
    let name = export["account"]["display_name"].as_str();
    let name: String = name
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let name = if name.is_empty() {
        account.0.to_string()
    } else {
        name
    };
    info!(account = %account, "account page: data downloaded");
    Ok(Done::Data(body, format!("libretrv-{name}.json")))
}

/// Has the account erased in a week, once its password, its name and its 2FA code are typed.
async fn delete(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    visitor: &Visitor,
    form: &Form,
) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    let typed = form.text("name").trim();
    let with_name = |mut refused: Refusal| {
        refused.typed = typed.to_owned();
        refused
    };
    let read = shared
        .store
        .call(move |store| store.accounts().get(account))
        .await;
    let Ok(Ok(Some(stored))) = read else {
        return Ok(Done::Failed);
    };
    let called = stored
        .display_name
        .as_deref()
        .unwrap_or(&visitor.login.login_name);
    if typed != called {
        let why = format!("Type {called} exactly as it is written.");
        let refused = refusal(400, FormName::Delete, Some("name"), &why);
        return Err(with_name(refused));
    }
    let password = form.text("password");
    prove(shared, web, client, visitor, FormName::Delete, password)
        .await
        .map_err(with_name)?;
    let Ok(method) = shared.second_step(account).await else {
        return Ok(Done::Failed);
    };
    if method.is_some()
        && let Err(why) = shared.check_second_step(account, form.text("code")).await
    {
        let refused = refusal(401, FormName::Delete, Some("code"), why);
        return Err(with_name(refused));
    }
    let asked = shared
        .store
        .call(move |store| store.ask_erasure(account, OffsetDateTime::now_utc()))
        .await;
    match asked {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => {
            let why = "You cannot delete your account while it is under a restriction.";
            let refused = refusal(409, FormName::Delete, None, why);
            return Err(with_name(refused));
        }
        _ => return Ok(Done::Failed),
    }
    info!(account = %account, "account page: the player asked to delete its account");
    shared.tell(account, News::DeletionAsked, None).await;
    Ok(Done::Said("delete-asked"))
}

/// Mails the 2FA code that deleting asks for.
async fn mail_delete_code(shared: &Shared, visitor: &Visitor) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    match shared.second_step(account).await {
        Ok(Some(Method::Email(address))) => {
            let sent = shared.mail_second_step(account, &address).await;
            sent.map_err(|why| Refusal::of_page(429, why))?;
            Ok(Done::Mailed)
        }
        Ok(_) => Ok(Done::Nothing),
        Err(_) => Ok(Done::Failed),
    }
}

/// Calls the deletion off.
async fn keep(shared: &Shared, visitor: &Visitor) -> Result<Done, Refusal> {
    let account = visitor.login.account;
    let kept = shared
        .store
        .call(move |store| store.keep_account(account))
        .await;
    let Ok(Ok(kept)) = kept else {
        return Ok(Done::Failed);
    };
    if kept {
        info!(account = %account, "account page: the player keeps its account");
    }
    Ok(Done::Said("kept"))
}
