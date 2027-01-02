//! Tiny Quests' running quests, the player's own component 0x83E (1055): what a machine
//! ([`libretrv_world::tiny_quests`]) offered is started, ended early, called off and claimed here.
//! The client's own sums are not taken: the server reckons cost, time and rewards itself.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use libretrv_codec::generated::exe_103_457 as wire;
use libretrv_codec::{Message, RawMessage};
use libretrv_content::binfab;
use libretrv_content::tables::{ALLY_MOST, ItemDef, Material, Sent, TinyQuests, ally_level};
use libretrv_entity::{Delta, Obj, UpdateBuilder, Val};
use libretrv_store::{ItemRow, Store};
use libretrv_world::adventures::Event;
use libretrv_world::golden_thread::Switch;
use libretrv_world::{EntityId, GrantError, ItemStack, SessionId};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use super::geode::{Call, Route};
use super::{Delivery, WorldHost};
use crate::protocol;
use crate::protocol::net_event_message;
use crate::world::content::ALLY_KIND;
use crate::world::net_event::Param;

/// 0x83E's index in the client.
pub(crate) const TINY_COMPONENT: u32 = 1055;
const TINY_WIRE: u64 = 0x83E;
/// The collections, and their field of each ally's level and experience.
const COLLECTIONS: u64 = 0x1BC;
const ALLY_LEVEL: u64 = 25;
/// Where an account's quests are kept.
const STORE_KEY: &str = "tiny_quests";
/// How many run at once (the slot upgrades' texts: "from 3 to 4").
const AT_ONCE: usize = 3;
/// A quest's states in the client's list.
const ACTIVE: i64 = 0;
const COMPLETED: i64 = 1;

const NOTIFY_START_QUEST: &str = "NotifyStartQuest";
/// The answer to a start: what the client asked, as it told it.
const START_QUEST: &str = "StartQuest";
const CONSUME_REQUIRED_ITEMS: &str = "ConsumeRequiredItems";
const CONSUME_QUEST_OFFER: &str = "ConsumeQuestOffer";
const REMOVE_ELIGIBILITY_FROM: &str = "RemoveElegibilityFrom";
const CLAIM_QUEST_REWARDS: &str = "ClaimQuestRewards";
const CANCEL_QUEST: &str = "CancelQuest";
const FORCE_CANCEL_QUEST: &str = "ForceCancelQuest";
const REDUCE_QUEST_DURATION: &str = "ReduceQuestDuration";
/// The names of 0x83E's calls.
pub(crate) const EVENTS: [&str; 8] = [
    NOTIFY_START_QUEST,
    CONSUME_REQUIRED_ITEMS,
    CONSUME_QUEST_OFFER,
    REMOVE_ELIGIBILITY_FROM,
    CLAIM_QUEST_REWARDS,
    CANCEL_QUEST,
    FORCE_CANCEL_QUEST,
    REDUCE_QUEST_DURATION,
];

/// A quest an account's allies are out on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Running {
    id: i64,
    quest: String,
    /// Wall clock milliseconds. It runs on while its player is away.
    began: i64,
    ends: i64,
    done: bool,
    allies: Vec<String>,
    items: Vec<String>,
    /// A claim and how many of it.
    claims: BTreeMap<String, i64>,
    special: Option<String>,
    experience: f32,
}

impl Running {
    fn left(&self, now: i64) -> f32 {
        if self.done {
            return 0.0;
        }
        (self.ends - now).max(0) as f32 / 1000.0
    }

    fn total(&self) -> f32 {
        (self.ends - self.began) as f32 / 1000.0
    }
}

/// An account's quests, as they are kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    next: i64,
    quests: Vec<Running>,
    /// The experience each ally earned.
    experience: BTreeMap<String, f64>,
}

impl Book {
    fn level(&self, ally: &str) -> i64 {
        ally_level(self.experience.get(ally).copied().unwrap_or_default())
    }
}

