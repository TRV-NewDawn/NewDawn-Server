//! The club service. Every club request from a player goes through [`Clubs`], one at a time. The
//! book judges it ([`Book::plan`]), its changes go to the store in one transaction and then into
//! the book, and then the clients get the following.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError, RwLockReadGuard};

use libretrv_store::{AccountId, Actor, ClubRecord, StoreError};
use libretrv_world::club_world::{ClubTemplate, ClubZone};
use libretrv_world::clubs::lines::Line;
use libretrv_world::clubs::{
    Ask, Badge, Book, ClubId, ClubRefusal, ClubType, Command, Invitee, ListWay, LogEntry,
    Permission, Plan, Rank, RankWay, SharedClubs, lines,
};
use tokio::sync::mpsc::UnboundedReceiver;
use tracing::{debug, info, warn};

use crate::net::lock;
use crate::protocol::{self, ClubAnswer, clubs as wire};
use crate::server::Shared;
use crate::sessions::Session;
use crate::world::host::{CardTake, FixtureBlueprints, ItemRename};
use crate::world::net_event::{ClubEvent, FixtureEvent};

/// `CLUB_COMMAND` f0 of each `/club` word trvd serves (`FUN_140485b90`).
pub(crate) mod words {
    /// `/club join <club>`.
    pub(crate) const JOIN: i32 = 1;
    /// `/club leave <club>`.
    pub(crate) const LEAVE: i32 = 2;
    /// `/club new <name>`.
    pub(crate) const NEW: i32 = 3;
    /// `/club invite <player> <club>`.
    pub(crate) const INVITE: i32 = 4;
    /// `/club acceptinvite <club>`.
    pub(crate) const ACCEPT_INVITE: i32 = 5;
    /// `/club promote <player> <club>`.
    pub(crate) const PROMOTE: i32 = 6;
    /// `/club demote <player> <club>`.
    pub(crate) const DEMOTE: i32 = 7;
    /// `/club kick <player> <club>`.
    pub(crate) const KICK: i32 = 8;
    /// `/club joinbyid <id>`.
    pub(crate) const JOIN_BY_ID: i32 = 11;
    /// `/club setrankname "<club>" <rank> "<name>"` (`FUN_140484a20`: the client sends the
    /// rank's number, and only for an account of privilege 1000 or more, `FUN_140485b90`).
    pub(crate) const SET_RANK_NAME: i32 = 14;
    /// `/club addrankpermissions "<club>" <rank> <permissions>`.
    pub(crate) const ADD_RANK_PERMISSIONS: i32 = 15;
    /// `/club removerankpermissions "<club>" <rank> <permissions>`.
    pub(crate) const REMOVE_RANK_PERMISSIONS: i32 = 16;
    /// `/club clearrankpermissions "<club>" <rank>`.
    pub(crate) const CLEAR_RANK_PERMISSIONS: i32 = 17;
    /// `/club block <club> <player>`.
    pub(crate) const BLOCK: i32 = 18;
    /// `/club unblock <club> <player>`.
    pub(crate) const UNBLOCK: i32 = 19;
}

/// The club service of a server: the one book and the gate its requests pass one at a time.
pub(crate) struct Clubs {
    book: SharedClubs,
    gate: tokio::sync::Mutex<()>,
    /// The sessions whose first world entry re-sent their clubs to the other members.
    entered: Mutex<BTreeSet<u64>>,
}

impl Clubs {
    /// The service of `book`, loaded from the store at startup.
    pub(crate) fn new(book: SharedClubs) -> Self {
        Self {
            book,
            gate: tokio::sync::Mutex::new(()),
            entered: Mutex::new(BTreeSet::new()),
        }
    }

    pub(crate) fn read(&self) -> RwLockReadGuard<'_, Book> {
        self.book.read().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a request named, for `{0}` of its line: the club and the player as typed.
#[derive(Debug, Default, Clone)]
struct Named {
    club: String,
    player: String,
}

impl Named {
    fn club(club: &str) -> Self {
        Self {
            club: club.to_owned(),
            ..Self::default()
        }
    }

    /// `<player> <club>` as most words have them.
    fn player_first(rest: &str) -> Self {
        let (player, club) = first_word(rest);
        Self {
            club: unquote(club),
            player: unquote(player),
        }
    }

    /// `{0}` of `refusal`'s line: the player for the lines about a player, the cooldown's seconds,
    /// else the club.
    fn argument(&self, refusal: ClubRefusal, book: &Book) -> String {
        use ClubRefusal as R;
        match refusal {
            R::TargetNotFound
            | R::TargetOffline
            | R::TargetUndisturbed
            | R::TargetIgnores
            | R::TargetNotMember
            | R::AlreadyMember
            | R::AlreadyRank
            | R::Blocked => self.player.clone(),
            R::Cooldown => book.data().invite_cooldown_s.to_string(),
            _ => self.club.clone(),
        }
    }
}

/// The online accounts (their world login done) and their sessions.
fn online(shared: &Shared) -> BTreeMap<AccountId, Arc<Session>> {
    let sessions = shared.registry.in_world_sessions().into_iter();
    sessions.map(|s| (s.account.id, s)).collect()
}

/// A name as typed: quotes around it taken off.
fn unquote(name: &str) -> String {
    name.trim().trim_matches('"').trim().to_owned()
}

/// `rest` as `<first word> <the rest>`.
fn first_word(rest: &str) -> (&str, &str) {
    rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
}

/// The member of `club` whose shown name is `name`, without regard to case.
fn member_named(book: &Book, club: ClubId, name: &str) -> Option<AccountId> {
    let members = &book.club(club)?.members;
    let named = |&(&account, member): &(&AccountId, &libretrv_world::clubs::Member)| {
        protocol::account_name(member.name.as_deref(), account.0).eq_ignore_ascii_case(name)
    };
    members.iter().find(named).map(|(&account, _)| account)
}

/// The shown name of `club`'s member `account`, empty for none.
fn member_name(book: &Book, club: ClubId, account: AccountId) -> String {
    let member = book.club(club).and_then(|club| club.members.get(&account));
    member.map_or_else(String::new, |member| {
        protocol::account_name(member.name.as_deref(), account.0)
    })
}

/// `"<club>" <rank> <permissions>` of `/club add|remove|clearrankpermissions`: the club, the rank
/// as typed and each permission's id, by id or name (an unknown one as 255, which the book
/// refuses).
fn rank_list(rest: &str) -> (String, Option<u8>, Vec<u8>) {
    let rest = rest.trim();
    let (club, after) = match rest.strip_prefix('"').and_then(|r| r.split_once('"')) {
        Some((club, after)) => (club, after),
        None => first_word(rest),
    };
    let (rank, permissions) = first_word(after.trim());
    let permissions = permissions.split(|c: char| c.is_whitespace() || c == ',');
    let permissions = (permissions.filter(|p| !p.is_empty()))
        .map(|p| Permission::parse(p).map_or(u8::MAX, Permission::id));
    (unquote(club), rank.parse().ok(), permissions.collect())
}

/// `"<club>" <rank> "<name>"` of `/club setrankname`, as the client rebuilds it
/// (`FUN_140484a20`): the club, the rank's number (none for a word that is no number) and the name.
fn rank_name(rest: &str) -> (String, Option<u8>, String) {
    let rest = rest.trim();
    let (club, after) = match rest.strip_prefix('"').and_then(|r| r.split_once('"')) {
        Some((club, after)) => (club, after),
        None => first_word(rest),
    };
    let (rank, name) = first_word(after.trim());
    (unquote(club), rank.parse().ok(), unquote(name))
}

/// How `/club <word>` is typed, for one about a player that lacks the player or the club.
fn how_to(word: i32, named: &Named) -> Option<&'static str> {
    let key = match word {
        words::INVITE => "$PlayerCommand_Club_Invite_HowTo",
        words::PROMOTE => "$PlayerCommand_Club_Promote_HowTo",
        words::DEMOTE => "$PlayerCommand_Club_Demote_HowTo",
        words::KICK => "$PlayerCommand_Club_Kick_HowTo",
        words::BLOCK | words::UNBLOCK => "$PlayerCommand_Club_Block_HowTo",
        _ => return None,
    };
    (named.player.is_empty() || named.club.is_empty()).then_some(key)
}

