//! Not ACE: the world's portal table and its places, published when `server.publish_portals` is
//! on: by the status endpoint as `GET /portals` and `GET /places`, and over the game connection to
//! a client that asks for them ([`PortalTable::lists`]).
//!
//! ACE publishes nothing like them. A client that routes a character through portals needs to know
//! where each placed portal stands, where it leads and who may use it; a client that draws a map of
//! the world, or lists where to go, needs its lifestones, vendors and people too. These are those
//! lists, read from the world content the server loaded (its landblock instances and their
//! weenies), never from the live world, so no landblock is loaded to build them, and no player,
//! nothing a player carries and no house owner is ever in them.
//!
//! The documents, and how they are read from a world's content, are `dereth-world-places`'s
//! ([`dereth_world_places::documents`]): a launcher builds the same documents from the public
//! database of a world's era with the same code, so the two agree on the same content. This
//! module builds them, from the server's content ([`ServerContent`]), off the endpoint's thread
//! ([`PortalTable`]).
//!
//! The places say whether their towns and landmarks are the world's own names, which a client's
//! maps draw in place of the game's own map notes: they are when the world's overlay folder names
//! its own ([`with_own_places`]), or else when its era's world database names them, as the
//! Infiltration and Launch databases do and the end of retail's does not
//! ([`PortalTable::of_world`]).

use std::sync::{Arc, OnceLock};

use empyrean_common::era::EraRules;
use empyrean_content::WorldDatabase;
use empyrean_world::managers::world_lists::{Lists, PublishedLists};

pub use dereth_world_places::documents::{HEADER, PLACES_HEADER};
pub use dereth_world_places::Documents;
pub use empyrean_content::places::ServerContent;

/// The documents for one world, built once, on a thread of their own, from the moment they are
/// made: the status endpoint's own thread never builds them, so `/status` and `/health` never wait
/// on them. Copies of it share the one building.
#[derive(Debug, Clone)]
pub struct PortalTable {
    documents: Arc<OnceLock<Documents>>,
    lists: Lists,
}

impl PortalTable {
    /// The portal table and places of `content` for the world named `world_name`, their building
    /// begun.
    #[must_use]
    pub fn new(world_name: &str, content: Arc<dyn WorldDatabase>) -> Self {
        Self::with_own_places(world_name, content, None)
    }

    /// As [`Self::new`], with the places of the world's own places document `own` (its overlay
    /// folder's, [`crate::dat_directory::world_places`]) in place of the content's when there is
    /// one ([`with_own_places`]).
    #[must_use]
    pub fn with_own_places(
        world_name: &str,
        content: Arc<dyn WorldDatabase>,
        own: Option<String>,
    ) -> Self {
        Self::named(world_name, content, own, false)
    }

    /// As [`Self::with_own_places`], for a world playing the era `era`: a world with no places
    /// document of its own whose era's world database names the world's own towns and landmarks
    /// ([`EraRules::names_own_places`]) publishes the content's places marked as its own names
    /// ([`marked_own`]). The world's own document still wins over its era's names.
    #[must_use]
    pub fn of_world(
        world_name: &str,
        content: Arc<dyn WorldDatabase>,
        own: Option<String>,
        era: &EraRules,
    ) -> Self {
        Self::named(world_name, content, own, era.names_own_places)
    }

    fn named(
        world_name: &str,
        content: Arc<dyn WorldDatabase>,
        own: Option<String>,
        era_names_own: bool,
    ) -> Self {
        let world_name = world_name.to_owned();
        Self::building(move || {
            let mut d = Documents::of(&world_name, &ServerContent::new(&*content));
            if let Some(own) = &own {
                d.places = with_own_places(&d.places, own);
            } else if era_names_own {
                d.places = marked_own(&d.places);
            }
            d
        })
    }

    /// The documents `build` makes, their building begun on a thread of its own (or, should no
    /// thread start, here and now).
    #[must_use]
    pub fn building(build: impl FnOnce() -> Documents + Send + 'static) -> Self {
        let documents = Arc::new(OnceLock::new());
        let lists = Lists::default();
        let (cell, packed) = (Arc::clone(&documents), Arc::clone(&lists));
        let build = std::sync::Mutex::new(Some(build));
        let run = move || {
            if let Some(f) = build.lock().ok().and_then(|mut b| b.take()) {
                let d = cell.get_or_init(f);
                let _ = packed.set(PublishedLists::of(&d.portals, &d.places));
            }
        };
        let run = Arc::new(run);
        let on_thread = Arc::clone(&run);
        let spawned = std::thread::Builder::new()
            .name("Portal Table".to_owned())
            .spawn(move || on_thread());
        if let Err(e) = spawned {
            log::warn!("The portal table is built in place: no thread started ({e})");
            run();
        }
        Self { documents, lists }
    }

    /// The same two documents, packed for the world to send over the game connection
    /// ([`empyrean_world::managers::world_lists`]); empty until they are built.
    #[must_use]
    pub fn lists(&self) -> Lists {
        Arc::clone(&self.lists)
    }

    /// The portal table once it is built; `None` while it is being built.
    #[must_use]
    pub fn ready(&self) -> Option<&str> {
        self.documents.get().map(|d| d.portals.as_str())
    }

    /// The places once they are built; `None` while they are being built.
    #[must_use]
    pub fn places_ready(&self) -> Option<&str> {
        self.documents.get().map(|d| d.places.as_str())
    }

    /// The portal table, waiting for it to be built.
    #[must_use]
    pub fn document(&self) -> &str {
        &self.documents.wait().portals
    }

    /// The places, waiting for them to be built.
    #[must_use]
    pub fn places(&self) -> &str {
        &self.documents.wait().places
    }
}

/// Both documents of `content` for the world named `world_name`.
#[must_use]
pub fn documents(world_name: &str, content: &dyn WorldDatabase) -> Documents {
    Documents::of(world_name, &ServerContent::new(content))
}

/// The portal table of `content` for the world named `world_name`.
#[must_use]
pub fn document(world_name: &str, content: &dyn WorldDatabase) -> String {
    dereth_world_places::documents::portal_table(world_name, &ServerContent::new(content))
}

/// The places of `content` for the world named `world_name`.
#[must_use]
pub fn places_document(world_name: &str, content: &dyn WorldDatabase) -> String {
    dereth_world_places::documents::places(world_name, &ServerContent::new(content))
}

/// `places` with a `naming own` line after its `world` line, saying its towns and landmarks are
/// the world's own names; any `naming` line it had is dropped. Its places are unchanged.
#[must_use]
pub fn marked_own(places: &str) -> String {
    let mut out = String::with_capacity(places.len() + 11);
    for line in places.lines() {
        if line.starts_with("naming\t") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if line.starts_with("world\t") {
            out.push_str("naming\town\n");
        }
    }
    out
}

/// `places` with its places replaced by those of a world's own places document `own`: its
/// header and its `world` line, a `naming own` line saying its towns and landmarks are the
/// world's own names, then each line of `own` after its own header, `world` and `naming` lines.
/// A document of another kind changes nothing.
#[must_use]
pub fn with_own_places(places: &str, own: &str) -> String {
    let Some(body) = own.strip_prefix(PLACES_HEADER) else {
        return places.to_owned();
    };
    let mut out = String::new();
    for line in places.lines() {
        if line.starts_with("place\t") || line.starts_with("naming\t") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if line.starts_with("world\t") {
            out.push_str("naming\town\n");
        }
    }
    for line in body.lines() {
        if line.is_empty() || line.starts_with("world\t") || line.starts_with("naming\t") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}
