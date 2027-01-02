//! What trvd's HTTP API reads of the worlds' content and of a player (`crate::web::api`).

use std::collections::BTreeMap;
use std::time::Instant;

use libretrv_admin::{CollectionKindName, ContainerName, Timestamp};
use libretrv_content::tables::{BoardSource, Modifier, item_rarity};
use libretrv_store::claims::{CLAIMED, UNCLAIMED};
use libretrv_store::{AccountId, ListingState, Store, StoreError};
use libretrv_world::WorldError;
use libretrv_world::crafting::next_reset;
use libretrv_world::gear::StatKind;
use libretrv_world::inventory::{ItemData, stored_data};
use serde::Serialize;
use serde_json::{Value, json};

use super::WorldHost;
use super::progress::{BATTLE_MASTERY_KEY, GEODE_MASTERY_KEY, MASTERY_KEY};
use crate::protocol::BoardRow;
use crate::world::classes::{CLASS_ENUM_NAMES, CLASS_NUMBERS};
use crate::world::content::Welcome;

/// A tracked leaderboard.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ApiBoard {
    pub(crate) id: i64,
    pub(crate) name: String,
    /// `never`, `daily` or `weekly`: when it starts again.
    pub(crate) resets: &'static str,
    /// `players` or `clubs`.
    pub(crate) ranks: &'static str,
    /// Whether the lowest score is first (the time of a Shadow Tower clear).
    pub(crate) lowest_first: bool,
}

/// What an item is up for on the Marketplace in one currency.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ApiPrice {
    pub(crate) item: String,
    pub(crate) name: Option<String>,
    pub(crate) currency: String,
    pub(crate) currency_name: Option<String>,
    pub(crate) listings: u32,
    /// How many of it they hold together.
    pub(crate) count: i64,
    pub(crate) lowest_each: f64,
    pub(crate) average_each: f64,
}

/// An ended contest.
#[derive(Clone, Debug)]
pub(crate) struct ApiContest {
    pub(crate) board: i64,
    pub(crate) name: String,
    /// `daily` or `weekly`.
    pub(crate) period: &'static str,
    pub(crate) ended_at: Option<String>,
    /// The first place first.
    pub(crate) winners: Vec<ApiWinner>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ApiWinner {
    pub(crate) rank: i64,
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) score: f64,
}

/// The end of a period of a board, 0 for one that never resets, and its rows.
pub(crate) type ApiRanking = (i64, Vec<BoardRow>);

/// The class of client number `number`, as the game's own files name it.
fn class_name(number: i64) -> Option<&'static str> {
    let at = CLASS_NUMBERS.iter().position(|(n, _)| *n == number)?;
    CLASS_ENUM_NAMES.get(at).copied()
}

/// How many of a player's trades an app reads.
const TRADES: usize = 100;
pub(crate) const DAY_MS: i64 = 86_400_000;

/// Unix milliseconds as text.
pub(crate) fn time_of(ms: i64) -> Option<String> {
    Timestamp::from_unix_seconds(ms.div_euclid(1000)).map(|at| at.to_string())
}

impl WorldHost {
    /// Every tracked board, by id.
    pub(crate) fn api_boards(&self) -> Vec<ApiBoard> {
        let content = self.registry.content();
        let boards = content.leaderboards.boards.values();
        boards
            .filter(|board| self.boards.tracks(board.id))
            .map(|board| ApiBoard {
                id: board.id,
                name: self.board_name(board.id),
                resets: match self.boards.reset(board.id) {
                    Some(1) => "daily",
                    Some(2) => "weekly",
                    _ => "never",
                },
                ranks: if self.boards.ranks_clubs(board.id) {
                    "clubs"
                } else {
                    "players"
                },
                lowest_first: matches!(board.source, BoardSource::Tower { .. }),
            })
            .collect()
    }

    pub(super) fn board_name(&self, board: i64) -> String {
        let content = self.registry.content();
        let board = content.leaderboards.boards.get(&board);
        let name = board.map(|board| content.text(&board.name).unwrap_or(&board.name));
        name.unwrap_or_default().to_owned()
    }

