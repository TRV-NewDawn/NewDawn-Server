//! The live map of one world: what is on it, made once for all who look, and its public page and stream, which whoever
//! has a link's key may open. That page names only the players who agreed to it.

mod ground;

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use libretrv_admin::Feature;
use libretrv_admin::http::{Cache, Method, Request, Response};
use libretrv_admin::world_map::{MapDungeon, MapPlayer, WorldMap};
use libretrv_store::{AccountId, StoreError, WorldId};
use libretrv_world::AdventureGround;
use serde_json::json;
use time::OffsetDateTime;
use tokio::net::TcpStream;
use tokio::time::Instant;
use tracing::warn;

use super::page::{HEAD, JOIN_POLICY, SERVER};
use super::viewers::{self, Kept, NotNow, Place, Viewers, Watch, event};
use super::{Web, api, open};
use crate::server::Shared;
use crate::texts::{Html, for_script, t};
use crate::world::Instance;
use crate::world::host::WorldHost;
pub(crate) use ground::Drawn;
pub(crate) use ground::kind;

/// Where the public maps are: the link's key follows.
pub(crate) const ROOT: &str = "/map/";
/// The scripts of the page: its own, and what draws the map there and in the admin page.
const SCRIPT: &str = "/map.js";
const DRAWS: &str = "/worldmap.js";

/// How old a map may be.
const EVERY: Duration = Duration::from_secs(3);
/// How long a world may take to say what is in it.
const SLOWEST: Duration = Duration::from_secs(5);
/// Looks that may fail one after another before a viewer is sent away.
const FAILURES: u32 = 10;

/// The maps that someone looks at, and who does by a public link.
#[derive(Default)]
pub(crate) struct Maps {
    worlds: Kept<WorldId, Seen>,
    /// The last ground of each world, drawn, with its number.
    grounds: AtomicU64,
    viewers: Arc<Viewers>,
}

impl Maps {
    /// Has all who look see at once what an admin or a player changed.
    pub(crate) fn renew(&self) {
        self.worlds.renew();
    }
}

/// A world as it was a moment ago.
pub(crate) struct Seen {
    world: WorldId,
    /// The instance it is of, for its world may end and another take its number.
    instance: Weak<Instance>,
    drawn: Option<Arc<Drawn>>,
    map: WorldMap,
    /// The keys of its links, and when each ends.
    links: Vec<(String, OffsetDateTime)>,
    told: Told,
}

/// What the public page is told, in parts: each is sent again only when it changed.
#[derive(Clone)]
struct Told {
    ground: Arc<str>,
    dungeons: Arc<str>,
    players: Arc<str>,
}

impl Seen {
    /// The map for the admins.
    pub(crate) fn map(&self, places_only: bool) -> WorldMap {
        let mut map = self.map.clone();
        if !places_only {
            map.ground = (self.drawn.as_ref()).map(|drawn| (*drawn.ground).clone());
        }
        map
    }

    fn open_to(&self, key: &str) -> bool {
        let now = OffsetDateTime::now_utc();
        let mut links = self.links.iter();
        links.any(|(known, ends)| known == key && *ends > now)
    }
}

/// What a world's thread says is in it.
pub(crate) struct Inside {
    pub(crate) ground: Option<Arc<AdventureGround>>,
    spawn: [i32; 2],
    pub(crate) players: Vec<(AccountId, Option<String>, [i32; 3])>,
    cleared: HashSet<[i32; 3]>,
    /// The dungeons found past those that the map has from the start.
    found: Vec<([i32; 3], MapDungeon)>,
}

impl Inside {
    /// Copies what a world's thread has at hand, so that it is soon back at work.
    pub(crate) fn of(host: &WorldHost, world: WorldId) -> Option<Self> {
        let instance = host.registry().instance(world)?;
        let ground = instance.adventure_ground();
        let found = ground.iter().flat_map(|ground| {
            let found = instance.found_dungeons().iter();
            found.map(|(_, dungeon)| (dungeon.origin, ground::dungeon(ground, dungeon)))
        });
        let found = found.collect();
        let spawn = instance.spawn().block()?;
        let players = instance.players().filter_map(|(_, player)| {
            let at = player.position.block()?;
            Some((player.account, player.name, [at.x, at.y, at.z]))
        });
        Some(Self {
            spawn: [spawn.x, spawn.z],
            players: players.collect(),
            cleared: instance.cleared_dungeons().copied().collect(),
            found,
            ground,
        })
    }