/// A `CLUB_COMMAND` of `session`'s player: `/club <word> <rest>`.
pub(crate) async fn command(shared: &Arc<Shared>, session: &Arc<Session>, word: i32, rest: &str) {
    let account = session.account.id;
    let rest = rest.trim();
    let found =
        |name: &str| (shared.clubs.read().find(account, name)).ok_or(ClubRefusal::NoSuchClub);
    let (asked, ask, named): (Result<Command, ClubRefusal>, Ask, Named) = match word {
        words::JOIN | words::ACCEPT_INVITE => {
            let named = Named::club(&unquote(rest));
            let club = found(&named.club);
            (
                club.map(|club| Command::Accept { club }),
                Ask::Accept,
                named,
            )
        }
        words::JOIN_BY_ID => {
            // An id that is no number names no club: the book refuses club 0.
            let club = ClubId(rest.parse().unwrap_or_default());
            (Ok(Command::Accept { club }), Ask::Accept, Named::club(rest))
        }
        words::LEAVE => {
            let named = Named::club(&unquote(rest));
            let club = found(&named.club);
            (club.map(|club| Command::Leave { club }), Ask::Leave, named)
        }
        words::NEW => return create(shared, session, None, &unquote(rest)).await,
        words::INVITE => {
            let named = Named::player_first(rest);
            let target = invitee(shared, account, &named.player).await;
            let club = found(&named.club);
            (
                club.map(|club| Command::Invite { club, target }),
                Ask::Invite,
                named,
            )
        }
        words::PROMOTE | words::DEMOTE | words::KICK => {
            let named = Named::player_first(rest);
            let asked = found(&named.club).and_then(|club| {
                let book = shared.clubs.read();
                let target =
                    member_named(&book, club, &named.player).ok_or(ClubRefusal::TargetNotMember)?;
                Ok(match word {
                    words::KICK => Command::Kick { club, target },
                    up => {
                        let way = if up == words::PROMOTE {
                            RankWay::Promote
                        } else {
                            RankWay::Demote
                        };
                        Command::SetRank {
                            club,
                            target,
                            rank: None,
                            way,
                        }
                    }
                })
            });
            let ask = match word {
                words::KICK => Ask::Kick,
                words::PROMOTE => Ask::SetRank(RankWay::Promote),
                _ => Ask::SetRank(RankWay::Demote),
            };
            (asked, ask, named)
        }
        words::ADD_RANK_PERMISSIONS
        | words::REMOVE_RANK_PERMISSIONS
        | words::CLEAR_RANK_PERMISSIONS => {
            let (club, rank, permissions) = rank_list(rest);
            let way = match word {
                words::ADD_RANK_PERMISSIONS => ListWay::Add,
                words::REMOVE_RANK_PERMISSIONS => ListWay::Remove,
                _ => ListWay::Clear,
            };
            let named = Named::club(&club);
            let asked = found(&club).map(|club| Command::RankPermissions {
                club,
                // A rank that is no number: 255, which the book refuses as no rank.
                rank: rank.unwrap_or(u8::MAX),
                permissions,
                way,
            });
            (asked, Ask::RankPermissions, named)
        }
        words::SET_RANK_NAME => {
            let (club, rank, name) = rank_name(rest);
            let named = Named::club(&club);
            let asked = found(&club).map(|club| Command::SetRankName {
                club,
                // A rank that is no number: 255, which the book refuses as no rank.
                rank: rank.unwrap_or(u8::MAX),
                name: Some(name),
            });
            (asked, Ask::RankName, named)
        }
        words::BLOCK | words::UNBLOCK => {
            let (club, player) = rest.rsplit_once(char::is_whitespace).unwrap_or(("", rest));
            let named = Named {
                club: unquote(club),
                player: unquote(player),
            };
            let target = account_named(shared, &named.player).await;
            let asked = found(&named.club).and_then(|club| {
                let target = target.ok_or(ClubRefusal::TargetNotFound)?;
                Ok(if word == words::BLOCK {
                    Command::Block { club, target }
                } else {
                    Command::Unblock { club, target }
                })
            });
            (asked, Ask::Other, named)
        }
        other => {
            debug!(word = other, "a /club word trvd does not serve; refused");
            (Err(ClubRefusal::Unsupported), Ask::Other, Named::club(rest))
        }
    };
    if let Some(key) = how_to(word, &named) {
        return answer(shared, session, ask, &[Line::bare(key)]);
    }
    match asked {
        Ok(asked) => ask_book(shared, session, asked, &named, Loud::Yes).await,
        // A club named by name that names none: the plain "does not exist" line.
        Err(ClubRefusal::NoSuchClub) => {
            refuse(shared, session, ClubRefusal::NoSuchClub, Ask::Other, &named);
        }
        Err(refusal) => refuse(shared, session, refusal, ask, &named),
    }
}

/// A club window event of `session`'s player.
pub(crate) async fn window_event(shared: &Arc<Shared>, session: &Arc<Session>, event: ClubEvent) {
    use ClubEvent as E;
    let club_of = |id: i64| ClubId(id);
    let target_of = |id: i64| AccountId(id);
    // A rank or permission past a u8 as 255, which the book refuses.
    let small = |n: i64| u8::try_from(n).unwrap_or(u8::MAX);
    let (asked, loud) = match event {
        E::ShowLast(club) => (
            Command::ShowLast {
                club: club_of(club),
            },
            Loud::No,
        ),
        E::ShowEarlier(club) => (
            Command::ShowEarlier {
                club: club_of(club),
            },
            Loud::No,
        ),
        E::Invite(club, player) => {
            let target = invitee(shared, session.account.id, &player).await;
            let command = Command::Invite {
                club: club_of(club),
                target,
            };
            let named = Named {
                club: club_name(shared, club_of(club)),
                player,
            };
            return ask_book(shared, session, command, &named, Loud::Yes).await;
        }
        E::Kick(club, member) => {
            let (club, target) = (club_of(club), target_of(member));
            (Command::Kick { club, target }, Loud::Yes)
        }
        E::Leave(club) => (
            Command::Leave {
                club: club_of(club),
            },
            Loud::Yes,
        ),
        E::Disband(club) => (
            Command::Disband {
                club: club_of(club),
            },
            Loud::Yes,
        ),
        E::Rename(club, name) => (
            Command::Rename {
                club: club_of(club),
                name,
            },
            Loud::Yes,
        ),
        E::MakePrimary(club) => {
            let club = (club != 0).then(|| club_of(club));
            (Command::MakePrimary { club }, Loud::Yes)
        }
        E::Promote(club, member, rank) | E::Demote(club, member, rank) => {
            let way = if matches!(event, E::Promote(..)) {
                RankWay::Promote
            } else {
                RankWay::Demote
            };
            let (club, target, rank) = (club_of(club), target_of(member), Some(small(rank)));
            (
                Command::SetRank {
                    club,
                    target,
                    rank,
                    way,
                },
                Loud::Yes,
            )
        }
        E::SetMotd(club, text) => (
            Command::SetMotd {
                club: club_of(club),
                text,
            },
            Loud::Yes,
        ),
        E::SetJoinChat(club, on) => (
            Command::SetJoinChat {
                club: club_of(club),
                on,
            },
            Loud::No,
        ),
        E::SetRankPermission(club, rank, permission, on) => {
            let (rank, permission) = (small(rank), small(permission));
            let club = club_of(club);
            (
                Command::SetRankPermission {
                    club,
                    rank,
                    permission,
                    on,
                },
                Loud::Yes,
            )
        }
        E::ResetRankPermission(club, rank) => {
            let (club, rank) = (club_of(club), small(rank));
            (Command::ResetRankPermissions { club, rank }, Loud::Yes)
        }
        E::RestrictZone(club, zone, mask, level) => {
            let club = club_of(club);
            let asked = Command::RestrictZone {
                club,
                zone,
                mask,
                level,
            };
            (asked, Loud::Yes)
        }
        E::SetZoneDamageable(club, zone, on) => {
            let club = club_of(club);
            (Command::SetZoneDamageable { club, zone, on }, Loud::Yes)
        }
        E::SetZoneRestrictType(club, zone, by_account) => {
            let club = club_of(club);
            let asked = Command::SetZoneRestrictType {
                club,
                zone,
                by_account,
            };
            (asked, Loud::Yes)
        }
        E::SetZoneRestrictPlayer(club, zone, account, on) => {
            let (club, target) = (club_of(club), target_of(account));
            let asked = Command::SetZoneBuilder {
                club,
                zone,
                target,
                on,
            };
            (asked, Loud::Yes)
        }
        E::SetFixtureAutoPay(club, on) => {
            let club = club_of(club);
            (Command::SetFixtureAutoPay { club, on }, Loud::Yes)
        }
        E::SetHqAllowed(club, allowed) => {
            let club = club_of(club);
            (Command::SetHqAllowed { club, allowed }, Loud::Yes)
        }
        E::HqStatus(club) => (
            Command::HqStatus {
                club: club_of(club),
            },
            Loud::Yes,
        ),
        E::SetWorldTextId(club, text) => (
            Command::SetWorldTextId {
                club: club_of(club),
                text,
            },
            Loud::Yes,
        ),
    };
    if let Command::RestrictZone { club, .. }
    | Command::SetZoneDamageable { club, .. }
    | Command::SetZoneRestrictType { club, .. }
    | Command::SetZoneBuilder { club, .. } = asked
        && standing_in(shared, session) != Some(club)
    {
        let named = Named::club(&club_name(shared, club));
        return refuse(
            shared,
            session,
            ClubRefusal::NotClubWorld,
            asked.ask(),
            &named,
        );
    }
    if let Command::SetMotd { text, .. } = &asked
        && crate::chat::refuses_link(shared, session, text, true)
    {
        return;
    }
    let named = named_of(shared, &asked);
    ask_book(shared, session, asked, &named, loud).await;
}

