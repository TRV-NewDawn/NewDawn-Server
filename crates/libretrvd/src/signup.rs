//! Sign-up by first login, on the AS. In libre mode an AS login is held
//! at a gate, its `AUTH_RESP1` and `AUTH_RESP2` sent and its follow-up in but its session not yet
//! made, while.

use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use libretrv_codec::Message;
use libretrv_codec::generated::exe_103_457 as wire;
use libretrv_store::auth::{AuthRefusal, SignedUp};
use libretrv_store::{AccountId, Actor, NameRefusal, Store, StoreError};
use time::OffsetDateTime;
use tokio::time::{Instant, Interval, MissedTickBehavior};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::auth::{AccountDecision, check_account_id, name_refusal_text};
use crate::identity::{SignUpRules, codes};
use crate::net::{Conn, ConnError};
use crate::post::News;
use crate::server::Shared;
use crate::sessions::{AccountInfo, Reserved};
use crate::two_factor::Method;
use crate::web::devices;
use crate::{protocol, type_name};

/// Wrong codes a login may type before it is ended.
pub(crate) const TRIES: u32 = 5;

/// How long the box waits for each entry (the captured player named itself in 14.3 s).
pub(crate) const ENTRY_WAIT: Duration = Duration::from_secs(300);

/// How long a sign-up waits in the pending queue for an admin's approval.
const APPROVAL_WAIT: Duration = Duration::from_secs(30 * 60);

/// How often a sign-up in the pending queue asks the store whether it was approved.
const APPROVAL_POLL: Duration = Duration::from_secs(2);

/// How long an ended gate keeps the connection, so the client shows the last text rather than a
/// lost connection at once; the client's own close ends it sooner.
const LINGER: Duration = Duration::from_secs(15);

/// Keeps the sign-up of `account` from lapsing while its login, of the ticket of digest `ticket`,
/// waits in the login queue (`crate::queue`), where its player cannot type the code yet. Its time
/// (`auth.signup_window`) starts again now and at every tenth of it, so that most of it is left at
/// the code box. Runs until it is dropped.
pub(crate) async fn keep_waiting(
    shared: &Shared,
    account: AccountId,
    ticket: [u8; 32],
) -> Infallible {
    let window = shared.auth.signup_window;
    let mut again = tokio::time::interval((window / 10_i32).unsigned_abs());
    again.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        again.tick().await;
        let now = OffsetDateTime::now_utc();
        let until = now.saturating_add(window);
        let kept = shared
            .store
            .call(move |store| store.auth().extend_sign_up(account, &ticket, now, until))
            .await;
        if !matches!(kept, Ok(Ok(()))) {
            warn!(%account, "a queued sign-up's time was not extended");
        }
    }
}

/// What holds a login before its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gate {
    /// A provisional login: its code, or in open sign-up its name, completes it.
    SignUp,
    /// A reset ticket: the account's setup code sets the new password.
    Reset,
    /// The ticket was given for a password alone: the account's second step
    /// (`crate::two_factor`).
    TwoFactor,
    /// An account waiting for an admin's approval.
    Approval,
}

/// The gate of a login of `account`, if any, whose ticket is a reset ticket or not (`resets`) and
/// asks for its second step or not (`needs_code`).
pub(crate) fn gate_of(
    store: &mut Store,
    account: AccountId,
    resets: bool,
    needs_code: bool,
) -> Result<Option<Gate>, StoreError> {
    if resets {
        return Ok(Some(Gate::Reset));
    }
    Ok(match store.auth().login_of(account)? {
        Some(login) if login.is_provisional() => Some(Gate::SignUp),
        Some(_) if needs_code && store.auth().two_factor(account)?.is_some() => {
            Some(Gate::TwoFactor)
        }
        Some(login) if !login.approved => Some(Gate::Approval),
        _ => None,
    })
}

/// A login held at a gate: its account, and the session id and RESP1 token it was told.
pub(crate) struct Held {
    pub(crate) gate: Gate,
    pub(crate) account: AccountInfo,
    pub(crate) reserved: Reserved,
}