    pub(crate) fn dungeons(&self, drawn: Option<&Drawn>) -> Vec<MapDungeon> {
        let known = drawn.into_iter().flat_map(|drawn| &drawn.dungeons);
        let dungeons = known.chain(&self.found);
        let dungeons = dungeons.map(|(origin, dungeon)| MapDungeon {
            cleared: self.cleared.contains(origin),
            ..dungeon.clone()
        });
        dungeons.collect()
    }
}

/// The map of `world`, at most [`EVERY`] old; `None` while the world is not served.
pub(crate) async fn look(shared: &Shared, world: WorldId) -> Result<Option<Arc<Seen>>, NotNow> {
    let Some(instance) = shared.worlds.get(world) else {
        return Ok(None);
    };
    let make = |before: Option<Arc<Seen>>| {
        let before =
            before.filter(|before| std::ptr::eq(before.instance.as_ptr(), Arc::as_ptr(&instance)));
        see(shared, Arc::clone(&instance), before)
    };
    shared.maps.worlds.get(&world, EVERY, make).await
}

async fn see(
    shared: &Shared,
    instance: Arc<Instance>,
    before: Option<Arc<Seen>>,
) -> Result<Option<Seen>, NotNow> {
    let world = instance.world.id;
    let asked = instance
        .host
        .call_chore(move |_, host| Inside::of(host, world));
    let inside = match tokio::time::timeout(SLOWEST, asked).await {
        Ok(Ok(Some(inside))) => inside,
        Ok(Ok(None)) => return Ok(None),
        Ok(Err(_)) | Err(_) => {
            warn!(%world, "a world did not say what is on its map");
            return Err(NotNow);
        }
    };
    let accounts: Vec<AccountId> = inside
        .players
        .iter()
        .map(|(account, ..)| *account)
        .collect();
    let now = OffsetDateTime::now_utc();
    let read = shared
        .store
        .call(move |store| {
            let links = store.maps().links(now)?;
            Ok::<_, StoreError>((links, store.visibility().of_all(&accounts)?))
        })
        .await;
    let Ok(Ok((links, agreed))) = read else {
        return Err(NotNow);
    };

    let drawn = match &inside.ground {
        None => None,
        Some(ground) => {
            let known = before.as_ref().and_then(|before| before.drawn.clone());
            match known.filter(|known| known.is_of(ground)) {
                Some(known) => Some(known),
                None => {
                    let ground = Arc::clone(ground);
                    let drawn = tokio::task::spawn_blocking(move || Drawn::of(&ground));
                    Some(Arc::new(drawn.await.map_err(|_| NotNow)?))
                }
            }
        }
    };
    let same = before
        .as_ref()
        .filter(|before| match (&before.drawn, &drawn) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            (None, None) => true,
            _ => false,
        });
    let ground_id = match same {
        Some(before) => before.map.ground_id,
        None => shared.maps.grounds.fetch_add(1, Ordering::Relaxed) + 1,
    };
    let dungeons = inside.dungeons(drawn.as_deref());
    let shown = |account| {
        let seen = agreed.get(account);
        seen.filter(|seen| seen.shows.on_maps)
    };
    let mut named: Vec<_> = (inside.players.iter())
        .filter_map(|(account, _, [x, _, z])| Some((&shown(account)?.name, [*x, *z])))
        .collect();
    named.sort_unstable();
    let others = inside.players.len() - named.len();
    let players = json!({
        "players": named.iter().map(|(name, at)| json!({"name": name, "at": at})).collect::<Vec<_>>(),
        "others": others,
    });
    let mut everyone: Vec<MapPlayer> = (inside.players.iter())
        .map(|(account, name, at)| MapPlayer {
            account: libretrv_admin::AccountId(account.0.unsigned_abs()),
            name: name.clone(),
            at: *at,
            public: shown(account).is_some(),
        })
        .collect();
    everyone.sort_by_key(|player| player.account);
    let map = WorldMap {
        world: libretrv_admin::WorldId(world.0.unsigned_abs()),
        name: instance.world.name.clone(),
        ground_id,
        ground: None,
        mapped: drawn.is_some(),
        spawn: inside.spawn,
        dungeons,
        players: everyone,
    };
    let told = Told::of(&map, drawn.as_deref(), &players);
    Ok(Some(Seen {
        world,
        told: told.or(before.as_ref().map(|before| &before.told)),
        links: (links.into_iter())
            .filter(|link| link.world == world)
            .map(|link| (link.key, link.ends_at))
            .collect(),
        instance: Arc::downgrade(&instance),
        drawn,
        map,
    }))
}

