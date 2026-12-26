//! The showcase (`libretrv_store::showcase`): which builds a player may send, and the picture trvd draws of one from its
//! stored blocks. The drawing is away from the world threads and one at a time.

mod picture;

use std::sync::Arc;

use libretrv_content::tables::{ClubType, player_metric};
use libretrv_store::showcase::{Build, NewEntry, Submitted};
use libretrv_store::{AccountId, StoreError, WorldId};
use libretrv_world::BAND_BELOW;
use libretrv_world::clubs::Rank;
use libretrv_world::voxels::{VoxelSet, decode};
use tracing::warn;

use crate::schedule::now_ms;
use crate::server::Shared;
use crate::texts::say;
use picture::{Scene, colour};

/// The lowest rank that speaks for a club: Officer, under the vice president and the president.
const SPEAKS: u8 = 6;

/// The edge of the part of a club world that a picture shows, in storage cells of 32 blocks.
const WINDOW: i32 = 5;
/// The most storage cells drawn of a club world, several times what the window has up to the sky.
const CELLS_MAX: u32 = 1000;

/// The counter of the seconds played, which a voter needs.
pub(crate) fn played() -> Option<i64> {
    player_metric("SecondsLoggedIn")
}

/// A build a player may send.
pub(crate) struct Mine {
    /// How a form names it: `cornerstone-0` or `club-7`.
    pub(crate) key: String,
    pub(crate) name: String,
    build: Build,
    world: Option<WorldId>,
}

/// The builds `account` may send: its saved cornerstones, and the worlds of the clubs it speaks for.
pub(crate) async fn builds_of(shared: &Shared, account: AccountId) -> Option<Vec<Mine>> {
    let read = shared.store.call(move |store| {
        let cornerstones = store.cornerstones();
        Ok::<_, StoreError>((cornerstones.saved(account)?, cornerstones.names(account)?))
    });
    let (slots, names) = read.await.ok()?.ok()?;
    let mut builds: Vec<Mine> = slots
        .into_iter()
        .map(|slot| Mine {
            key: format!("cornerstone-{slot}"),
            name: match names.get(&slot) {
                Some(name) => say!(
                    "showcase.cornerstone_named",
                    number = (slot + 1).to_string(),
                    name
                )
                .into(),
                None => say!("showcase.cornerstone", number = (slot + 1).to_string()).into(),
            },
            build: Build::Cornerstone(slot),
            world: None,
        })
        .collect();
    let book = shared.clubs.read();
    for id in book.clubs_of(account) {
        let Some(club) = book.club(id) else { continue };
        let rank = club.members.get(&account).map(|member| member.rank);
        if club.kind == ClubType::World && rank.is_some_and(speaks) {
            builds.push(Mine {
                key: format!("club-{id}"),
                name: say!("showcase.club_world", club = club.name).into(),
                build: Build::Club(Some(id), club.name.clone()),
                world: Some(club.world),
            });
        }
    }
    Some(builds)
}

fn speaks(rank: Rank) -> bool {
    rank.get() >= SPEAKS
}

/// Whether `account` is a member of the club whose world `build` is, and so has no vote for it.
pub(crate) fn belongs_to(shared: &Shared, account: AccountId, build: &Build) -> bool {
    let Build::Club(Some(club), _) = build else {
        return false;
    };
    let book = shared.clubs.read();
    let member = book.club(*club).and_then(|club| club.members.get(&account));
    member.is_some_and(|member| member.rank.is_member())
}

/// Why an entry was not taken.
pub(crate) enum Refused {
    Store(Submitted),
    /// Nothing of the build is saved.
    Empty,
    Failed,
}