/// How a gate leaves the name box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameBox {
    /// Closed, or never opened.
    Closed,
    /// Open, and the player was told to type its name there.
    Open,
    /// The player chose its name there.
    Named,
}

/// A passed gate: the account the session is for and how the box stands.
pub(crate) struct Passed {
    pub(crate) account: AccountInfo,
    pub(crate) name_box: NameBox,
}

/// Holds `held` at its gate until it passes; the first login frame (`protocol::login_queue`) is
/// sent first. `Err` ends the login.
pub(crate) async fn pass(
    shared: &Arc<Shared>,
    conn: &mut Conn,
    held: &Held,
    peer: IpAddr,
) -> Result<Passed, ConnError> {
    let connection = held.reserved.id;
    conn.send_frame(&protocol::login_queue(connection)).await?;
    match held.gate {
        Gate::Approval => {
            await_approval(shared, conn, connection, held.account.id).await?;
            Ok(Passed {
                account: held.account.clone(),
                name_box: NameBox::Closed,
            })
        }
        Gate::SignUp => code_box(shared, conn, held).await,
        Gate::Reset => {
            let passed = code_box(shared, conn, held).await?;
            then_two_factor(shared, conn, held, peer).await?;
            Ok(passed)
        }
        Gate::TwoFactor => {
            then_two_factor(shared, conn, held, peer).await?;
            Ok(Passed {
                account: held.account.clone(),
                name_box: NameBox::Closed,
            })
        }
    }
}

/// The text the box opens with, if any.
fn opening(gate: Gate, rules: SignUpRules) -> Option<&'static str> {
    match gate {
        Gate::Reset => {
            Some("Type the reset code you were given in this box to set your new password.")
        }
        Gate::SignUp if rules.open() => None,
        Gate::SignUp => Some("Welcome! Type the code you were given in this box."),
        Gate::TwoFactor | Gate::Approval => None,
    }
}

/// What the player's entry in the box did.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    /// An invite completed the sign-up.
    Joined { approved: bool },
    /// In open sign-up, the name was taken and completed the sign-up.
    Named { name: String, approved: bool },
    /// In open sign-up, the name was refused.
    NameRefused(NameRefusal),
    /// A setup code moved the login onto its account.
    Bound(AccountId),
    /// The reset code set the new password.
    Reset,
    /// No code this gate takes.
    Wrong,
    /// The sign-up or the reset ticket is gone.
    Lapsed,
}

/// The store's side of an entry `typed` in the box of `held`'s gate under `rules` at `now`.
fn enter(
    store: &mut Store,
    gate: Gate,
    account: &AccountInfo,
    typed: &str,
    rules: SignUpRules,
    now: OffsetDateTime,
) -> Result<Entry, StoreError> {
    let code = codes::digest(typed);
    let actor = Actor::server();
    // Only a libre login is held at a gate, and it has a ticket.
    let Some(ticket) = account.ticket else {
        return Ok(Entry::Lapsed);
    };
    if gate == Gate::Reset {
        let Some(code) = code else {
            return Ok(Entry::Wrong);
        };
        let reset = store
            .auth()
            .reset_password(actor, account.id, &ticket, &code, now);
        return refusal_or(reset.map(|()| Entry::Reset));
    }
    let admission = rules.admission();
    if let Some(code) = code {
        let done =
            store
                .auth()
                .complete_sign_up(actor, account.id, &ticket, Some(code), admission, now);
        match done {
            Ok(SignedUp::Created { approved, .. }) => return Ok(Entry::Joined { approved }),
            Ok(SignedUp::SetUp { account }) => return Ok(Entry::Bound(account)),
            // In open sign-up an entry that is no code is the name.
            Err(StoreError::Auth(AuthRefusal::CodeRefused)) if admission.open => {}
            Err(error) => return refusal_or(Err(error)),
        }
    }
    if !admission.open {
        return Ok(Entry::Wrong);
    }
    if let Some(refusal) = crate::auth::inappropriate(typed) {
        return Ok(Entry::NameRefused(refusal));
    }
    let named = store
        .auth()
        .name_open_sign_up(actor, account.id, &ticket, typed, admission, now);
    refusal_or(named.map(|named| match named {
        Ok(approved) => Entry::Named {
            name: typed.to_owned(),
            approved,
        },
        Err(refusal) => Entry::NameRefused(refusal),
    }))
}

