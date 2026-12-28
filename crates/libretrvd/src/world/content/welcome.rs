//! data/welcome.yaml: the tiles of the Welcome screen's featured panel, which the client reads from
//! the player's own 0x354.

use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use libretrv_admin::results::WelcomeTexts;
use libretrv_entity::{Body, BuildError, Obj, Val};
use serde::Deserialize;

const WELCOME_YAML: &str = include_str!("../../../../../data/welcome.yaml");

/// The Welcome screen's component.
pub(super) const WELCOME_COMPONENT: u64 = 0x354;

/// A section's end.
const END: u8 = 0x1e;

/// data/welcome.yaml.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WelcomeData {
    /// The tiles, in order.
    tiles: Vec<Tile>,
}

/// A tile of the featured panel.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tile {
    title: String,
    subtitle: String,
    text: String,
    picture: String,
}

impl WelcomeData {
    /// The data file built into the binary.
    pub(super) fn builtin() -> &'static Self {
        static DATA: LazyLock<WelcomeData> = LazyLock::new(|| {
            serde_norway::from_str(WELCOME_YAML).expect("data/welcome.yaml reads")
        });
        &DATA
    }

    /// The first tile's texts on the server called `name`.
    fn texts(&self, name: &str) -> WelcomeTexts {
        let first = &self.tiles[0];
        let named = |text: &str| text.replace("{server}", name);
        WelcomeTexts {
            title: named(&first.title),
            subtitle: named(&first.subtitle),
            text: named(&first.text),
        }
    }

    /// The own 0x354 with `shown` on the first tile: f0 the tiles, each a `WelcomeFeaturedDisplayInfo` of the normal type (f8 left
    /// at 0) in the featured panel (f12, `FUN_1403a3160`). Its button's text (f6) is left empty,
    /// which hides the button. Its second section is left at the client's defaults, its END alone.
    pub(super) fn body(&self, shown: &WelcomeTexts) -> Result<Vec<u8>, BuildError> {
        let tile = |tile: &Tile| {
            let texts = [
                (0, &tile.title),
                (1, &tile.subtitle),
                (3, &tile.picture),
                (4, &tile.text),
            ];
            let shown = (texts.into_iter()).fold(Obj::new(), |obj, (num, text)| {
                obj.with(num, Val::Str(text.clone()))
            });
            Val::Obj(shown.with(12, Val::Bool(true)))
        };
        let mut body = Body::new(WELCOME_COMPONENT)?;
        let first = Tile {
            title: shown.title.clone(),
            subtitle: shown.subtitle.clone(),
            text: shown.text.clone(),
            picture: self.tiles[0].picture.clone(),
        };
        let tiles = std::iter::once(&first).chain(&self.tiles[1..]);
        body.set(0, Val::List(tiles.map(tile).collect()))?;
        let mut bytes = body.encode();
        bytes.push(END);
        Ok(bytes)
    }
}

/// What the Welcome screen says now: an admin's texts (`server.welcome`), else the usual ones.
#[derive(Debug)]
pub(crate) struct WelcomeBoard {
    usual: Arc<WelcomeTexts>,
    own: Mutex<Option<Arc<WelcomeTexts>>>,
}

impl WelcomeBoard {
    /// The board of the server called `name`.
    pub(crate) fn new(name: &str, own: Option<WelcomeTexts>) -> Self {
        Self {
            usual: Arc::new(WelcomeData::builtin().texts(name)),
            own: Mutex::new(own.map(Arc::new)),
        }
    }

    pub(crate) fn own(&self) -> Option<Arc<WelcomeTexts>> {
        (self.own.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn shown(&self) -> Arc<WelcomeTexts> {
        self.own().unwrap_or_else(|| Arc::clone(&self.usual))
    }

    pub(crate) fn set(&self, own: Option<WelcomeTexts>) {
        *self.own.lock().unwrap_or_else(PoisonError::into_inner) = own.map(Arc::new);
    }
}

#[cfg(test)]
mod tests {
    use libretrv_entity::{ComponentView, Note};

    use super::*;

    #[test]
    fn tiles_read_as_the_client_does() {
        let board = WelcomeBoard::new("Zq", None);
        assert_eq!(board.shown().title, "Welcome to Zq");
        let body = WelcomeData::builtin().body(&board.shown()).unwrap();
        let view = ComponentView::parse(WELCOME_COMPONENT, &body).unwrap();
        // The schema knows the first section alone.
        assert_eq!(view.notes(), [Note::ExtraSection(1)]);
        let Some(Val::List(tiles)) = view.field(0) else {
            panic!("no tiles: {view:?}");
        };
        assert!(!tiles.is_empty());
        for tile in tiles {
            let Val::Obj(tile) = tile else {
                panic!("not a tile: {tile:?}");
            };
            assert_eq!(tile.get(0, 12), Some(&Val::Bool(true)));
            for text in [0, 1, 3, 4] {
                assert!(matches!(tile.get(0, text), Some(Val::Str(text)) if !text.is_empty()));
            }
        }
    }

    #[test]
    fn an_admins_texts_take_the_first_tile() {
        let board = WelcomeBoard::new("Zq", None);
        board.set(Some(WelcomeTexts {
            title: "Zq title".to_owned(),
            subtitle: String::new(),
            text: "Zq text".to_owned(),
        }));
        let body = WelcomeData::builtin().body(&board.shown()).unwrap();
        let view = ComponentView::parse(WELCOME_COMPONENT, &body).unwrap();
        let Some(Val::List(tiles)) = view.field(0) else {
            panic!("no tiles: {view:?}");
        };
        let Val::Obj(first) = &tiles[0] else {
            panic!("not a tile");
        };
        assert_eq!(first.get(0, 0), Some(&Val::Str("Zq title".to_owned())));
        assert_eq!(first.get(0, 4), Some(&Val::Str("Zq text".to_owned())));
        board.set(None);
        assert_eq!(board.shown().title, "Welcome to Zq");
    }
}