/// What a player asked of the machine it names next ([`REMOVE_ELIGIBILITY_FROM`]).
#[derive(Debug, Clone, PartialEq)]
enum Asked {
    Start {
        quest: String,
        allies: Vec<String>,
        items: Vec<String>,
        /// Whether tokens end it at once.
        at_once: bool,
        told: Vec<Param>,
    },
    Refuse,
}

#[derive(Debug)]
struct Kept {
    /// When its player joined: a rejoin reads the quests again.
    joined: Instant,
    book: Book,
    asked: Option<Asked>,
    /// When its running quests' times were last told.
    told: Instant,
}

/// Each player's quests in this host.
#[derive(Debug, Default)]
pub(crate) struct TinyHost {
    held: BTreeMap<SessionId, Kept>,
}

/// A text parameter as one item and how many of it, the object `{0: item, 1: count}`; `None` for
/// none.
fn paid(param: Option<&Param>) -> Option<i64> {
    let object = binfab::parse_sections(param?.as_text()?);
    let count = object.root()?.get(1)?.as_zigzag()?;
    (object.is_complete() && count > 0).then_some(count)
}

fn text(param: &Param) -> Option<String> {
    String::from_utf8(param.as_text()?.to_vec()).ok()
}

fn texts(param: &Param) -> Option<Vec<String>> {
    let Param::List(all) = param else {
        return None;
    };
    all.iter().map(text).collect()
}

/// `NotifyStartQuest (quest, seconds, allies, items, counts, a claim for each count, fee,
/// experience, flag, tokens, special, level)`: what the player chose of it.
fn start_of(params: &[Param]) -> Option<Asked> {
    let [quest, _, allies, items, Param::List(counts), rest @ ..] = params else {
        return None;
    };
    Some(Asked::Start {
        quest: text(quest)?,
        allies: texts(allies)?,
        items: texts(items)?,
        at_once: paid(rest.get(counts.len() + 3)).is_some(),
        told: params.to_vec(),
    })
}

/// `session`'s `call` on 0x83E.
pub(crate) fn call(
    world: &mut WorldHost,
    store: &mut Store,
    session: SessionId,
    call: &Call,
    now: Instant,
) -> Route<()> {
    if call.component != Some(TINY_COMPONENT) || !EVENTS.contains(&call.name.as_str()) {
        return Route::NotHandled;
    }
    if !is_on(world) || load(world, store, session).is_none() {
        return Route::Handled(());
    }
    let id = call.params.first().and_then(Param::as_i64);
    match (call.name.as_str(), id) {
        // The machine follows it in RemoveElegibilityFrom.
        (NOTIFY_START_QUEST, _) => ask(world, session, start_of(&call.params)),
        (CONSUME_QUEST_OFFER, _) => ask(world, session, Some(Asked::Refuse)),
        (REMOVE_ELIGIBILITY_FROM, Some(id)) => {
            answer(world, store, session, EntityId(id.cast_unsigned()), now);
        }
        (CLAIM_QUEST_REWARDS, Some(id)) => claim(world, store, session, id),
        (CANCEL_QUEST | FORCE_CANCEL_QUEST, Some(id)) => cancel(world, store, session, id),
        (REDUCE_QUEST_DURATION, Some(id)) => end(world, store, session, id, now),
        // The start takes them.
        _ => {}
    }
    Route::Handled(())
}

fn is_on(world: &WorldHost) -> bool {
    let on = &world.registry.content().tiny_quests_on;
    on.load(std::sync::atomic::Ordering::Relaxed)
}

fn ask(world: &mut WorldHost, session: SessionId, asked: Option<Asked>) {
    if let Some(kept) = world.tiny_quests.held.get_mut(&session) {
        kept.asked = asked;
    }
}