    /// What the Marketplace shows a player who searches it, item by item.
    pub(crate) fn api_market(&self, store: &mut Store) -> Result<Vec<ApiPrice>, StoreError> {
        let now = self.registry.wall_ms(Instant::now());
        let rules = &self.registry.content().trading.market;
        let shown = now.saturating_sub(rules.shows_after_ms());
        let prices = store.market().summary(shown, now)?.into_iter();
        let prices = prices.map(|priced| ApiPrice {
            name: self.item_text(&priced.prefab),
            item: priced.prefab,
            currency_name: self.item_text(&priced.currency),
            currency: priced.currency,
            listings: priced.listings,
            count: priced.count,
            lowest_each: priced.lowest,
            average_each: priced.mean,
        });
        let mut prices: Vec<ApiPrice> = prices.collect();
        prices.sort_by_cached_key(|price| {
            let name = price.name.as_ref().unwrap_or(&price.item);
            (name.to_lowercase(), price.item.clone())
        });
        Ok(prices)
    }

    /// Adds what the Marketplace asks now to its prices of today.
    pub(crate) fn keep_market_day(&self, store: &mut Store) -> Result<(), StoreError> {
        let now = self.registry.wall_ms(Instant::now());
        let rules = &self.registry.content().trading.market;
        let shown = now.saturating_sub(rules.shows_after_ms());
        let prices = store.market().summary(shown, now)?;
        store.market().keep_day(now.div_euclid(DAY_MS), prices)
    }

    /// What the Marketplace asked for `item` on each day kept, by currency; `None` for an item that is none.
    pub(crate) fn api_market_days(
        &self,
        store: &mut Store,
        item: &str,
    ) -> Result<Option<Value>, StoreError> {
        let days = store.market().days(item)?;
        if days.is_empty() && self.registry.content().items.get(item).is_none() {
            return Ok(None);
        }
        let currencies = days.chunk_by(|one, next| one.currency == next.currency);
        let currencies = currencies.map(|days| {
            let currency = &days[0].currency;
            let days = days.iter().map(|day| {
                let at = time_of(day.day * DAY_MS);
                json!({
                    "day": at.as_deref().and_then(|at| at.get(..10)),
                    "lowest_each": day.lowest,
                    "average_each": day.mean,
                    "listings": day.listings,
                    "count": day.count,
                })
            });
            json!({
                "currency": currency,
                "currency_name": self.item_text(currency),
                "days": days.collect::<Vec<_>>(),
            })
        });
        Ok(Some(json!({
            "item": item,
            "name": self.item_text(item),
            "currencies": currencies.collect::<Vec<_>>(),
        })))
    }

    /// What the calendar has on now and in the `days` after, the first to start first. What an admin turned on by
    /// hand has no end.
    pub(crate) fn api_events(&self, days: i64) -> Vec<Value> {
        let now = self.registry.wall_ms(Instant::now());
        let content = self.registry.content();
        let planned = self.calendar.planned(now, days).into_iter();
        let planned = planned.map(|planned| {
            let text = |key: fn(&Welcome) -> &String| {
                planned
                    .welcome
                    .and_then(|welcome| content.text(key(welcome)))
                    .map(|text| text.replace("\\n", " "))
            };
            json!({
                "kind": planned.kind,
                "key": planned.key,
                "name": text(|welcome| &welcome.name),
                "description": text(|welcome| &welcome.description),
                "percent": planned.percent,
                "on": planned.window.is_none_or(|(start, _)| start <= now),
                "starts_at": planned.window.and_then(|(start, _)| time_of(start)),
                "ends_at": planned.window.and_then(|(_, end)| time_of(end)),
            })
        });
        planned.collect()
    }