/// A store refusal of a code as the entry it makes.
fn refusal_or(done: Result<Entry, StoreError>) -> Result<Entry, StoreError> {
    match done {
        Err(StoreError::Auth(AuthRefusal::CodeRefused | AuthRefusal::CodeRequired)) => {
            Ok(Entry::Wrong)
        }
        Err(StoreError::Auth(AuthRefusal::Lapsed)) => Ok(Entry::Lapsed),
        done => done,
    }
}

/// The box of a [`Gate::SignUp`] or [`Gate::Reset`] login: entries until one passes it.
async fn code_box(shared: &Arc<Shared>, conn: &mut Conn, held: &Held) -> Result<Passed, ConnError> {
    let connection = held.reserved.id;
    conn.send(&protocol::name_prompt(connection)).await?;
    if let Some(text) = opening(held.gate, shared.login_window_rules()) {
        conn.send(&protocol::name_answer(connection, Some(text)))
            .await?;
    }
    let mut keepalive = keepalive(shared);
    let mut wrong = 0;
    loop {
        let entry = tokio::time::timeout(
            ENTRY_WAIT,
            next_entry(conn, &shared.shutdown, &mut keepalive),
        );
        let typed = entry
            .await
            .map_err(|_| ConnError::Ended("nothing was typed in the box in time"))??;
        let (gate, account) = (held.gate, held.account.clone());
        let (rules, now) = (shared.login_window_rules(), OffsetDateTime::now_utc());
        let entered = shared
            .store
            .call(move |store| enter(store, gate, &account, &typed, rules, now))
            .await
            .map_err(|_| ConnError::Ended("the store is gone"))?
            .map_err(|error| {
                warn!(%error, "the store failed at the name box");
                ConnError::Ended("the store failed at the name box")
            })?;
        let account = held.account.id;
        let say = |text: &str| protocol::name_answer(connection, Some(text));
        match entered {
            Entry::Joined { approved: true } => {
                info!(%account, "a sign-up's invite was accepted in the box");
                conn.send(&say("Invite accepted! Now type the name you want in game."))
                    .await?;
                return Ok(Passed {
                    account: held.account.clone(),
                    name_box: NameBox::Open,
                });
            }
            Entry::Joined { approved: false } => {
                info!(%account, "a sign-up's invite was accepted; it waits for approval");
                conn.send(&protocol::name_answer(connection, None)).await?;
                await_approval(shared, conn, connection, account).await?;
                return Ok(Passed {
                    account: held.account.clone(),
                    name_box: NameBox::Closed,
                });
            }
            Entry::Named { name, approved } => {
                info!(%account, approved, "an open sign-up chose its name in the box");
                conn.send(&protocol::name_answer(connection, None)).await?;
                if !approved {
                    await_approval(shared, conn, connection, account).await?;
                }
                let account = AccountInfo {
                    label: Some(name),
                    ..held.account.clone()
                };
                return Ok(Passed {
                    account,
                    name_box: NameBox::Named,
                });
            }
            Entry::NameRefused(refusal) => {
                info!(%account, %refusal, "an open sign-up's name was refused");
                conn.send(&say(name_refusal_text(refusal))).await?;
            }
            Entry::Bound(target) => {
                info!(%account, %target, "a setup code in the box moved the sign-up's login");
                shared.tell(target, News::PasswordByCode, None).await;
                let bound = bind(shared, target, held.account.ticket).await;
                let Some(bound) = bound else {
                    conn.send(&say("This account cannot log in now. Ask your admin."))
                        .await?;
                    return end(shared, conn, "the setup code's account cannot log in").await;
                };
                conn.send(&protocol::name_answer(connection, None)).await?;
                return Ok(Passed {
                    account: bound,
                    name_box: NameBox::Closed,
                });
            }
            Entry::Reset => {
                info!(%account, "a reset code in the box set the new password");
                shared.tell(account, News::PasswordByCode, None).await;
                conn.send(&protocol::name_answer(connection, None)).await?;
                return Ok(Passed {
                    account: held.account.clone(),
                    name_box: NameBox::Closed,
                });
            }
            Entry::Wrong => {
                wrong += 1;
                info!(%account, wrong, "a wrong code in the box");
                if wrong >= TRIES {
                    conn.send(&say("Too many wrong codes. Log in again to try once more."))
                        .await?;
                    return end(shared, conn, "too many wrong codes in the box").await;
                }
                let left = TRIES - wrong;
                let text = format!("That code is not valid. {left} tries left.");
                conn.send(&say(&text)).await?;
            }
            Entry::Lapsed => {
                info!(%account, "the sign-up lapsed at the box");
                conn.send(&say(
                    "Your sign-up took too long. Log in again to start over.",
                ))
                .await?;
                return end(shared, conn, "the sign-up lapsed at the box").await;
            }
        }
    }
}