/// `session`'s player is done with the machine `id`: what it asked before is carried out if the
/// machine still offers it.
fn answer(
    world: &mut WorldHost,
    store: &mut Store,
    session: SessionId,
    id: EntityId,
    now: Instant,
) {
    let kept = world.tiny_quests.held.get_mut(&session);
    let Some(asked) = kept.and_then(|kept| kept.asked.take()) else {
        return;
    };
    let Some(machine) = world.registry.tiny_machine(session, id) else {
        debug!(session = %session, "a tiny quest of no machine near; refused");
        return;
    };
    let rules = Arc::clone(&world.registry.content().tiny_quests);
    let done = match asked {
        Asked::Refuse => {
            let give: Vec<ItemStack> = (rules.refusal.iter())
                .map(|(item, count)| stack(item, *count))
                .collect();
            let done = trade(world, store, session, None, (&[], &give));
            if done && let Some(entity) = world.members.get(&session).map(|own| own.entity.0) {
                let told = net_event_message(entity, "QuestCancelled", &[], TINY_COMPONENT);
                world.deliver_frame(session, vec![told], Delivery::Reliable);
            }
            done
        }
        Asked::Start {
            quest,
            allies,
            items,
            at_once,
            told,
        } => {
            let begun = quest == machine.quest
                && begin(
                    world,
                    store,
                    session,
                    (&machine, &rules),
                    (allies, items, at_once),
                    (&told, now),
                );
            if !begun {
                debug!(session = %session, quest, "a tiny quest's start refused");
            }
            begun
        }
    };
    if done {
        let events = world.registry.leave_tiny_machine(session, id);
        world.route(events, None);
    }
}

fn stack(item: &str, count: i64) -> ItemStack {
    ItemStack::new(item, u32::try_from(count).unwrap_or(u32::MAX))
}

/// What `item` counts as on a quest: an ally's level or an item's rarity, its stats and tags.
fn sent(item: &ItemDef, level: i64) -> Sent {
    let stats = item.equip.iter().flat_map(|equip| &equip.modifiers);
    Sent {
        level,
        stats: stats.map(|own| (own.stat, own.op, own.amount)).collect(),
        tags: item.tags.clone(),
    }
}

fn begin(
    world: &mut WorldHost,
    store: &mut Store,
    session: SessionId,
    (machine, rules): (&libretrv_world::tiny_quests::TinyMachine, &TinyQuests),
    (allies, items, at_once): (Vec<String>, Vec<String>, bool),
    (told, now): (&[Param], Instant),
) -> bool {
    let Some(quest) = rules.quests.get(&machine.quest) else {
        return false;
    };
    let seed = machine.seed.cast_unsigned();
    let Some((needed, all)) = rules.places(quest, machine.level, seed) else {
        return false;
    };
    let Some(mut book) = held(world, session) else {
        return false;
    };
    let at_most = world.registry.content().data.tuning().tiny_quests.at_most;
    let running = book.quests.iter().filter(|own| !own.done).count();
    let away = |ally: &String| book.quests.iter().any(|own| own.allies.contains(ally));
    let distinct: BTreeSet<&String> = allies.iter().collect();
    if running >= AT_ONCE
        || book.quests.len() >= at_most
        || !(needed.max(1)..=all).contains(&allies.len())
        || distinct.len() != allies.len()
        || items.len() > allies.len()
        || allies.iter().any(away)
    {
        return false;
    }
    let Some(profile) = world.held_profile(store, session) else {
        return false;
    };
    let players = world.entry.players();
    if !(allies.iter()).all(|ally| players.owns(&profile, ALLY_KIND, ally)) {
        return false;
    }
    let content = Arc::clone(world.registry.content());
    let party: Option<Vec<Sent>> = (allies.iter())
        .map(|ally| Some(sent(content.items.get(ally)?, book.level(ally))))
        .collect();
    let extras: Option<Vec<Sent>> = (items.iter())
        .map(|item| {
            let item = content.items.get(item)?;
            (item.tags.contains(&rules.tag)).then(|| sent(item, item.rarity))
        })
        .collect();
    let (Some(party), Some(extras)) = (party, extras) else {
        return false;
    };
    let Some(outcome) = rules.outcome(quest, machine.level, &party, &extras) else {
        return false;
    };
    let mut take = vec![(rules.fee.clone(), outcome.cost)];
    take.extend(quest.required.iter().cloned());
    take.extend(items.iter().map(|item| (item.clone(), 1)));
    if at_once {
        take.push((rules.token.clone(), rules.tokens(outcome.seconds)));
    }
    let take = materials(take);
    let began = world.registry.wall_ms(now);
    let id = book.next.max(1);
    book.next = id + 1;
    book.quests.push(Running {
        id,
        quest: machine.quest.clone(),
        began,
        ends: began + (f64::from(outcome.seconds) * 1000.0) as i64,
        done: at_once,
        allies,
        items,
        claims: outcome.claims,
        special: outcome.special,
        experience: outcome.experience,
    });
    let entity = world.members.get(&session).map(|own| own.entity.0);
    let begun = entity.map(|id| net_event_message(id, START_QUEST, told, TINY_COMPONENT));
    if !trade_after(world, store, session, begun, Some(book), (&take, &[])) {
        return false;
    }
    if at_once {
        completed(world, session, true);
    }
    true
}