/// The club whose world `session`'s player stands in, if it is one's: a zone request names its own
/// world's club (`FUN_14022d220`), and is refused anywhere else.
fn standing_in(shared: &Shared, session: &Session) -> Option<ClubId> {
    let world = session.assignment().world;
    let served = shared.worlds.all();
    served
        .into_iter()
        .find(|instance| instance.world.id == world)?
        .club
}

/// The name of `club`, empty for none.
fn club_name(shared: &Shared, club: ClubId) -> String {
    let book = shared.clubs.read();
    book.club(club)
        .map(|club| club.name.clone())
        .unwrap_or_default()
}

/// What a window event's command names, for its line: the club's name and the member's.
fn named_of(shared: &Shared, command: &Command) -> Named {
    let (club, target) = match command {
        Command::Kick { club, target }
        | Command::SetRank { club, target, .. }
        | Command::SetZoneBuilder { club, target, .. } => (*club, Some(*target)),
        Command::Leave { club }
        | Command::Disband { club }
        | Command::Rename { club, .. }
        | Command::ShowLast { club }
        | Command::ShowEarlier { club }
        | Command::SetMotd { club, .. }
        | Command::SetJoinChat { club, .. }
        | Command::SetRankPermission { club, .. }
        | Command::ResetRankPermissions { club, .. }
        | Command::RestrictZone { club, .. }
        | Command::SetZoneDamageable { club, .. }
        | Command::SetZoneRestrictType { club, .. }
        | Command::SetFixtureAutoPay { club, .. }
        | Command::SetHqAllowed { club, .. }
        | Command::HqStatus { club }
        | Command::MakePrimary { club: Some(club) } => (*club, None),
        _ => return Named::default(),
    };
    let player = target.map(|target| member_name(&shared.clubs.read(), club, target));
    Named {
        club: club_name(shared, club),
        player: player.unwrap_or_default(),
    }
}

/// Whether a refusal is answered with its line: the order and join-chat events answer nothing,
/// and the accept's own `AddToDisplayPriorityList` may come before
/// the accept is done.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Loud {
    Yes,
    No,
}

/// Makes a club named `name` with the Club Card `card` that `session`'s player used, or with
/// `None` (`/club new`) the first Club Card or Vault Club Card of its bag; the card's type is the
/// club's. The card is taken only once the store holds the club.
pub(crate) async fn create(
    shared: &Arc<Shared>,
    session: &Arc<Session>,
    card: Option<i64>,
    name: &str,
) {
    let clubs = &shared.clubs;
    let _gate = clubs.gate.lock().await;
    let account = session.account.id;
    let named = Named::club(name.trim());
    let host = shared.host_of(account);
    // A used card waits on the bar while its name is judged.
    let held = host.call_world(move |_, world| {
        let held = world.club_card(account, card);
        if let (Some(item), Some(_)) = (card, held) {
            world.club_card_to_escrow(account, item);
        }
        held
    });
    let held = held.await.ok().flatten();
    let escrowed = card.filter(|_| held.is_some());
    let back = |returned: bool| {
        if let Some(item) = escrowed {
            let account = session.account.id;
            let posted = shared
                .host_of(account)
                .post_world(move |_, world| world.club_card_from_escrow(account, item, returned));
            if !posted {
                debug!("a Club Card's wait found no world thread");
            }
        }
    };
    let command = Command::Create {
        name: name.to_owned(),
        card: held.map(|(_, kind)| kind),
        by_card: card.is_some(),
    };
    let ask = command.ask();
    // A refusal, then the card back in the bag.
    let refused = |refusal: ClubRefusal| {
        refuse(shared, session, refusal, ask, &named);
        back(true);
    };
    let planned = clubs
        .read()
        .plan(account, command, crate::travel::unix_now());
    let plan = match (planned, held) {
        (Ok(plan), Some(_)) if plan.create.is_some() => plan,
        (Err(refusal), _) => return refused(refusal),
        _ => return refused(ClubRefusal::NoCard),
    };
    let (Some(new), Some((item, _))) = (plan.create.clone(), held) else {
        return;
    };
    let made = host
        .call_world(move |store, world| world.create_with_club_card(store, account, item, &new));
    let record = match made.await {
        Ok(CardTake::Made(record)) => *record,
        Ok(CardTake::NameTaken) => return refused(ClubRefusal::NameTaken),
        Ok(CardTake::NoCard) => return refused(ClubRefusal::NoCard),
        Ok(CardTake::Failed) | Err(_) => {
            warn!("a club could not be stored; refused");
            let failed = Line::with(lines::failed(ask), named.club.clone());
            answer(shared, session, ask, &[failed]);
            return back(true);
        }
    };
    founded(shared, session, record, plan, ask).await;
    back(false);
}

/// The making of a club of `kind` named `name` that is paid in the club window. It is answered as
/// a Club Card's.
fn purchase(kind: ClubType, name: &str) -> Command {
    Command::Create {
        name: name.to_owned(),
        card: Some(kind),
        by_card: true,
    }
}

/// Whether `account` may make a club of `kind` named `name` now, its flux aside. Nothing is kept
/// for it: [`buy`] judges anew.
pub(crate) fn judge(shared: &Shared, account: AccountId, kind: ClubType, name: &str) -> ClubAnswer {
    let now = crate::travel::unix_now();
    let planned = shared.clubs.read().plan(account, purchase(kind, name), now);
    planned.map_or_else(ClubAnswer::from, |_| ClubAnswer::Fine)
}

/// Makes a club of `kind` named `name` for `session`'s player, for its price in flux. What the
/// client says counts for nothing but these two: the price is the server's own, and the flux is
/// taken from what the server knows the player to hold, in the commit that stores the club.
pub(crate) async fn buy(
    shared: &Arc<Shared>,
    session: &Arc<Session>,
    kind: ClubType,
    name: &str,
) -> ClubAnswer {
    let clubs = &shared.clubs;
    let _gate = clubs.gate.lock().await;
    let account = session.account.id;
    let command = purchase(kind, name);
    let ask = command.ask();
    let (planned, price) = {
        let book = clubs.read();
        let planned = book.plan(account, command, crate::travel::unix_now());
        (planned, book.data().prices.of(kind))
    };
    let plan = match planned {
        Ok(plan) => plan,
        Err(refusal) => {
            shared.telemetry.refused(&refusal);
            info!(%account, %refusal, "club purchase refused");
            return refusal.into();
        }
    };
    let Some(new) = plan.create.clone() else {
        return ClubAnswer::Failed;
    };
    let host = shared.host_of(account);
    let made =
        host.call_world(move |store, world| world.create_with_flux(store, account, price, &new));
    let record = match made.await {
        Ok(CardTake::Made(record)) => *record,
        Ok(CardTake::NameTaken) => return ClubAnswer::NameTaken,
        Ok(CardTake::NoCard) => {
            info!(%account, price, "club purchase refused: too little flux");
            return ClubAnswer::NoFlux;
        }
        Ok(CardTake::Failed) | Err(_) => {
            warn!("a bought club could not be stored; refused");
            return ClubAnswer::Failed;
        }
    };
    info!(%account, price, "club bought");
    founded(shared, session, record, plan, ask).await;
    ClubAnswer::Fine
}