    /// The ranking of tracked board `board` now, or with `last` in the period before, without the players who are
    /// never seen or want to be left off; the others keep their places.
    pub(crate) fn api_ranking(
        &mut self,
        store: &mut Store,
        board: i64,
        last: bool,
    ) -> Result<ApiRanking, StoreError> {
        let now = self.registry.wall_ms(Instant::now());
        let reset = self.boards.reset(board).unwrap_or_default();
        let (ends, wall) = match next_reset(reset, now) {
            None => (0, now),
            Some(ends) if last => {
                let before = 2 * ends - next_reset(reset, ends).unwrap_or(ends);
                (before, before - 1)
            }
            Some(ends) => (ends, now),
        };
        let mut rows = self.ranked(store, board, wall)?;
        if !self.boards.ranks_clubs(board) {
            let accounts: Vec<_> = rows.iter().map(|row| AccountId(row.id)).collect();
            let seen = store.visibility().of_all(&accounts)?;
            rows.retain(|row| {
                let seen = seen.get(&AccountId(row.id));
                seen.is_some_and(|seen| !seen.shows.off_boards)
            });
        }
        Ok((ends, rows))
    }

    /// What other players see of `account`, whose name is `name`.
    pub(crate) fn api_player(
        &self,
        store: &mut Store,
        account: AccountId,
        name: Option<&str>,
    ) -> Result<Value, StoreError> {
        let content = self.registry.content();
        let boards = &content.leaderboards.boards;
        let now = self.registry.wall_ms(Instant::now());
        let mut ranks = BTreeMap::new();
        for score in store.metrics().scores(account, now)? {
            if let Some(BoardSource::PowerRankClass { class }) =
                boards.get(&score.board).map(|board| &board.source)
            {
                ranks.insert(*class, score.score.round() as i64);
            }
        }
        let classes: Vec<Value> = (store.profile().characters(account)?.into_iter())
            .filter_map(|class| {
                let number = i64::from(class.class_id);
                let key = class_name(number)?;
                let class_entry = content.classes.by_key(&key.to_ascii_lowercase());
                Some(json!({
                    "class": key,
                    "name": class_entry.and_then(|entry| entry.display_name.as_ref()),
                    "level": class.level,
                    "paragon": class.prestige,
                    "power_rank": ranks.get(&number),
                }))
            })
            .collect();
        let mut mastery = |key| -> Result<i64, StoreError> {
            let kept = store.profile().extra(account, key)?;
            let level = kept.and_then(|kept| kept.get("level").and_then(Value::as_i64));
            Ok(level.unwrap_or(1).max(1))
        };
        let mastery = json!({
            "trv": mastery(MASTERY_KEY)?,
            "geode": mastery(GEODE_MASTERY_KEY)?,
            "battle": mastery(BATTLE_MASTERY_KEY)?,
        });
        let club = self.club_badge(account).primary;
        Ok(json!({
            "id": account.0,
            "name": name,
            "mastery": mastery,
            "power_rank": ranks.values().max(),
            "classes": classes,
            "club": club.map(|(id, name)| json!({"id": id.0, "name": name})),
        }))
    }

    /// `account`'s badges, each at its highest rank, and its titles, the worn ones first.
    pub(crate) fn api_honours(
        &mut self,
        store: &mut Store,
        account: AccountId,
    ) -> Result<(Vec<Value>, Vec<Value>), StoreError> {
        let badges = self.badges_of(store, account)?;
        let content = self.registry.content();
        let badges = badges.into_iter().filter_map(|badge| {
            let rank = badge.paid?;
            let prefab = content.badges.prefab(&badge.group, rank);
            let name = prefab.and_then(|prefab| self.item_text(prefab));
            Some(json!({"badge": badge.group, "rank": rank, "name": name}))
        });
        let mut titles = store.titles().list(account)?;
        titles.sort_by_key(|held| held.worn == 0);
        let titles = titles.into_iter().map(|held| {
            let known = self.titles.get(&held.title);
            let name = known.and_then(|title| content.text(&title.name).or(title.plain_name()));
            json!({"title": held.title, "name": name, "worn": held.worn != 0})
        });
        Ok((badges.collect(), titles.collect()))
    }