/// `all` with each item once, none of a count of 0.
fn materials(all: Vec<(String, i64)>) -> Vec<Material> {
    let mut sums: BTreeMap<String, i64> = BTreeMap::new();
    for (item, count) in all.into_iter().filter(|(_, count)| *count > 0) {
        *sums.entry(item).or_default() += count;
    }
    let one = |(prefab, count)| Material { prefab, count };
    sums.into_iter().map(one).collect()
}

/// What a finished quest gives; it leaves the list. Nothing happens without room for it all.
fn claim(world: &mut WorldHost, store: &mut Store, session: SessionId, id: i64) {
    let Some(mut book) = held(world, session) else {
        return;
    };
    let found = book.quests.iter().position(|own| own.id == id && own.done);
    let Some(at) = found else {
        return;
    };
    let own = book.quests.remove(at);
    let rules = Arc::clone(&world.registry.content().tiny_quests);
    let mut give = Vec::new();
    for (claim, count) in own.claims.iter().filter(|(_, count)| **count > 0) {
        match rules.items.get(claim) {
            Some(item) => give.push(stack(item, *count)),
            None => warn!(claim, "a tiny quest's claim names no item"),
        }
    }
    give.extend(own.special.iter().map(|item| stack(item, 1)));
    let content = Arc::clone(world.registry.content());
    let mut told = Vec::new();
    for ally in &own.allies {
        let before = book.level(ally);
        let held = book.experience.entry(ally.clone()).or_default();
        let gained = f64::from(own.experience).clamp(0.0, (ALLY_MOST - *held).max(0.0));
        *held += gained;
        let key = content.items.get(ally).map(|item| &item.name_key);
        let Some(name) = key.and_then(|key| rules.names.get(key)) else {
            continue;
        };
        told.push(line(format!("{name} gained {gained:.0} EXP!")));
        if book.level(ally) > before {
            told.push(line(format!("{name} leveled up!")));
        }
    }
    let Some(entity) = world.members.get(&session).map(|own| own.entity.0) else {
        return;
    };
    let levels = levels_update(entity, &book, own.allies.iter());
    if trade(world, store, session, Some(book), (&[], &give)) {
        told.push(net_event_message(
            entity,
            "QuestClaimed",
            &[],
            TINY_COMPONENT,
        ));
        told.extend(levels);
        world.deliver_frame(session, told, Delivery::Reliable);
    }
}

/// A line of plain words, with its sound.
fn line(words: String) -> RawMessage {
    wire::WorldLocNotification {
        unknown_0: Some(true),
        key: words,
        unknown_3: Some(protocol::SYSTEM_LINE_KIND),
        ..wire::WorldLocNotification::default()
    }
    .to_raw()
}