/// Takes the stored new club `record` of `plan` into the book, writes its log's first entries and
/// tells the clients. The caller holds the gate.
async fn founded(
    shared: &Arc<Shared>,
    session: &Session,
    record: ClubRecord,
    mut plan: Plan,
    ask: Ask,
) {
    let clubs = &shared.clubs;
    let account = session.account.id;
    let club = record.club.id;
    clubs
        .book
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(record);
    plan.touched.insert(club);
    // Its log's first entries and the maker's join event (libretrv_world::clubs module `log`).
    let made = clubs
        .read()
        .plan_created(club, account, crate::travel::unix_now());
    if let Ok(made) = made {
        match write(shared, Actor::server(), &made).await {
            Ok(()) => {
                plan.changes.extend(made.changes);
                plan.events.extend(made.events);
            }
            Err(error) => warn!(%error, "a new club's log could not be stored"),
        }
    }
    info!(account = %account, %club, "club created");
    done(shared, session, &plan, ask);
}

/// What a world host asks of the club service ([`serve_posts`]).
#[derive(Debug)]
pub(crate) enum ClubPost {
    /// Entries for `club`'s log (`WorldHost::club_log`).
    Log {
        club: ClubId,
        entries: Vec<LogEntry>,
    },
    /// `amount` experience that `by`'s player earned for `club`.
    Experience {
        club: ClubId,
        by: AccountId,
        amount: i64,
    },
    /// `club`'s state again to its online members: a change the book took outside the club
    /// service (`WorldHost::rally_changed`, its heroes' f20).
    State { club: ClubId },
}

/// Carries out the world hosts' club posts one at a time, until trvd shuts down.
pub(crate) fn serve_posts(shared: &Arc<Shared>, mut posts: UnboundedReceiver<ClubPost>) {
    let served = Arc::clone(shared);
    shared.tracker.spawn(async move {
        loop {
            let post = tokio::select! {
                () = served.shutdown.cancelled() => break,
                post = posts.recv() => post,
            };
            match post {
                None => break,
                Some(ClubPost::Log { club, entries }) => {
                    log(&served, club, entries).await;
                }
                Some(ClubPost::Experience { club, by, amount }) => {
                    experience(&served, club, by, amount).await;
                }
                Some(ClubPost::State { club }) => {
                    send_state(&served, &online(&served), club, |_| true);
                }
            }
        }
    });
}

/// Writes and tells a plan that `make` makes of the book through the gate, outside a player's
/// request: the plan when it went through.
async fn planned(
    shared: &Arc<Shared>,
    make: impl FnOnce(&Book) -> Result<Plan, ClubRefusal>,
) -> Option<Plan> {
    let clubs = &shared.clubs;
    let _gate = clubs.gate.lock().await;
    let made = make(&clubs.read());
    let plan = match made {
        Ok(plan) => plan,
        Err(refusal) => {
            debug!(%refusal, "a club post refused");
            return None;
        }
    };
    if let Err(error) = write(shared, Actor::server(), &plan).await {
        warn!(%error, "a club post could not be stored; dropped");
        return None;
    }
    if !plan.changes.is_empty() {
        clubs
            .book
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .apply(&plan);
        tell(shared, &plan);
    }
    Some(plan)
}

/// Logs `entries` in `club`'s log, its state told to its online members: the log API outside a
/// club request (`libretrv_world::clubs` module `log`). Whether they were stored.
pub(crate) async fn log(shared: &Arc<Shared>, club: ClubId, entries: Vec<LogEntry>) -> bool {
    let now = crate::travel::unix_now();
    for entry in &entries {
        let actor = AccountId(entry.actor);
        if let Some(session) = shared.registry.in_world(actor) {
            let mut book = (shared.clubs.book.write()).unwrap_or_else(PoisonError::into_inner);
            book.name_logged(club, actor, session.label());
        }
    }
    planned(shared, |book| book.plan_log(club, entries, now))
        .await
        .is_some()
}

/// Gives `club` `amount` experience that `by`'s player earned, within the club's day's cap
/// (`libretrv_world::clubs` module `xp`): its gain counted on the player (metric 50) and told it.
/// The experience gained.
pub(crate) async fn experience(
    shared: &Arc<Shared>,
    club: ClubId,
    by: AccountId,
    amount: i64,
) -> i64 {
    let now = crate::tower::now_ms();
    let mut gained = 0;
    let made = planned(shared, |book| {
        let (plan, gain) = book.plan_experience(club, Some(by), amount, now)?;
        gained = gain;
        Ok(plan)
    })
    .await;
    if made.is_none() || gained == 0 {
        return 0;
    }
    info!(account = %by, %club, gained, "club experience earned");
    let host = shared.host_of(by);
    if !host.post_world(move |_, world| world.count_club_experience(by, gained)) {
        debug!("a club experience count found no world thread");
    }
    if let Some(session) = shared.registry.in_world(by) {
        let args = [gained.to_string(), club_name(shared, club)];
        session.post_line(wire::club_answer(session.id, GRANT_LINE, &args));
    }
    gained
}

/// The line of experience earned for a club (the install's "You earned {0} club experience
/// for {1}.").
const GRANT_LINE: &str = "$GrantClubActivityXp";

/// Who `name` names for an invite by `asker`: an online account of that name without regard to
/// case, if it wants to be asked, else whether any account holds it.
async fn invitee(shared: &Shared, asker: AccountId, name: &str) -> Invitee {
    let named = |label: Option<&str>, id: AccountId| {
        protocol::account_name(label, id.0).eq_ignore_ascii_case(name)
    };
    let sessions = shared.registry.in_world_sessions();
    let found = (sessions.into_iter()).find(|s| named(s.label(), s.account.id));
    if let Some(session) = found {
        let account = session.account.id;
        let name = session.label().map(str::to_owned);
        return if crate::friends::ignores(&session, asker) {
            Invitee::Ignoring
        } else if session.dnd() {
            Invitee::Undisturbed
        } else {
            Invitee::Online { account, name }
        };
    }
    if account_named(shared, name).await.is_some() {
        Invitee::Offline
    } else {
        Invitee::Unknown
    }
}

/// The account whose shown name is `name`, without regard to case, online or not.
async fn account_named(shared: &Shared, name: &str) -> Option<AccountId> {
    let name = name.to_owned();
    shared
        .store
        .call(move |store| {
            let accounts = store.accounts().list().unwrap_or_default();
            let named = |a: &&libretrv_store::Account| {
                protocol::account_name(a.display_name.as_deref(), a.id.0)
                    .eq_ignore_ascii_case(&name)
            };
            accounts.iter().find(named).map(|account| account.id)
        })
        .await
        .ok()
        .flatten()
}

/// The invite prompt's answer, `CLUB_INVITE_ACCEPT` (`accept`) or `CLUB_INVITE_DECLINE`, with its
/// two fields: the club is whichever names a club `session`'s player is invited to.
/// A decline starts no invite cooldown.
pub(crate) async fn invite_answer(
    shared: &Arc<Shared>,
    session: &Arc<Session>,
    accept: bool,
    fields: [Option<i64>; 2],
) {
    let account = session.account.id;
    let club = {
        let book = shared.clubs.read();
        let invited = |club: ClubId| {
            let standing = book.standing(club, account);
            standing.is_some_and(|standing| standing.rank == Rank::INVITED)
        };
        fields
            .into_iter()
            .flatten()
            .map(ClubId)
            .find(|&club| invited(club))
    };
    let Some(club) = club else {
        debug!("an invite answer naming no club the player is invited to; refused");
        let refusal = ClubRefusal::NotInvited;
        return refuse(shared, session, refusal, Ask::Accept, &Named::default());
    };
    let named = Named::club(&club_name(shared, club));
    let asked = if accept {
        Command::Accept { club }
    } else {
        Command::Decline { club }
    };
    ask_book(shared, session, asked, &named, Loud::Yes).await;
}