/// Draws `mine` and files it for `account` with `title` and `text`.
pub(crate) async fn submit(
    shared: &Arc<Shared>,
    account: AccountId,
    mine: Mine,
    title: String,
    text: String,
) -> Result<i64, Refused> {
    let club = match &mine.build {
        Build::Club(club, _) => *club,
        Build::Cornerstone(_) => None,
    };
    let may = shared
        .store
        .call(move |store| store.showcase().may_submit(account, club))
        .await;
    match may {
        Ok(Ok(Submitted::Filed(_))) => {}
        Ok(Ok(refused)) => return Err(Refused::Store(refused)),
        _ => return Err(Refused::Failed),
    }
    let png = {
        let Ok(_one) = shared.drawing.acquire().await else {
            return Err(Refused::Failed);
        };
        draw(shared, account, &mine).await?
    };
    let entry = NewEntry {
        build: mine.build,
        title,
        text,
        png,
    };
    let filed = shared
        .store
        .call(move |store| store.showcase().submit(account, &entry, now_ms()))
        .await;
    match filed {
        Ok(Ok(Submitted::Filed(id))) => Ok(id),
        Ok(Ok(refused)) => Err(Refused::Store(refused)),
        Ok(Err(error)) => {
            warn!(%account, %error, "a build was not filed");
            Err(Refused::Failed)
        }
        Err(_) => Err(Refused::Failed),
    }
}

/// The picture of `mine` as it is saved, as a PNG.
async fn draw(shared: &Arc<Shared>, account: AccountId, mine: &Mine) -> Result<Vec<u8>, Refused> {
    let blobs = match (&mine.build, mine.world) {
        (Build::Cornerstone(slot), _) => {
            let slot = *slot;
            let read = shared
                .store
                .call(move |store| store.cornerstones().latest(account, slot))
                .await;
            match read {
                Ok(Ok(Some(saved))) => vec![([0; 3], saved.voxel_blob)],
                Ok(Ok(None)) => return Err(Refused::Empty),
                _ => return Err(Refused::Failed),
            }
        }
        (Build::Club(..), Some(world)) => club_blobs(shared, world).await?,
        (Build::Club(..), None) => return Err(Refused::Failed),
    };
    let floor = match mine.build {
        Build::Cornerstone(_) => BAND_BELOW,
        Build::Club(..) => i32::MIN,
    };
    let content = shared.world_content.get();
    let drawn = tokio::task::spawn_blocking(move || {
        let mut scene = Scene::default();
        for (cell, blob) in blobs {
            let set = decode(&blob, &content.blocks)?;
            add(&mut scene, (cell, floor), &set, &content.blocks);
        }
        Ok::<_, libretrv_world::voxels::BlobError>(scene.png())
    });
    match drawn.await {
        Ok(Ok(Some(png))) => Ok(png),
        Ok(Ok(None)) => Err(Refused::Empty),
        Ok(Err(error)) => {
            warn!(%account, %error, "a build's stored blocks do not read; it has no picture");
            Err(Refused::Failed)
        }
        Err(_) => Err(Refused::Failed),
    }
}

/// The stored edits of the part of `world` with the most of them.
async fn club_blobs(shared: &Shared, world: WorldId) -> Result<Vec<([i32; 3], Vec<u8>)>, Refused> {
    let columns = shared
        .store
        .call(move |store| store.chunk_edits().sizes(world))
        .await;
    let Ok(Ok(sizes)) = columns else {
        return Err(Refused::Failed);
    };
    let Some(from) = picture::busiest(&sizes, WINDOW) else {
        return Err(Refused::Empty);
    };
    let read = shared
        .store
        .call(move |store| store.chunk_edits().within(world, from, WINDOW, CELLS_MAX))
        .await;
    match read {
        Ok(Ok(blobs)) => Ok(blobs),
        _ => Err(Refused::Failed),
    }
}

/// Puts the blocks of `set`, the storage cell `cell`, into `scene`, those under `floor` left out.
fn add(
    scene: &mut Scene,
    (cell, floor): ([i32; 3], i32),
    set: &VoxelSet,
    blocks: &libretrv_world::BlockCatalog,
) {
    let whole = |value: u32| i32::try_from(value).unwrap_or_default();
    for (local, id) in set.blocks() {
        let at = [0, 1, 2].map(|axis| {
            let from = cell[axis].saturating_mul(whole(set.dims[axis]));
            from.saturating_add(whole(local[axis]))
        });
        if at[1] >= floor {
            scene.put(at, colour(blocks.material(id)));
        }
    }
}