/// The level and experience of `allies` in the collections of the player `entity`.
fn levels_update<'a>(
    entity: u64,
    book: &Book,
    allies: impl Iterator<Item = &'a String>,
) -> Option<RawMessage> {
    let mut delta = Delta::new(COLLECTIONS).ok()?;
    for ally in allies {
        let experience = book.experience.get(ally)?;
        let own = Obj::new()
            .with(0, Val::I64(book.level(ally)))
            .with(1, Val::I64(*experience as i64));
        delta
            .patch_named_entry(ALLY_LEVEL, ally, Val::Obj(own))
            .ok()?;
    }
    if delta.is_empty() {
        return None;
    }
    delta
        .map_count(ALLY_LEVEL, book.experience.len() as u64)
        .ok()?;
    let mut run = UpdateBuilder::new();
    run.push_delta(&delta);
    Some(protocol::entity_update(entity, &[run.bytes()]))
}

/// A quest called off is gone at once, and what its start cost is not given back. Chosen: how long
/// the game's own list keeps one cancelled was never seen.
fn cancel(world: &mut WorldHost, store: &mut Store, session: SessionId, id: i64) {
    let Some(mut book) = held(world, session) else {
        return;
    };
    let before = book.quests.len();
    book.quests.retain(|own| own.id != id || own.done);
    if book.quests.len() != before {
        trade(world, store, session, Some(book), (&[], &[]));
    }
}

/// Tokens for all that is left of a quest end it.
fn end(world: &mut WorldHost, store: &mut Store, session: SessionId, id: i64, now: Instant) {
    let Some(mut book) = held(world, session) else {
        return;
    };
    let now_ms = world.registry.wall_ms(now);
    let Some(own) = book.quests.iter_mut().find(|own| own.id == id && !own.done) else {
        return;
    };
    let rules = Arc::clone(&world.registry.content().tiny_quests);
    let tokens = rules.tokens(own.left(now_ms));
    own.done = true;
    let take = materials(vec![(rules.token.clone(), tokens)]);
    if trade(world, store, session, Some(book), (&take, &[])) {
        completed(world, session, true);
    }
}

/// A quest of `session`'s player is done: its counters, its objectives and its client.
fn completed(world: &mut WorldHost, session: SessionId, at_once: bool) {
    world.tiny_quest_counted(session);
    if at_once {
        world.adventure_event(session, &Event::TinyQuestInstaCompleted);
    }
    if let Some(entity) = world.members.get(&session).map(|own| own.entity.0) {
        let told = net_event_message(entity, "QuestCompleted", &[], TINY_COMPONENT);
        world.deliver_frame(session, vec![told], Delivery::Reliable);
    }
}

/// Takes and gives in `session`'s bags and keeps `book` with it, all or nothing, then tells the
/// client; whether it was done.
fn trade(
    world: &mut WorldHost,
    store: &mut Store,
    session: SessionId,
    book: Option<Book>,
    items: (&[Material], &[ItemStack]),
) -> bool {
    trade_after(world, store, session, None, book, items)
}

/// [`trade`], with `first` told ahead of the list once it is done.
fn trade_after(
    world: &mut WorldHost,
    store: &mut Store,
    session: SessionId,
    first: Option<RawMessage>,
    book: Option<Book>,
    items: (&[Material], &[ItemStack]),
) -> bool {
    let Some(account) = world.members.get(&session).map(|member| member.account) else {
        return false;
    };
    let starter = world.entry.starter_items();
    let kept = book.as_ref().map(serde_json::to_value);
    let kept = match kept.transpose() {
        Ok(kept) => kept,
        Err(error) => {
            warn!(%error, "tiny quests not kept");
            return false;
        }
    };
    let commit = |store: &mut Store, filled: &[ItemRow], emptied: &[(u32, u32)]| {
        let extras: Vec<_> = kept.iter().map(|kept| (STORE_KEY, kept)).collect();
        let stored = (store.profile()).set_extras_with_items(account, &extras, (filled, emptied));
        stored.map_err(|error| GrantError::World(error.into()))
    };
    let done = (world.registry).exchange_items(store, account, items, &starter, commit);
    let change = match done {
        Ok((change, ())) => change,
        Err(error) => {
            debug!(session = %session, %error, "a tiny quest's trade refused");
            return false;
        }
    };
    let mut frame: Vec<RawMessage> = first.into_iter().collect();
    if let Some(book) = book {
        if let Some(kept) = world.tiny_quests.held.get_mut(&session) {
            kept.book = book;
        }
        frame.extend(own_update(world, session));
    }
    world.end_pass();
    world.pass = Some(super::ById::default());
    world.route(change.events, None);
    world.deliver_frame(session, frame, Delivery::Reliable);
    world.end_pass();
    true
}