impl Told {
    fn of(map: &WorldMap, drawn: Option<&Drawn>, players: &serde_json::Value) -> Self {
        let ground = json!({
            "ground": drawn.map(|drawn| &*drawn.ground),
            "mapped": map.mapped,
            "spawn": map.spawn,
        });
        // Not the kits: those names are the game files'.
        let dungeons = map.dungeons.iter().map(|dungeon| {
            json!({
                "kind": dungeon.kind,
                "biome": dungeon.biome,
                "at": dungeon.at,
                "cleared": dungeon.cleared,
            })
        });
        Self {
            ground: event("ground", &ground),
            dungeons: event("dungeons", &json!(dungeons.collect::<Vec<_>>())),
            players: event("players", players),
        }
    }

    /// The same, with the texts of `before` where they say the same.
    fn or(self, before: Option<&Self>) -> Self {
        let Some(before) = before else { return self };
        let keep = |new: Arc<str>, old: &Arc<str>| if new == *old { Arc::clone(old) } else { new };
        Self {
            ground: keep(self.ground, &before.ground),
            dungeons: keep(self.dungeons, &before.dungeons),
            players: keep(self.players, &before.players),
        }
    }
}

/// Whether `text` can be a link's key.
pub(super) fn is_key(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The world that the link with `key` shows, while it works.
async fn world_of(shared: &Shared, key: &str) -> Option<Arc<Seen>> {
    if !shared.feature_on(Feature::WorldMap) || !is_key(key) {
        return None;
    }
    let typed = key.to_owned();
    let now = OffsetDateTime::now_utc();
    let read = shared
        .store
        .call(move |store| store.maps().with_key(&typed, now));
    let link = read.await.ok()?.ok()??;
    let seen = look(shared, link.world).await.ok()??;
    seen.open_to(key).then_some(seen)
}

fn gone() -> Response {
    Response::text(
        404,
        "this map is not there: its link ended, or the world is closed",
    )
}

/// The page of a map and its scripts.
pub(super) async fn route(
    shared: &Shared,
    web: &Web,
    client: IpAddr,
    request: &Request,
) -> Option<Response> {
    let path = request.path.as_str();
    if request.method != Method::Get {
        return None;
    }
    let script = match path {
        SCRIPT => Some(include_str!("map/map.js")),
        DRAWS => Some(include_str!(
            "../../../libretrv-admin-gui/assets/worldmap.js"
        )),
        _ => None,
    };
    if let Some(script) = script.filter(|_| shared.feature_on(Feature::WorldMap)) {
        let script = Response::new(200, "text/javascript; charset=utf-8", script);
        return Some(script.with_cache(Cache::Minute));
    }
    let key = path.strip_prefix(ROOT)?;
    let taken = web.pages.take(client, open::PER_MINUTE, Instant::now());
    if !taken.passed {
        return Some(api::past(taken));
    }
    Some(match world_of(shared, key).await {
        Some(seen) => page(&seen.map.name, key),
        None => gone(),
    })
}

/// What the scripts say.
fn words() -> Html {
    for_script(&[
        ("live", t!("map.live")),
        ("over", t!("map.over")),
        ("not_known", t!("map.not_known")),
        ("no_dungeons", t!("map.no_dungeons")),
        ("nobody", t!("map.nobody")),
        ("lost", t!("map.lost")),
        ("others", t!("map.others")),
        ("more_others", t!("map.more_others")),
        ("lairs", t!("map.lairs")),
        ("recipes", t!("map.recipes")),
        ("crowds", t!("map.crowds")),
        ("outposts", t!("map.outposts")),
        ("large", t!("map.large")),
        ("ships", t!("map.ships")),
        ("places", t!("map.places")),
        ("lair", t!("map.lair")),
        ("recipe", t!("map.recipe")),
        ("crowd", t!("map.crowd")),
        ("outpost", t!("map.outpost")),
        ("dungeon", t!("map.dungeon")),
        ("ship", t!("map.ship")),
        ("prop", t!("map.prop")),
        ("tally", t!("map.tally")),
        ("cleared", t!("map.cleared")),
        ("not_cleared", t!("map.not_cleared")),
        ("no_biome", t!("map.no_biome")),
        ("other_land", t!("map.other_land")),
        ("arrive", t!("map.arrive")),
        ("no_name", t!("map.no_name")),
        ("says", t!("map.says")),
        ("legend", t!("map.legend")),
        ("no_land", t!("map.no_land")),
        ("further", t!("map.further")),
        ("away", t!("map.away")),
    ])
}

fn page(world: &str, key: &str) -> Response {
    let title = t!("map.title", world);
    let words = words();
    let style = concat!(
        include_str!("page.css"),
        include_str!("open/open.css"),
        include_str!("map/map.css")
    );
    let body = format!(
        "{HEAD}<title>{title}: {SERVER}</title><meta name=\"robots\" content=\"noindex\">\
<style>{style}</style><script type=\"module\" src=\"{SCRIPT}\"></script></head>\
<body class=\"open world\"><header class=\"board\"><div class=\"top\"><p class=\"brand\"><a href=\"/\">{SERVER}</a></p></div>\
<h1>{title}</h1><p id=\"state\" role=\"status\">{t_loading}</p></header>\
<main data-live=\"{ROOT}{key}/live\"{words}><div id=\"map\"></div>\
<div class=\"beside\"><section><h2>{t_players}</h2><div id=\"players\"></div></section>\
<section><h2>{t_dungeons}</h2><div id=\"dungeons\"></div></section></div></main>\
<noscript><p class=\"message\">{t_needs_script}</p></noscript></body></html>\n",
        t_loading = t!("map.loading"),
        t_players = t!("open.players"),
        t_dungeons = t!("map.dungeons"),
        t_needs_script = t!("map.needs_script")
    );
    Response::new(200, "text/html; charset=utf-8", body).with_policy(JOIN_POLICY)
}

/// The key of the link whose stream `path` is.
pub(super) fn stream(path: &str) -> Option<&str> {
    path.strip_prefix(ROOT)?.strip_suffix("/live")
}

/// One who watches a map.
pub(super) struct Viewer {
    shared: Arc<Shared>,
    place: Place,
    client: IpAddr,
    look: Look,
}

/// Lets `client` watch the map of the link with `key`; else the refusal.
pub(super) async fn open(
    shared: &Arc<Shared>,
    web: &Web,
    client: IpAddr,
    request: &Request,
    key: &str,
) -> Result<Viewer, Response> {
    let taken = web.pages.take(client, open::PER_MINUTE, Instant::now());
    if !taken.passed {
        return Err(api::past(taken));
    }
    let seen = world_of(shared, key).await.ok_or_else(gone)?;
    let Some(place) = Place::take(&shared.maps.viewers, client) else {
        let why = "too many watch already; close another map or try again later";
        return Err(Response::text(429, why).with_header("Retry-After", "60"));
    };
    if request.head_only {
        return Err(Response::new(200, "text/event-stream", ""));
    }
    Ok(Viewer {
        shared: Arc::clone(shared),
        place,
        client,
        look: Look {
            shared: Arc::clone(shared),
            world: seen.world,
            key: key.to_owned(),
            has: None,
            failures: 0,
        },
    })
}

impl Viewer {
    pub(super) async fn run(self, stream: TcpStream) {
        let changed = &self.shared.maps.worlds.changed;
        let who = (self.place, self.client);
        viewers::run(&self.shared, who, stream, changed, self.look).await;
    }
}

struct Look {
    shared: Arc<Shared>,
    world: WorldId,
    key: String,
    has: Option<Told>,
    failures: u32,
}

impl Watch for Look {
    const EVERY: Duration = EVERY;

    async fn next(&mut self) -> Option<String> {
        if !self.shared.feature_on(Feature::WorldMap) {
            return None;
        }
        let Ok(seen) = look(&self.shared, self.world).await else {
            self.failures += 1;
            return (self.failures < FAILURES).then(String::new);
        };
        self.failures = 0;
        let seen = seen.filter(|seen| seen.open_to(&self.key))?;
        let mut new = String::new();
        let has = self.has.replace(seen.told.clone());
        let mut tell = |now: &Arc<str>, before: Option<&Arc<str>>| {
            if before.is_none_or(|before| !Arc::ptr_eq(before, now)) {
                new.push_str(now);
            }
        };
        let has = has.as_ref();
        tell(&seen.told.ground, has.map(|has| &has.ground));
        tell(&seen.told.dungeons, has.map(|has| &has.dungeons));
        tell(&seen.told.players, has.map(|has| &has.players));
        Some(new)
    }
}