    /// `account`'s items, but those it deleted; with what was rolled on each when `whole`.
    pub(crate) fn api_items(
        &mut self,
        store: &mut Store,
        account: AccountId,
        whole: bool,
    ) -> Result<Vec<Value>, WorldError> {
        let (held, _) = self.held_items(store, account)?;
        let items = held.items().filter_map(|(kind, slot, held)| {
            let container = crate::admin::container_name(kind)?;
            (container != ContainerName::Deleted).then(|| {
                let mut item = json!({
                    "container": container,
                    "slot": slot,
                    "item": held.item.prefab,
                    "name": self.item_text(&held.item.prefab),
                    "count": held.count,
                });
                if whole {
                    item["details"] = self.details(&held.item.data);
                }
                item
            })
        });
        Ok(items.collect())
    }

    /// What an item holds beyond its prefab, null for a plain one.
    fn details(&self, data: &ItemData) -> Value {
        let stats = |stats: &[Modifier]| -> Vec<Value> {
            let stat = |stat: &Modifier| {
                let kind = StatKind {
                    stat: stat.stat,
                    op: stat.op,
                };
                json!({"stat": kind.name(), "amount": stat.amount})
            };
            stats.iter().map(stat).collect()
        };
        match data {
            ItemData::Plain => Value::Null,
            ItemData::Gear(gear) => {
                let names = &self.registry.content().names;
                let style = gear
                    .look
                    .as_ref()
                    .and_then(|look| names.get(&look.name_key));
                json!({
                    "kind": "gear",
                    "rarity": item_rarity::name(gear.rarity),
                    "level": gear.level,
                    "style": style,
                    "stats": stats(&gear.stats),
                })
            }
            ItemData::Gem(gem) => json!({
                "kind": "gem",
                "tier": gem.tier,
                "level": gem.level,
                "stats": stats(&gem.stats),
            }),
            ItemData::Fish(fish) => json!({
                "kind": "fish",
                "pounds": f64::from(fish.weight) / 100.0,
                "size": match fish.size {
                    0 => Some("average"),
                    1 => Some("trophy"),
                    2 => Some("silver"),
                    3 => Some("gold"),
                    _ => None,
                },
            }),
            ItemData::Reliquary(reliquary) => {
                json!({"kind": "reliquary", "charge": reliquary.charge})
            }
            ItemData::Upgraded(upgrades) => json!({"kind": "upgraded", "upgrades": upgrades.nodes}),
            ItemData::Linked(link) => json!({"kind": "linked", "world": link.world}),
        }
    }

    /// A stack that the store keeps, with what was rolled on it; `details` is null too when that does not read.
    fn stored_stack(&self, prefab: &str, count: u32, data: Option<&Value>) -> Value {
        let data = stored_data(data);
        json!({
            "item": prefab,
            "name": self.item_text(prefab),
            "count": count,
            "details": data.map_or(Value::Null, |data| self.details(&data)),
        })
    }

    /// `account`'s last trades. A partner that strangers never see has no name here.
    pub(crate) fn api_trades(
        &self,
        store: &mut Store,
        account: AccountId,
    ) -> Result<Vec<Value>, StoreError> {
        let trades = store.trades().recent(Some(account), TRADES)?;
        let partners: Vec<_> = (trades.iter())
            .flat_map(|trade| trade.between)
            .filter(|&partner| partner != account)
            .collect();
        let seen = store.visibility().of_all(&partners)?;
        let trades = trades.into_iter().map(|trade| {
            let own = usize::from(trade.between[0] != account);
            let stacks = |side: usize| -> Vec<Value> {
                let stacks = trade.gave[side].iter();
                stacks
                    .map(|stack| self.stored_stack(&stack.prefab, stack.count, stack.data.as_ref()))
                    .collect()
            };
            let at = Timestamp::from_unix_seconds(trade.at.unix_timestamp());
            json!({
                "at": at.map(|at| at.to_string()),
                "with": seen.get(&trade.between[1 - own]).map(|seen| &seen.name),
                "gave": stacks(own),
                "got": stacks(1 - own),
            })
        });
        Ok(trades.collect())
    }