/// Renames `club` to `name` with `session`'s player's Club Rename Tag `item` (`ResetName (i64
/// club, string name)` on the tag's 0x2EC). It is the book's plan of the Master's rename, as
/// the club window's own `Rename` plans it. It is stored with the tag's take in one commit
/// (`crate::world::host::WorldHost::rename_club_with_tag`), then the clients are told.
pub(crate) async fn rename_with_tag(
    shared: &Arc<Shared>,
    session: &Arc<Session>,
    item: i64,
    club: i64,
    name: &str,
) {
    use crate::world::net_event as ev;
    let clubs = &shared.clubs;
    let _gate = clubs.gate.lock().await;
    let account = session.account.id;
    let host = shared.host_of(account);
    let answer = |code: i32| {
        let params = [ev::Param::Int(code.into())];
        let component = ev::CLUB_RENAMER_COMPONENT;
        let posted =
            host.post_world(move |_, world| world.rename_answer(account, item, component, &params));
        if !posted {
            debug!("a Club Rename Tag's answer found no world thread");
        }
    };
    let command = Command::Rename {
        club: ClubId(club),
        name: name.trim().to_owned(),
    };
    let ask = command.ask();
    let planned = clubs
        .read()
        .plan(account, command, crate::travel::unix_now());
    let mut plan = match planned {
        Ok(plan) => plan,
        Err(refusal) => {
            shared.telemetry.refused(&refusal);
            info!(account = %account, %refusal, "a Club Rename Tag's rename refused");
            return answer(match refusal {
                ClubRefusal::NameTaken => ev::CLUB_RENAME_NAME_TAKEN,
                ClubRefusal::BadName => ev::CLUB_RENAME_BAD_NAME,
                _ => ev::CLUB_RENAME_FAILED,
            });
        }
    };
    let (by, changes) = (plan.by, plan.changes.clone());
    let taken = host.call_world(move |store, world| {
        world.rename_club_with_tag(store, account, item, by, &changes)
    });
    match taken.await {
        Ok(ItemRename::Done) => {}
        Ok(ItemRename::NoItem) => {
            return debug!("a Club Rename Tag's rename with no tag in the bag; ignored");
        }
        Ok(ItemRename::NameTaken) => {
            shared.telemetry.refused(&ClubRefusal::NameTaken);
            return answer(ev::CLUB_RENAME_NAME_TAKEN);
        }
        Ok(ItemRename::Refused(_) | ItemRename::Failed) | Err(_) => {
            return answer(ev::CLUB_RENAME_FAILED);
        }
    }
    info!(account = %account, club, "club renamed with a Club Rename Tag");
    plan.lines.clear();
    done(shared, session, &plan, ask);
}

/// `account`'s player now goes by `name` (`None` while it has none): its place in each club's
/// book, then each club's state sent again to its members online (`crate::renames`).
pub(crate) fn member_renamed(shared: &Shared, account: AccountId, name: Option<&str>) {
    let changed = shared
        .clubs
        .book
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .renamed(account, name);
    if changed.is_empty() {
        return;
    }
    let online = online(shared);
    for club in changed {
        send_state(shared, &online, club, |_| true);
    }
}

/// Answers `refusal` of a request asking `ask`: counted, and its line to the asker, its one
/// argument the one its text names ([`Named::argument`]).
fn refuse(shared: &Shared, session: &Session, refusal: ClubRefusal, ask: Ask, named: &Named) {
    shared.telemetry.refused(&refusal);
    let argument = named.argument(refusal, &shared.clubs.read());
    info!(account = %session.account.id, %refusal, "club request refused");
    answer(
        shared,
        session,
        ask,
        &[Line::with(refusal.key(ask), argument)],
    );
}

/// Sends `session`'s player the answers `lines` of a request asking `ask`, in order: world
/// notices on its world connection when the ask's are ([`Ask::in_world`]), else `#INFO` lines on
/// the AS.
fn answer(shared: &Shared, session: &Session, ask: Ask, lines: &[Line]) {
    if lines.is_empty() {
        return;
    }
    if ask.in_world() {
        let notices: Vec<_> = (lines.iter())
            .map(|line| wire::club_notice(line.key, &line.args))
            .collect();
        let account = session.account.id;
        let host = shared.host_of(account);
        if !host.post_world(move |_, world| world.club_notices(account, notices)) {
            debug!("a club answer found no world thread");
        }
        return;
    }
    for line in lines {
        session.post_line(wire::club_answer(session.id, line.key, &line.args));
    }
}

/// One club request of `session`'s player through the gate: the book's plan, the store, the book,
/// then the clients; a refusal answered with its line when `loud`.
async fn ask_book(
    shared: &Arc<Shared>,
    session: &Arc<Session>,
    command: Command,
    named: &Named,
    loud: Loud,
) {
    let clubs = &shared.clubs;
    let _gate = clubs.gate.lock().await;
    let ask = command.ask();
    let account = session.account.id;
    let shown_early = match command {
        Command::SetMotd { club, .. }
        | Command::SetRankPermission { club, .. }
        | Command::ResetRankPermissions { club, .. } => Some(club),
        _ => None,
    };
    let plan = clubs
        .read()
        .plan(account, command, crate::travel::unix_now());
    let plan = match plan {
        Ok(plan) => plan,
        Err(refusal) if loud == Loud::Yes => {
            // The window shows these as done once they are asked for.
            if let Some(club) = shown_early {
                send_state(shared, &online(shared), club, |to| to == account);
            }
            return refuse(shared, session, refusal, ask, named);
        }
        Err(refusal) => {
            shared.telemetry.refused(&refusal);
            return debug!(%refusal, "a club window event refused; nothing answers it");
        }
    };
    // Only `create` makes clubs (the card is taken in the same step).
    if plan.create.is_some() {
        return warn!("a club creation planned outside `create`; dropped");
    }
    if let Err(error) = write(shared, Actor::server(), &plan).await {
        warn!(%error, "a club request could not be stored; refused");
        let failed = Line::with(lines::failed(ask), named.club.clone());
        return answer(shared, session, ask, &[failed]);
    }
    done(shared, session, &plan, ask);
}

/// Writes `plan`'s changes to the store in one transaction, audited as `actor`.
async fn write(shared: &Shared, actor: Actor, plan: &Plan) -> Result<(), String> {
    if plan.changes.is_empty() {
        return Ok(());
    }
    let (by, changes) = (plan.by, plan.changes.clone());
    let written = shared
        .store
        .call(move |store| store.clubs().write(actor, by, &changes))
        .await;
    written
        .map_err(|gone| gone.to_string())
        .and_then(|written| written.map_err(|error| error.to_string()))
}

/// `plan` of a request asking `ask` is stored: the book takes it, the asker gets its answers, then
/// the clients are told.
fn done(shared: &Arc<Shared>, session: &Session, plan: &Plan, ask: Ask) {
    shared
        .clubs
        .book
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .apply(plan);
    info!(account = %session.account.id, clubs = plan.touched.len(), "club request done");
    answer(shared, session, ask, &plan.lines);
    tell(shared, plan);
}

/// Tells the clients what `plan` changed.
fn tell(shared: &Arc<Shared>, plan: &Plan) {
    let online = online(shared);
    // A renamed club's or world's served world: its entry shows the new name to whoever enters
    // next. A blocked player standing in the club's world leaves it.
    for change in &plan.changes {
        use libretrv_store::ClubChange as C;
        match change {
            C::Rename { club, .. } | C::WorldName { club, .. } => {
                (shared.worlds.all().into_iter())
                    .filter(|instance| instance.club == Some(*club))
                    .for_each(|instance| instance.reshow_club(shared));
            }
            C::Block { club, account } => blocked_out(shared, *account, *club),
            C::Disband { club } => world_ended(shared, *club),
            _ => {}
        }
    }
    for &club in &plan.touched {
        send_state(shared, &online, club, |_| true);
    }
    for &(club, account) in &plan.removed {
        // One still on its way into its first world has the club from its login.
        if let Some(session) = shared.registry.of_account(account) {
            session.post_line(wire::club_removed(session.id, club));
        }
        if shared.clubs.read().club(club).is_some() {
            removed_from_world(shared, account, club);
        }
    }
    for &(club, zone) in &plan.zoned {
        zone_changed(shared, club, zone);
    }
    let book = shared.clubs.read();
    for &account in &plan.badges {
        if online.contains_key(&account) {
            let badge = book.badge(account);
            badge_changed(shared, account, badge);
        }
    }
    let members = (plan.touched.iter())
        .filter_map(|&club| book.club(club))
        .flat_map(|club| club.members.keys().copied());
    let told: BTreeSet<AccountId> = members
        .chain(plan.removed.iter().map(|&(_, account)| account))
        .collect();
    drop(book);
    for session in told.iter().filter_map(|account| online.get(account)) {
        if lock(&shared.clubs.entered).contains(&session.id) {
            sync_channels(shared, session);
        }
    }
}