fn held(world: &WorldHost, session: SessionId) -> Option<Book> {
    let kept = world.tiny_quests.held.get(&session)?;
    Some(kept.book.clone())
}

/// `session`'s quests, read from the store at its first call or tick here; `None` when it is in no
/// world or they cannot be read.
fn load(world: &mut WorldHost, store: &mut Store, session: SessionId) -> Option<()> {
    let member = world.members.get(&session)?;
    let (account, joined) = (member.account, member.joined);
    let kept = world.tiny_quests.held.get(&session);
    if kept.is_some_and(|kept| kept.joined == joined) {
        return Some(());
    }
    let book: Book = world.read_extra(store, account, STORE_KEY)?;
    let is_empty = book.quests.is_empty();
    let levels = levels_update(member.entity.0, &book, book.experience.keys());
    let kept = Kept {
        joined,
        book,
        asked: None,
        told: Instant::now(),
    };
    world.tiny_quests.held.insert(session, kept);
    if !is_empty {
        let frame = own_update(world, session).into_iter().collect();
        world.deliver_frame(session, frame, Delivery::Reliable);
    }
    if let Some(levels) = levels {
        world.deliver_frame(session, vec![levels], Delivery::Reliable);
    }
    Some(())
}

/// The own update of `session`'s player: its list whole.
fn own_update(world: &WorldHost, session: SessionId) -> Option<RawMessage> {
    let kept = world.tiny_quests.held.get(&session)?;
    let entity = world.members.get(&session)?.entity.0;
    let now = world.registry.wall_ms(Instant::now());
    let rules = &world.registry.content().tiny_quests;
    let quests = kept.book.quests.iter();
    let quests = quests.map(|own| quest_value(rules, own, now)).collect();
    let mut delta = Delta::new(TINY_WIRE).ok()?;
    delta.set(0, Val::List(quests)).ok()?;
    delta.set(1, Val::I64(kept.book.next.max(1))).ok()?;
    let mut run = UpdateBuilder::new();
    run.push_delta(&delta);
    Some(protocol::entity_update(entity, &[run.bytes()]))
}

/// One quest as the client's list has it.
fn quest_value(rules: &TinyQuests, own: &Running, now: i64) -> Val {
    let names = |names: &[String]| Val::List(names.iter().cloned().map(Val::Str).collect());
    let state = if own.done { COMPLETED } else { ACTIVE };
    let claims = own.claims.iter().map(|(claim, count)| {
        let one = Obj::new().with(0, Val::Int(*count));
        Val::Obj(one.with(1, Val::Str(claim.clone())))
    });
    let quest = rules.quests.get(&own.quest);
    let (name, about) = quest.map_or(("", ""), |quest| (&quest.name, &quest.description));
    let value = Obj::new()
        .with(0, Val::Str(own.quest.clone()))
        .with(1, Val::I64(own.id))
        .with(2, Val::I64(own.began))
        .with(3, Val::F32(own.total()))
        .with(4, Val::F32(own.left(now)))
        .with(5, Val::Int(state))
        .with(6, names(&own.allies))
        .with(7, names(&own.items))
        .with(8, Val::List(claims.collect()))
        .with(12, Val::Str(name.to_owned()))
        .with(13, Val::Str(about.to_owned()))
        .with(14, Val::F32(own.experience));
    Val::Obj(match &own.special {
        Some(special) => value.with(16, Val::Str(special.clone())),
        None => value,
    })
}