/// Asks for the second step in the box when `held`'s ticket still needs it, then holds the login
/// for an admin's approval when that is due.
async fn then_two_factor(
    shared: &Arc<Shared>,
    conn: &mut Conn,
    held: &Held,
    peer: IpAddr,
) -> Result<(), ConnError> {
    let (connection, account) = (held.reserved.id, held.account.id);
    let ticket = held.account.ticket.unwrap_or_default();
    let on = shared.two_factor_on();
    let gate = async || {
        let asked = shared.store.call(move |store| {
            let needs = store
                .auth()
                .ticket(&ticket)?
                .is_none_or(|row| row.needs_code);
            gate_of(store, account, false, on && needs)
        });
        match asked.await {
            Ok(Ok(gate)) => Ok(gate),
            _ => Err(ConnError::Ended("the store failed at the code box")),
        }
    };
    if gate().await? == Some(Gate::TwoFactor) {
        two_factor_box(shared, conn, connection, account).await?;
        let proven = shared
            .store
            .call(move |store| store.auth().ticket_proven(&ticket))
            .await;
        if !matches!(proven, Ok(Ok(()))) {
            return Err(ConnError::Ended("the store failed at the code box"));
        }
        let login = shared
            .store
            .call(move |store| store.auth().login_of(account));
        if let Ok(Ok(Some(login))) = login.await {
            devices::signed_in(shared, &login, peer, None, devices::GAME).await;
        }
    }
    if gate().await? == Some(Gate::Approval) {
        await_approval(shared, conn, connection, account).await?;
    }
    Ok(())
}

/// The box until the right code of `account`'s second step is typed.
async fn two_factor_box(
    shared: &Arc<Shared>,
    conn: &mut Conn,
    connection: u64,
    account: AccountId,
) -> Result<(), ConnError> {
    conn.send(&protocol::name_prompt(connection)).await?;
    let method = shared
        .second_step(account)
        .await
        .map_err(|_| ConnError::Ended("the store failed at the code box"))?;
    let opening = match method {
        Some(Method::Email(to)) => match shared.mail_second_step(account, &to).await {
            Ok(()) => "We mailed you a code. Type it in this box.",
            Err(_) => "Your code could not be mailed. Type a recovery code in this box.",
        },
        _ => "Type the code from your authenticator app in this box.",
    };
    let say = |text: &str| protocol::name_answer(connection, Some(text));
    conn.send(&say(opening)).await?;
    let mut keepalive = keepalive(shared);
    let mut wrong = 0;
    loop {
        let entry = next_entry(conn, &shared.shutdown, &mut keepalive);
        let typed = tokio::time::timeout(ENTRY_WAIT, entry)
            .await
            .map_err(|_| ConnError::Ended("nothing was typed in the box in time"))??;
        let Err(why) = shared.check_second_step(account, &typed).await else {
            info!(%account, "the second step was typed in the box");
            return conn.send(&protocol::name_answer(connection, None)).await;
        };
        conn.send(&say(why)).await?;
        wrong += 1;
        if wrong >= TRIES {
            end(shared, conn, "too many wrong codes in the box").await?;
        }
    }
}