/// Brings the club chat channels of `session`'s client in step with the book: out
/// of each it no longer hears, or that was renamed, then into each it hears and is not in.
fn sync_channels(shared: &Shared, session: &Session) {
    let account = session.account.id;
    let joined = session.club_channels();
    let heard = shared.clubs.read().heard_channels(account);
    for (&club, shown) in &joined {
        if heard.get(&club) == Some(shown) {
            continue;
        }
        session.leave_club_channel(club);
        // Out of the club, too: its client keeps the channel when the club goes.
        session.post_line(wire::club_channel_left(session.id, club));
    }
    for (club, shown) in heard {
        if joined.get(&club) != Some(&shown) {
            session.join_club_channel(club, &shown);
            session.post_line(wire::club_channel_joined(session.id, club, &shown));
        }
    }
}

/// Who hears `session`'s player's line on `club`'s chat channel, besides itself: every session
/// in a world joined to the channel whose player's rank holds Listen. `None`, the
/// refusal counted and told as a muted player's, when the speaker's rank lacks Speak.
pub(crate) fn chat_listeners(
    shared: &Shared,
    session: &Session,
    club: ClubId,
) -> Option<Vec<Arc<Session>>> {
    let book = shared.clubs.read();
    if !book.chats(club, session.account.id, Permission::ClubChatSpeak) {
        drop(book);
        shared.telemetry.refused(&ClubRefusal::NoPermission);
        session.post_line(protocol::chat_error(session.id, protocol::CHAT_MUTED));
        return None;
    }
    let hears = |listener: &Arc<Session>| {
        listener.id != session.id
            && listener.club_channels().contains_key(&club)
            && book.chats(club, listener.account.id, Permission::ClubChatListen)
    };
    let sessions = shared.registry.in_world_sessions().into_iter();
    Some(sessions.filter(hears).collect())
}

/// Sends `club`'s state to each of its online members and invites that `told` names.
fn send_state(
    shared: &Shared,
    online: &BTreeMap<AccountId, Arc<Session>>,
    club: ClubId,
    told: impl Fn(AccountId) -> bool,
) {
    let book = shared.clubs.read();
    let Some(found) = book.club(club) else {
        return;
    };
    let world = protocol::wire_world_id(found.world.0);
    for account in found.members.keys().filter(|&&account| told(account)) {
        if let Some(session) = online.get(account) {
            let is_online = |member| shows_online(online, session, member);
            let state = wire::club_state(session.id, found, book.data(), is_online, world);
            if !session.post_line(state) {
                debug!("a club state could not be queued; the next one carries it");
            }
        }
    }
}

/// Whether `to`'s player is shown `member` online: itself, and who is in a world and did not mark
/// itself offline, as its friends see it (`crate::friends`).
fn shows_online(
    online: &BTreeMap<AccountId, Arc<Session>>,
    to: &Session,
    member: AccountId,
) -> bool {
    member == to.account.id || online.get(&member).is_some_and(|session| !session.hidden())
}

/// `session`'s player marked itself offline, or online again: its clubs' members see it.
pub(crate) fn presence_changed(shared: &Shared, session: &Session) {
    let held = shared.clubs.read().clubs_of(session.account.id);
    let online = online(shared);
    for club in held {
        send_state(shared, &online, club, |_| true);
    }
}

/// `club` changed the zone `key` of its world: if the world is served, its host shows the players
/// there that record (`WorldHost::club_zone_changed`).
fn zone_changed(shared: &Shared, club: ClubId, key: u32) {
    let Some(world) = shared.clubs.read().club(club).map(|club| club.world) else {
        return;
    };
    let Some(instance) = shared.worlds.get(world) else {
        return;
    };
    let posted = (instance.host).post_world(move |_, host| host.club_zone_changed(world, key));
    if !posted {
        debug!("a club's zone change found no world thread");
    }
}

/// `account`'s 0x188 is `badge` now: its world's host tells its client and the players who see it.
fn badge_changed(shared: &Shared, account: AccountId, badge: Badge) {
    let host = shared.host_of(account);
    let posted = host.post_world(move |_, host| host.club_badge_changed(account, &badge));
    if !posted {
        debug!("a club badge change found no world thread");
    }
}

/// The states of `session`'s clubs for its login frames, before `NM_ACCOUNT_ID` (aw's
/// login: the club window is filled before the first world loads).
pub(crate) fn login_states(shared: &Shared, session: &Session) -> Vec<libretrv_codec::RawMessage> {
    let account = session.account.id;
    let online = online(shared);
    let is_online = |member: AccountId| shows_online(&online, session, member);
    let book = shared.clubs.read();
    let joined = |club: &&libretrv_world::clubs::Club| {
        (club.members.get(&account)).is_some_and(|member| member.rank > Rank::INVITED)
    };
    let held = book.clubs_of(account).into_iter();
    let held = held.filter_map(|club| book.club(club)).filter(joined);
    held.map(|club| {
        let world = protocol::wire_world_id(club.world.0);
        wire::club_state(session.id, club, book.data(), is_online, world)
    })
    .collect()
}

/// `session`'s player has entered a world. Once its `WORLD_LOCAL_PLAYER_LOADED` went out, every
/// club and invite of its account goes to it. At its first entry of the session its client is
/// joined to its clubs' chat channels after those states. The other online members are sent the
/// clubs again, to show it online.
pub(crate) fn entered_world(shared: &Arc<Shared>, session: &Arc<Session>) {
    let account = session.account.id;
    let first = lock(&shared.clubs.entered).insert(session.id);
    let mut online = online(shared);
    online.insert(account, Arc::clone(session));
    let held = {
        let book = shared.clubs.read();
        let held = book.clubs_of(account);
        let is_online = |member: AccountId| shows_online(&online, session, member);
        for club in held.iter().filter_map(|&club| book.club(club)) {
            let world = protocol::wire_world_id(club.world.0);
            let state = wire::club_state(session.id, club, book.data(), is_online, world);
            session.post_line(state);
        }
        held
    };
    if first {
        sync_channels(shared, session);
        for &club in &held {
            send_state(shared, &online, club, |to| to != account);
        }
        if !held.is_empty() {
            tokio::spawn(awol(Arc::clone(shared), held));
        }
    }
}

/// Hands each of `clubs` whose Master is gone `president_awol_s` to a PresidentialCandidate
/// ([`Book::plan_awol`]), through the gate, as a request no one asked: stored, applied, logged and
/// told.
async fn awol(shared: Arc<Shared>, clubs: Vec<ClubId>) {
    let _gate = shared.clubs.gate.lock().await;
    let online = online(&shared);
    let now = crate::travel::unix_now();
    for club in clubs {
        let is_online = |account: AccountId| online.contains_key(&account);
        let Some(plan) = shared.clubs.read().plan_awol(club, is_online, now) else {
            continue;
        };
        if let Err(error) = write(&shared, Actor::server(), &plan).await {
            warn!(%club, %error, "an absent Master's club could not be handed over");
            continue;
        }
        (shared.clubs.book.write())
            .unwrap_or_else(PoisonError::into_inner)
            .apply(&plan);
        info!(%club, "an absent Master's club handed to a PresidentialCandidate");
        tell(&shared, &plan);
    }
}