    /// `account`'s listings on the Marketplace. Who bought one is not in them, as the game does not tell it either.
    pub(crate) fn api_listings(
        &self,
        store: &mut Store,
        account: AccountId,
        now: i64,
    ) -> Result<Vec<Value>, StoreError> {
        let listings = store.market().of_seller(account)?.into_iter();
        let listings = listings.map(|listing| {
            let mut shown =
                self.stored_stack(&listing.prefab, listing.count, listing.data.as_ref());
            let state = match listing.state {
                _ if listing.expired(now) => "expired",
                ListingState::Open => "open",
                ListingState::Sold => "sold",
                ListingState::Revoked => "revoked",
            };
            let more = json!({
                "slot": listing.slot,
                "currency": listing.currency,
                "currency_name": self.item_text(&listing.currency),
                "price": listing.price,
                "fee": listing.fee,
                "state": state,
                "listed_at": time_of(listing.listed_at),
                "ends_at": time_of(listing.ends_at),
                "sold_at": listing.sold_at.and_then(time_of),
                "to_claim": listing.owed,
            });
            if let (Value::Object(shown), Value::Object(more)) = (&mut shown, more) {
                shown.extend(more);
            }
            shown
        });
        Ok(listings.collect())
    }

    /// `account`'s Claims window.
    pub(crate) fn api_claims(
        &self,
        store: &mut Store,
        account: AccountId,
    ) -> Result<Vec<Value>, StoreError> {
        let claims = store.claims().list(account)?.into_iter();
        let claims = claims.filter(|claim| claim.shown).map(|claim| {
            let template = claim.template.as_deref();
            let known = template.and_then(|key| self.registry.content().claims.get(key));
            json!({
                "key": template,
                "name": known.and_then(|claim| self.claim_text(claim)),
                "state": match claim.state {
                    UNCLAIMED => "unclaimed",
                    CLAIMED => "claimed",
                    _ => "expired",
                },
                "given_at": time_of(claim.given_at),
                "expires_at": claim.expires_at.and_then(time_of),
            })
        });
        Ok(claims.collect())
    }

    /// `account`'s collections, recipes, badges and titles, or its collection of kind `only` alone.
    pub(crate) fn api_collections(
        &mut self,
        store: &mut Store,
        account: AccountId,
        only: Option<CollectionKindName>,
    ) -> Result<Value, WorldError> {
        let kinds = self.collections_of(store, account, None)?.kinds;
        let kinds: Vec<Value> = (kinds.into_iter())
            .filter_map(|held| {
                let kind = CollectionKindName::of(held.kind)?;
                if only.is_some_and(|only| only != kind) {
                    return None;
                }
                let entries = held.earned.iter().map(
                    |(key, _)| json!({"key": key, "name": self.collectable_text(held.kind, key)}),
                );
                Some(json!({
                    "kind": kind,
                    "owned": held.owned,
                    "total": held.total,
                    "entries": entries.collect::<Vec<_>>(),
                }))
            })
            .collect();
        if only.is_some() {
            return Ok(json!({"kinds": kinds}));
        }
        let recipes = self.recipes_of(store, account);
        let badges = self.badges_of(store, account)?;
        let badges = badges.into_iter().filter_map(|badge| {
            let rank = badge.paid?;
            Some(json!({"badge": badge.group, "rank": rank}))
        });
        let content = self.registry.content();
        let titles = store.titles().list(account)?.into_iter().map(|held| {
            let known = self.titles.get(&held.title);
            let name = known.and_then(|title| content.text(&title.name).or(title.plain_name()));
            json!({"title": held.title, "name": name, "worn": held.worn != 0})
        });
        Ok(json!({
            "kinds": kinds,
            "recipes": {
                "known": recipes.known,
                "total": recipes.total,
                "unlocked": recipes.unlocked,
            },
            "badges": badges.collect::<Vec<_>>(),
            "titles": titles.collect::<Vec<_>>(),
        }))
    }
}