/// The session's account once a setup code moved the login onto `target`: checked as any login's
/// account is (`crate::auth::check_account_id`), its other sessions ended. `None` when it may not
/// log in now (denied, or its import needs the relay).
async fn bind(
    shared: &Arc<Shared>,
    target: AccountId,
    ticket: Option<[u8; 32]>,
) -> Option<AccountInfo> {
    let checked = shared
        .store
        .call(move |store| check_account_id(store, target))
        .await;
    let Ok(Ok(AccountDecision::Local(account))) = checked else {
        return None;
    };
    shared
        .registry
        .end_account(target, "its login was set by a setup code");
    Some(AccountInfo { ticket, ..account })
}

/// Ends a gate: keeps the connection until the client closes it or [`LINGER`] passes.
async fn end(shared: &Shared, conn: &mut Conn, why: &'static str) -> Result<Passed, ConnError> {
    let closed = async { while conn.recv().await.is_ok() {} };
    tokio::select! {
        () = shared.shutdown.cancelled() => {}
        _ = tokio::time::timeout(LINGER, closed) => {}
    }
    Err(ConnError::Ended(why))
}

/// What the store says of an account waiting for approval.
enum Approval {
    Waiting,
    Approved,
    Refused,
}

/// Shows the pending queue (seen with the real client: "Waiting for Session" under the loading
/// screen, the box closed) until `account` is approved: the store is asked every [`APPROVAL_POLL`],
/// and once it is the name box can open again.
async fn await_approval(
    shared: &Arc<Shared>,
    conn: &mut Conn,
    connection: u64,
    account: AccountId,
) -> Result<(), ConnError> {
    conn.send(&protocol::pending_queue(connection)).await?;
    info!(%account, "a sign-up waits for an admin's approval");
    let mut keepalive = keepalive(shared);
    let mut poll = tokio::time::interval(APPROVAL_POLL);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let deadline = Instant::now() + APPROVAL_WAIT;
    loop {
        tokio::select! {
            () = shared.shutdown.cancelled() => return Err(ConnError::Ended("trvd is shutting down")),
            () = tokio::time::sleep_until(deadline) => {
                return Err(ConnError::Ended("no admin approved the sign-up in time"));
            }
            _ = keepalive.tick() => conn.send(&protocol::keepalive()).await?,
            _ = poll.tick() => {
                let asked = shared.store.call(move |store| approval_of(store, account)).await;
                match asked {
                    Ok(Ok(Approval::Approved)) => {
                        info!(%account, "the waiting sign-up was approved");
                        return Ok(());
                    }
                    Ok(Ok(Approval::Waiting)) => {}
                    _ => {
                        conn.send(&protocol::login_refused(connection)).await?;
                        return Err(ConnError::Ended("the waiting sign-up was refused"));
                    }
                }
            }
            received = conn.recv() => answer_ping(conn, &received?).await?,
        }
    }
}

fn approval_of(store: &mut Store, account: AccountId) -> Result<Approval, StoreError> {
    let login = store.auth().login_of(account)?;
    Ok(match login {
        Some(login) if !login.allowed => Approval::Refused,
        Some(login) if login.approved => Approval::Approved,
        Some(_) => Approval::Waiting,
        None => Approval::Refused,
    })
}

/// The keepalive cadence of a login at the name box, as after the login (`timeouts.keepalive`).
pub(crate) fn keepalive(shared: &Shared) -> Interval {
    let period = shared.timeouts.keepalive;
    let mut keepalive = tokio::time::interval_at(Instant::now() + period, period);
    keepalive.set_missed_tick_behavior(MissedTickBehavior::Delay);
    keepalive
}

/// Answers `message` if it is an `AUTH_PING`; anything else is skipped.
pub(crate) async fn answer_ping(
    conn: &mut Conn,
    message: &libretrv_codec::RawMessage,
) -> Result<(), ConnError> {
    if message.type_id == wire::AuthPing::TYPE_ID {
        if let Ok(ping) = wire::AuthPing::from_raw_with(message, conn.parse_limits()) {
            conn.send(&protocol::auth_ping_answer(ping.clock.to_f64()))
                .await?;
        }
    } else {
        debug!(message = %type_name(message.type_id), "skipped while the login is held");
    }
    Ok(())
}