/// Each tick at `now`: the quests of the players new here read, those whose time is over done, and
/// each second the time left told. The original told it with every update; the client shows seconds.
pub(crate) fn follow(world: &mut WorldHost, store: &mut Store, now: Instant) {
    if !is_on(world) {
        world.switches.remove(&Switch::TinyQuests);
        return;
    }
    world.switches.insert(Switch::TinyQuests);
    let members = &world.members;
    let joined = |session: &SessionId| members.get(session).map(|member| member.joined);
    let held = &mut world.tiny_quests.held;
    held.retain(|session, kept| joined(session) == Some(kept.joined));
    let new: Vec<SessionId> = (world.members.keys())
        .filter(|session| !held.contains_key(session))
        .copied()
        .collect();
    for session in new {
        load(world, store, session);
    }
    let now_ms = world.registry.wall_ms(now);
    let (mut over, mut told) = (Vec::new(), Vec::new());
    for (session, kept) in &mut world.tiny_quests.held {
        let mut running = kept.book.quests.iter().filter(|own| !own.done).peekable();
        if running.peek().is_none() {
            continue;
        }
        if running.any(|own| own.ends <= now_ms) {
            over.push(*session);
        } else if now.saturating_duration_since(kept.told).as_millis() >= 1000 {
            kept.told = now;
            told.push(*session);
        }
    }
    for session in over {
        let Some(mut book) = self::held(world, session) else {
            continue;
        };
        let quests = book.quests.iter_mut();
        let ended = quests.filter(|own| !own.done && own.ends <= now_ms);
        let ended = ended.map(|own| own.done = true).count();
        if trade(world, store, session, Some(book), (&[], &[])) {
            (0..ended).for_each(|_| completed(world, session, false));
        }
    }
    for session in told {
        if let Some(update) = time_update(world, session, now_ms) {
            world.deliver_frame(session, vec![update], Delivery::Reliable);
        }
    }
}

/// The time left of each running quest of `session`'s player.
fn time_update(world: &WorldHost, session: SessionId, now: i64) -> Option<RawMessage> {
    let kept = world.tiny_quests.held.get(&session)?;
    let entity = world.members.get(&session)?.entity.0;
    let mut delta = Delta::new(TINY_WIRE).ok()?;
    let quests = &kept.book.quests;
    for (at, own) in quests.iter().enumerate().filter(|(_, own)| !own.done) {
        let left = Val::Obj(Obj::new().with(4, Val::F32(own.left(now))));
        delta
            .set_index(0, quests.len() as u64, at as u64, left)
            .ok()?;
    }
    let mut run = UpdateBuilder::new();
    run.push_delta(&delta);
    Some(protocol::entity_update(entity, &[run.bytes()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The client's own bytes of a payment: an object, its item under 0 and its count under 1.
    #[test]
    fn tokens_of_a_start_are_read() {
        let bytes = |item: &str, count: u8| {
            let mut out = vec![0x08, item.len() as u8];
            out.extend(item.as_bytes());
            out.extend([0x10, count << 1, 0x1e]);
            Param::text(out)
        };
        let token = bytes("item/zq/token", 30);
        assert_eq!(paid(Some(&token)), Some(30));
        assert_eq!(paid(Some(&bytes("", 0))), None);
        assert_eq!(paid(Some(&Param::text("item/zq/token"))), None);
        assert_eq!(paid(None), None);

        // The whole start, as Embark and as Insta Complete: one claim, so two values for it.
        let start = |token: Param| {
            let list = |all: Vec<Param>| Param::List(all);
            start_of(&[
                Param::text("zq_errand"),
                Param::F32(300.0),
                list(vec![Param::text("collections/pet/zq_ally")]),
                list(Vec::new()),
                list(vec![Param::Int(2)]),
                Param::text("zq_box"),
                bytes("item/zq/fee", 10),
                Param::F32(7.5),
                Param::Uint(0),
                token,
                Param::text(""),
                Param::Int(1),
            ])
        };
        let at_once = |asked: Option<Asked>| match asked {
            Some(Asked::Start { at_once, .. }) => at_once,
            _ => panic!("a start"),
        };
        assert!(at_once(start(token)));
        assert!(!at_once(start(bytes("", 0))));
    }
}