/// `session` ended: if it had entered a world, its clubs' other online members are sent them
/// again, showing it offline.
pub(crate) fn logged_out(shared: &Shared, session: &Session) {
    if !lock(&shared.clubs.entered).remove(&session.id) {
        return;
    }
    let account = session.account.id;
    let held = shared.clubs.read().clubs_of(account);
    let mut online = online(shared);
    // A newer session of the account keeps it online.
    let offline = online
        .get(&account)
        .is_none_or(|other| other.id == session.id);
    if offline {
        online.remove(&account);
        // Its roster entry's last time online, in the same state as its online bit's clearing;
        // stored beside, not audited.
        let now = crate::tower::now_ms();
        let book = &shared.clubs.book;
        let mut book = book.write().unwrap_or_else(PoisonError::into_inner);
        let changed = book.seen(account, None, Some(now));
        let power_rank = Some(book.power_rank_of(account)).filter(|&rank| rank > 0);
        drop(book);
        if changed {
            let store = shared.store.clone();
            shared.tracker.spawn(async move {
                let stored = store
                    .call(move |store| store.clubs().seen(account, power_rank, Some(now)))
                    .await;
                if !matches!(stored, Ok(Ok(()))) {
                    warn!(%account, "how a member was last seen could not be stored");
                }
            });
        }
    }
    for club in held {
        send_state(shared, &online, club, |to| to != account);
    }
}

/// An admin's `club.restore`: the disbanded `club` live again with `master` its Master
/// ([`libretrv_store::Clubs::restore`]), refused when `master` holds `clubs_most` clubs already;
/// its Master and its badge told as for a new club.
pub(crate) async fn restore_by_admin(
    shared: &Arc<Shared>,
    actor: Actor,
    club: ClubId,
    master: AccountId,
) -> Result<ClubId, libretrv_admin::AdminError> {
    use libretrv_admin::AdminError;
    let clubs = &shared.clubs;
    let _gate = clubs.gate.lock().await;
    let most = clubs.read().data().clubs_most;
    if clubs.read().clubs_of(master).len() >= most {
        let full = format!("account {master} holds {most} clubs already");
        return Err(AdminError::invalid_state(full));
    }
    let now = crate::travel::unix_now();
    let restored = shared
        .store
        .call(move |store| store.clubs().restore(actor, club, master, now));
    let record = match restored.await {
        Ok(Ok(record)) => record,
        Ok(Err(StoreError::ClubNameTaken)) => {
            return Err(AdminError::invalid_state("a live club holds its name now"));
        }
        Ok(Err(StoreError::ClubNotFound(_))) => {
            return Err(AdminError::not_found(format!("no club {club}")));
        }
        Ok(Err(StoreError::InvalidInput(message))) => {
            return Err(AdminError::invalid_state(message));
        }
        Ok(Err(StoreError::AccountNotFound(id))) => {
            return Err(AdminError::not_found(format!(
                "account #{id} does not exist"
            )));
        }
        Ok(Err(error)) => return Err(AdminError::internal(error.to_string())),
        Err(gone) => return Err(AdminError::internal(gone.to_string())),
    };
    (clubs.book.write())
        .unwrap_or_else(PoisonError::into_inner)
        .insert(record);
    info!(%club, %actor, "club restored by an admin");
    let mut plan = Plan::default();
    plan.touched.insert(club);
    plan.badges.insert(master);
    tell(shared, &plan);
    Ok(club)
}

/// `account` left `club` or was removed from it, or the club blocked it. Standing in the club's
/// world, it goes to the hub unless the world still admits it, as a visitor of a club's world
/// (the entry's rule, [`Book::admits`]).
fn removed_from_world(shared: &Arc<Shared>, account: AccountId, club: ClubId) {
    let Some(session) = shared.registry.in_world(account) else {
        return;
    };
    if standing_in(shared, &session) != Some(club)
        || shared.clubs.read().admits(club, account, 0).is_ok()
    {
        return;
    }
    info!(account = %account, %club, "out of the club, out of its world: to the hub");
    to_hub(shared, session);
}

/// `club` ended: everyone in its world goes to the hub, visitors too.
fn world_ended(shared: &Arc<Shared>, club: ClubId) {
    for session in shared.registry.in_world_sessions() {
        if standing_in(shared, &session) == Some(club) {
            info!(account = %session.account.id, %club, "the club ended, and its world: to the hub");
            to_hub(shared, session);
        }
    }
}

fn to_hub(shared: &Arc<Shared>, session: Arc<Session>) {
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        let to = crate::travel::Destination::Hub;
        let _ = crate::travel::change_world(&shared, &session, to).await;
    });
}

/// `account` was blocked from `club`: standing in the club's world, it is told so and goes to the
/// hub (the install's `$PlayerCommand_Club_Blocklist_KickedFromClubworld`).
fn blocked_out(shared: &Arc<Shared>, account: AccountId, club: ClubId) {
    let Some(session) = shared.registry.in_world(account) else {
        return;
    };
    if standing_in(shared, &session) == Some(club) {
        session.post_line(wire::club_answer(session.id, lines::BLOCKED_OUT, &[]));
        removed_from_world(shared, account, club);
    }
}

/// `/renameworld <name>` of `session`'s player: the club world it stands in named `name`
/// ([`Command::RenameWorld`]), stored, logged (type 3) and shown to whoever enters next.
pub(crate) async fn rename_world(
    shared: &Arc<Shared>,
    session: &Arc<Session>,
    name: &str,
) -> Result<String, &'static str> {
    let clubs = &shared.clubs;
    let _gate = clubs.gate.lock().await;
    let account = session.account.id;
    let club = standing_in(shared, session);
    let asked = Command::RenameWorld {
        club,
        name: name.to_owned(),
    };
    let plan = clubs.read().plan(account, asked, crate::travel::unix_now());
    let plan = plan.map_err(|refusal| {
        shared.telemetry.refused(&refusal);
        info!(%account, %refusal, "a world rename refused");
        match refusal {
            ClubRefusal::NoPermission | ClubRefusal::NotMember => {
                "$SlashCommand_RenameWorld_InsufficientPrivilege"
            }
            ClubRefusal::BadName => "$SlashCommand_RenameWorld_UnacceptableName",
            _ => "$SlashCommand_RenameWorld_OtherError",
        }
    })?;
    if let Err(error) = write(shared, Actor::server(), &plan).await {
        warn!(%error, "a world rename could not be stored");
        return Err("$SlashCommand_RenameWorld_OtherError");
    }
    clubs
        .book
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .apply(&plan);
    tell(shared, &plan);
    let book = clubs.read();
    let shown = club
        .and_then(|club| book.club(club))
        .map(|club| club.world_name().to_owned());
    Ok(shown.unwrap_or_default())
}

/// How a club's world is shown ([`crate::world::adventure_entry`]).
pub(crate) struct WorldShown {
    pub(crate) club: ClubId,
    /// Its world type, the scenario's mode.
    pub(crate) mode: i32,
    /// World definition f7: the club's name, or its world's own (`/renameworld`).
    pub(crate) name: String,
    pub(crate) template: ClubTemplate,
}

/// How the club's world `world` is shown, when it is one of a live club, its template with its
/// zones `terraformed` (`libretrv_world::terraform`).
pub(crate) fn world_shown(
    shared: &Shared,
    world: &libretrv_store::World,
    terraformed: &[ClubZone],
) -> Option<WorldShown> {
    club_shown(&shared.clubs.read(), world, terraformed)
}

/// [`world_shown`] by `book`.
pub(crate) fn club_shown(
    book: &Book,
    world: &libretrv_store::World,
    terraformed: &[ClubZone],
) -> Option<WorldShown> {
    if !world.kind.is_club() {
        return None;
    }
    let club = book.club(book.club_of_world(world.id)?)?;
    let version = world.recipe.unwrap_or_default();
    let vault = world.kind == libretrv_store::WorldKind::VaultClub;
    let template = ClubTemplate::of(book.data(), version, vault)
        .inspect_err(
            |error| warn!(world = %world.id, %error, "a club's world without its template"),
        )
        .ok()?
        .with_ground(world.ground)
        .with_terraformed(terraformed.iter().copied());
    let mode = protocol::world_kind_number(world.kind).and_then(|n| i32::try_from(n).ok())?;
    Some(WorldShown {
        club: club.id,
        mode,
        name: club.world_name().to_owned(),
        template,
    })
}