/// The next entry typed in the name box: `NM_USERNAME {0: text}` in `AUTH_SESSION_DATA`.
/// Keepalives go out meanwhile and pings are answered, as after the login; anything else is
/// skipped. `cancel` (the session's, or shutdown before there is one) ends the wait.
pub(crate) async fn next_entry(
    conn: &mut Conn,
    cancel: &CancellationToken,
    keepalive: &mut Interval,
) -> Result<String, ConnError> {
    loop {
        let message = tokio::select! {
            () = cancel.cancelled() => return Err(ConnError::Ended("the login ended at the name box")),
            _ = keepalive.tick() => {
                conn.send(&protocol::keepalive()).await?;
                continue;
            }
            received = conn.recv() => received?,
        };
        if message.type_id != wire::AuthSessionData::TYPE_ID {
            answer_ping(conn, &message).await?;
            continue;
        }
        let limits = conn.parse_limits();
        let typed = wire::AuthSessionData::from_raw_with(&message, limits)
            .ok()
            .and_then(|envelope| match envelope.inner_with(limits) {
                Ok(wire::AuthSessionDataInner::NmUsername(name)) => {
                    Some(name.name.expose().clone())
                }
                _ => None,
            });
        match typed {
            Some(typed) => return Ok(typed),
            None => debug!("session data at the name box that is no entry; skipped"),
        }
    }
}

#[cfg(test)]
mod tests {
    use libretrv_store::auth::{CodeKind, NewCode};

    use super::*;
    use crate::config::SignupMode;

    /// While sign-up is open and trvd's web page takes it, a sign-up begun in the login window
    /// before completes with a setup code alone, not with a name or an invite made before.
    #[test]
    fn open_sign_up_on_the_web_takes_only_setup_codes_in_game() {
        let mut store = Store::open_in_memory().unwrap();
        let admin = Actor::Admin { uid: 1000, pid: 1 };
        let veteran = store.accounts().allow(admin, "900000000000301", None);
        let veteran = veteran.unwrap().id;
        let mut code = |kind, account| {
            let text = codes::new_code().unwrap();
            let new = NewCode {
                kind,
                code: codes::digest(&text).unwrap(),
                account,
                uses: 1,
                expires_at: None,
                note: None,
                inviter: None,
                claim: None,
            };
            store.auth().create_code(admin, &new).unwrap();
            text
        };
        let invite = code(CodeKind::Invite, None);
        let setup = code(CodeKind::Setup, Some(veteran));
        let now = OffsetDateTime::now_utc();
        let until = now + time::Duration::minutes(15);
        let hash = crate::identity::password::hash("correct horse").unwrap();
        let begun = store.auth().begin_sign_up("Newbie", &hash, until).unwrap();
        let ticket = [5; 32];
        let issued =
            (store.auth()).issue_ticket(begun.account, &ticket, None, now, until, None, false);
        issued.unwrap();
        let account = AccountInfo {
            id: begun.account,
            label: None,
            ticket: Some(ticket),
        };
        let open = SignUpRules {
            mode: SignupMode::Open,
            approval: false,
        };
        let rules = open.in_login_window(true);
        for typed in ["Zq_Name", &invite] {
            let entry = enter(&mut store, Gate::SignUp, &account, typed, rules, now);
            assert_eq!(entry.unwrap(), Entry::Wrong, "{typed}");
        }
        let held = store.auth().login("Newbie").unwrap().unwrap();
        assert!(held.is_provisional());
        let entry = enter(&mut store, Gate::SignUp, &account, &setup, rules, now);
        assert_eq!(entry.unwrap(), Entry::Bound(veteran));

        // Without that page an open sign-up stays in the game, and an invite's rules never change.
        assert_eq!(open.in_login_window(false), open);
        let invited = SignUpRules {
            mode: SignupMode::Invite,
            approval: true,
        };
        assert_eq!(invited.in_login_window(true), invited);
    }
}