/// Whether `session`'s player may enter `club`'s world ([`Book::admits`]). It admits anyone the
/// club did not block, a visitor under rank 0 when it holds no place in the club, and a vault
/// club's members alone. That holds while the world holds fewer than `world.capacity` players
/// in it or on their way (`members_over` more for a member). Any admin may enter too
/// (`admin.chat_accounts`).
pub(crate) fn admits(shared: &Shared, session: &Session, club: ClubId) -> Result<(), i32> {
    let account = session.account.id;
    let world = shared.clubs.read().club(club).map(|found| found.world);
    let present = world.map_or(0, |world| shared.registry.assigned_count(world));
    let admitted = shared.clubs.read().admits(club, account, present);
    match admitted {
        Ok(rank) => {
            if !rank.is_member() {
                info!(%account, %club, rank = rank.get(), "a visitor enters a club's world");
            }
            Ok(())
        }
        Err(_) if shared.chat_accounts.contains(account) => {
            info!(%account, %club, "an admin visits a club's world");
            Ok(())
        }
        Err(refusal) => {
            info!(%account, %club, %refusal, "a club's world refused");
            shared.telemetry.refused(&refusal);
            Err(entry_code(refusal))
        }
    }
}

/// The `NM_WORLD_INFO` code a club world's entry is refused with: 8 `$WorldAccessDenied_Blocked`
/// for a blocked player, 1 `$WorldFullError` for a full world, 2 `$WorldAccessDenied` for the
/// vault of a club the player isn't in (the client's table, `FUN_1404406a0`), else 5
/// `$WorldNotFound`.
pub(crate) fn entry_code(refusal: ClubRefusal) -> i32 {
    match refusal {
        ClubRefusal::Blocked => protocol::WORLD_BLOCKED,
        ClubRefusal::WorldFull => protocol::WORLD_FULL,
        ClubRefusal::NotMember => protocol::WORLD_ACCESS_DENIED,
        _ => protocol::WORLD_NOT_FOUND,
    }
}

/// The live club `club` names: by id, else by name without regard to case (admin `club.*`).
pub(crate) fn find(shared: &Shared, club: &str) -> Option<ClubId> {
    let book = shared.clubs.read();
    let by_id = club
        .parse()
        .ok()
        .map(ClubId)
        .filter(|&id| book.club(id).is_some());
    by_id.or_else(|| {
        let named =
            |found: &&libretrv_world::clubs::Club| found.name.eq_ignore_ascii_case(club.trim());
        book.clubs().find(named).map(|found| found.id)
    })
}

/// An admin's disband of `club` (`club.disband`), audited as `actor`: its members and invites
/// told as for a Master's, its rows and its world kept in the store.
pub(crate) async fn disband_by_admin(
    shared: &Arc<Shared>,
    actor: Actor,
    club: ClubId,
) -> Result<(), String> {
    let clubs = &shared.clubs;
    let _gate = clubs.gate.lock().await;
    let plan = clubs.read().plan_disband(club, crate::travel::unix_now());
    let plan = plan.map_err(|refusal| refusal.to_string())?;
    write(shared, actor, &plan).await?;
    clubs
        .book
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .apply(&plan);
    info!(%club, %actor, "club disbanded by an admin");
    tell(shared, &plan);
    Ok(())
}

/// The blueprints the fixture event `event` in `club`'s world may stamp or take away
/// ([`read_blueprints`]); none outside a club's world. The host refuses the event without them.
pub(crate) async fn fixture_blueprints(
    shared: &Shared,
    club: Option<ClubId>,
    event: &FixtureEvent,
) -> FixtureBlueprints {
    let wanted = club.map_or_else(Vec::new, |club| {
        let book = shared.clubs.read();
        let found = book.club(club);
        found.map_or_else(Vec::new, |found| {
            crate::world::host::wanted_fixture_blueprints(found, event)
        })
    });
    read_blueprints(shared, wanted).await
}

/// The blueprints of the fixtures that stand in `club`'s world ([`read_blueprints`]).
pub(crate) async fn standing_fixtures(shared: &Shared, club: ClubId) -> FixtureBlueprints {
    let standing = {
        let book = shared.clubs.read();
        let found = book.club(club);
        found.map_or_else(Vec::new, crate::world::host::standing_fixture_blueprints)
    };
    read_blueprints(shared, standing).await
}

/// The blueprints `wanted`, read off the async runtime with the prefabs each names that the game
/// files lack (`!stamp`'s reading). None without blueprints, nor one that doesn't read.
async fn read_blueprints(shared: &Shared, wanted: Vec<String>) -> FixtureBlueprints {
    let Some(blueprints) = shared.blueprints.clone().filter(|_| !wanted.is_empty()) else {
        return FixtureBlueprints::default();
    };
    let read = tokio::task::spawn_blocking(move || {
        let mut read = FixtureBlueprints::default();
        let Ok(_held) = blueprints.hold() else {
            return read;
        };
        for name in wanted {
            let blueprint = match blueprints.load(&name) {
                Ok(blueprint) => blueprint,
                Err(error) => {
                    warn!(?error, name, "a fixture's blueprint does not read");
                    continue;
                }
            };
            let missing = (blueprint.entities.iter())
                .filter_map(|entity| entity.prefab_path())
                .filter(|path| !blueprints.has_prefab(path))
                .map(str::to_owned)
                .collect();
            read.insert(name, blueprint, missing);
        }
        read
    });
    read.await.unwrap_or_default()
}

/// Tells the members of each club whose fixtures a world host changed (the hosts'
/// `club_news`): its state to each online member, and to each member's world host its fixture
/// buffs, until trvd shuts down.
pub(crate) fn serve_fixture_news(
    shared: &Arc<Shared>,
    mut news: tokio::sync::mpsc::UnboundedReceiver<ClubId>,
) {
    let served = Arc::clone(shared);
    shared.tracker.spawn(async move {
        loop {
            let club = tokio::select! {
                () = served.shutdown.cancelled() => break,
                club = news.recv() => club,
            };
            let Some(club) = club else {
                break;
            };
            fixtures_told(&served, club);
        }
    });
}

/// `club`'s fixtures changed: its online members get its state, and their hosts their buffs.
fn fixtures_told(shared: &Arc<Shared>, club: ClubId) {
    let plan = Plan {
        touched: [club].into(),
        ..Plan::default()
    };
    tell(shared, &plan);
    let online = online(shared);
    let members: Vec<AccountId> = {
        let book = shared.clubs.read();
        let found = book.club(club);
        found.map_or_else(Vec::new, |found| found.members.keys().copied().collect())
    };
    for account in members
        .into_iter()
        .filter(|account| online.contains_key(account))
    {
        let posted = shared
            .host_of(account)
            .post_world(|_, host| host.give_club_buffs());
        if !posted {
            debug!("a member's fixture buffs found no world thread");
        }
    }
}

/// Pays the rent of each club with auto-pay on whose placed fixtures' period ended by `now` (Unix
/// ms; `libretrv_world::club_fixtures::auto_pay`), through the gate: the store, the book, then
/// its world's players, its members and their buffs.
pub(crate) async fn auto_pay(shared: &Arc<Shared>, now: i64) {
    let due: Vec<ClubId> = {
        let book = shared.clubs.read();
        (book.clubs())
            .filter(|club| !libretrv_world::club_fixtures::auto_pay(&book, club, now).is_empty())
            .map(|club| club.id)
            .collect()
    };
    if due.is_empty() {
        return;
    }
    let clubs = &shared.clubs;
    let _gate = clubs.gate.lock().await;
    for club in due {
        let changes = {
            let book = clubs.read();
            let found = book.club(club);
            found.map_or_else(Vec::new, |found| {
                libretrv_world::club_fixtures::auto_pay(&book, found, now)
            })
        };
        let plan = Plan {
            at: now.div_euclid(1000),
            changes,
            touched: [club].into(),
            ..Plan::default()
        };
        if plan.changes.is_empty() {
            continue;
        }
        if let Err(error) = write(shared, Actor::server(), &plan).await {
            warn!(%error, %club, "a club's fixture auto-pay could not be stored");
            continue;
        }
        clubs
            .book
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .apply(&plan);
        info!(%club, "a club's fixtures auto-paid");
        let world = clubs.read().club(club).map(|found| found.world);
        if let Some(instance) = world.and_then(|world| shared.worlds.get(world)) {
            let posted =
                (instance.host).post_world(move |_, host| host.club_fixtures_changed(club));
            if !posted {
                debug!("a club's world found no world thread for its auto-pay");
            }
        }
        fixtures_told(shared, club);
    }
}
