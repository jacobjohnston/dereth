//! Not ACE: the world's portal table, its places and its map marks, published when
//! `server.publish_portals` is on: by the status endpoint as `GET /portals`, `GET /places` and
//! `GET /marks`, and the first two over the game connection to a client that asks for them
//! ([`PortalTable::lists`]).
//!
//! ACE publishes nothing like them. A client that routes a character through portals needs to know
//! where each placed portal stands, where it leads and who may use it; a client that draws a map of
//! the world, or lists where to go, needs its lifestones, vendors and people too, and the marks a
//! map works out across them (houses, what a dungeon holds, where creatures spawn). These are those
//! lists, read from the world content the server loaded (its landblock instances, encounters and
//! weenies) and the cell dat, never from the live world, so no landblock is loaded to build them,
//! and no player, nothing a player carries and no house owner is ever in them.
//!
//! The documents, and how they are read from a world's content, are `dereth-world-places`'s
//! ([`dereth_world_places::documents`], [`dereth_world_places::marks`]): a launcher builds the same
//! documents from the public database of a world's era with the same code, so the two agree on the
//! same content. This module builds them, from the server's content ([`ServerContent`]), off the
//! endpoint's thread ([`PortalTable`]).
//!
//! The places say whether their towns and landmarks are the world's own names, which a client's
//! maps draw in place of the game's own map notes: they are when the world's overlay folder names
//! its own ([`with_own_places`]), or else when its era's world database names them, as the
//! Infiltration and Launch databases do and the end of retail's does not
//! ([`PortalTable::of_world`]).
//!
//! `GET /places?version=2` still answers the places followed by the marks' lines under the header
//! `dereth-places-store→2` ([`Published::places_with_marks`]), as it did before the marks had a
//! document of their own, for the clients that read them so; there the towns and landmarks are
//! marks too, as those clients drew them ([`legacy_town_lines`]).

use std::sync::{Arc, OnceLock};

use dereth_world_places::text::{field, position};
use dereth_world_places::towns::TownKind;
use dereth_world_places::{marks, Source, WorldPlaces};
use empyrean_common::era::EraRules;
use empyrean_content::WorldDatabase;
use empyrean_dat::file_types::EnvCell;
use empyrean_dat::DatManager;
use empyrean_world::managers::world_lists::{Lists, PublishedLists};

pub use dereth_world_places::documents::{HEADER, PLACES_HEADER};
pub use dereth_world_places::marks::MARKS_HEADER;
pub use dereth_world_places::Documents;

/// The first line of the places followed by the marks, as `GET /places?version=2` answers them.
pub const PLACES_WITH_MARKS_HEADER: &str = "dereth-places-store\t2\n";

/// Whether an interior cell is seen from outside (a building's room), read from the cell dat.
pub type Rooms<'a> = &'a dyn Fn(u32) -> Option<bool>;

pub use empyrean_content::places::ServerContent;

/// Whether an interior cell is seen from outside, by `dats`' cell dat: its `SeenOutside` flag;
/// `None` for a cell the dat does not hold.
pub fn dat_rooms(dats: &DatManager) -> impl Fn(u32) -> Option<bool> + '_ {
    move |cell| {
        let cells = dats.cell_dat();
        cells
            .contains_file(cell)
            .then(|| cells.read_from_dat::<EnvCell>(cell))
            .flatten()
            .map(|c| c.flags & 1 != 0)
    }
}

/// What a world publishes: its portal table and places, and its map marks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub documents: Documents,
    /// The marks document ([`dereth_world_places::marks`]).
    pub marks: String,
    /// The places followed by the marks' lines, the towns and landmarks first, under
    /// [`PLACES_WITH_MARKS_HEADER`].
    pub places_with_marks: String,
}

impl Published {
    /// What `content` publishes for the world named `world_name`, its rooms told by `rooms`.
    #[must_use]
    pub fn of(world_name: &str, content: &dyn WorldDatabase, rooms: Option<Rooms<'_>>) -> Self {
        Self::with_own_places(world_name, content, rooms, None, false)
    }

    /// As [`Self::of`], its places those of the world's own places document `own` when there is
    /// one ([`with_own_places`]), else marked as the world's own names when `era_names_own`
    /// ([`marked_own`]).
    #[must_use]
    pub fn with_own_places(
        world_name: &str,
        content: &dyn WorldDatabase,
        rooms: Option<Rooms<'_>>,
        own: Option<&str>,
        era_names_own: bool,
    ) -> Self {
        let source = ServerContent::new(content);
        let places = WorldPlaces::of(&source);
        let mut documents = places.documents(world_name, Source::Published);
        if let Some(own) = own {
            documents.places = with_own_places(&documents.places, own);
        } else if era_names_own {
            documents.places = marked_own(&documents.places);
        }
        let marks = marks::marks(&source, &places, rooms);
        let mut places_with_marks = String::from(PLACES_WITH_MARKS_HEADER);
        places_with_marks.push_str(
            documents
                .places
                .strip_prefix(PLACES_HEADER)
                .unwrap_or(&documents.places),
        );
        places_with_marks.push_str(&legacy_town_lines(&places));
        places_with_marks.push_str(&marks::mark_lines(&marks));
        Self {
            marks: marks::document(world_name, &marks),
            places_with_marks,
            documents,
        }
    }
}

/// Compatibility shim for the old reader of `GET /places?version=2`, to be dropped once it reads
/// `/marks`: the towns and then the landmarks on the land as `town` and `landmark` mark lines, in
/// name then spot order, each at its drop point to a hundredth of the game's coordinates.
#[must_use]
pub fn legacy_town_lines(places: &WorldPlaces) -> String {
    let round = |v: f64| (v * 100.0).round() / 100.0;
    let mut out = String::new();
    for (kind, word) in [(TownKind::Town, "town"), (TownKind::Landmark, "landmark")] {
        let mut named: Vec<(&str, f64, f64)> = places
            .towns
            .iter()
            .filter(|t| t.kind == kind && !t.at.indoors())
            .map(|t| {
                let (ns, ew) = marks::coords(&t.at);
                (t.name.as_str(), round(ns), round(ew))
            })
            .collect();
        named.sort_by(|a, b| {
            a.0.cmp(b.0)
                .then_with(|| a.1.total_cmp(&b.1))
                .then_with(|| a.2.total_cmp(&b.2))
        });
        for (name, ns, ew) in named {
            out.push_str(&format!(
                "mark\t{word}\t{}\t{}\t-\n",
                field(name),
                position(&marks::spot((ns, ew)))
            ));
        }
    }
    out
}

/// The documents for one world, built once, on a thread of their own, from the moment they are
/// made: the status endpoint's own thread never builds them, so `/status` and `/health` never wait
/// on them. Copies of it share the one building.
#[derive(Debug, Clone)]
pub struct PortalTable {
    documents: Arc<OnceLock<Published>>,
    lists: Lists,
}

impl PortalTable {
    /// The documents of `content` for the world named `world_name`, their building begun; with no
    /// cell dat, a room is a building's when its landblock has anything placed outdoors.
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
            Published::with_own_places(&world_name, &*content, None, own.as_deref(), era_names_own)
        })
    }

    /// As [`Self::of_world`], the rooms told apart by `dats`' cell dat.
    #[must_use]
    pub fn of_world_with_dats(
        world_name: &str,
        content: Arc<dyn WorldDatabase>,
        dats: Arc<DatManager>,
        own: Option<String>,
        era: &EraRules,
    ) -> Self {
        let world_name = world_name.to_owned();
        let era_names_own = era.names_own_places;
        Self::building(move || {
            let rooms = dat_rooms(&dats);
            Published::with_own_places(
                &world_name,
                &*content,
                Some(&rooms),
                own.as_deref(),
                era_names_own,
            )
        })
    }

    /// The documents `build` makes, their building begun on a thread of its own (or, should no
    /// thread start, here and now).
    #[must_use]
    pub fn building(build: impl FnOnce() -> Published + Send + 'static) -> Self {
        let documents = Arc::new(OnceLock::new());
        let lists = Lists::default();
        let (cell, packed) = (Arc::clone(&documents), Arc::clone(&lists));
        let build = std::sync::Mutex::new(Some(build));
        let run = move || {
            if let Some(f) = build.lock().ok().and_then(|mut b| b.take()) {
                let d = cell.get_or_init(f);
                let _ = packed.set(PublishedLists::of(&d.documents.portals, &d.documents.places));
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
        self.documents.get().map(|d| d.documents.portals.as_str())
    }

    /// The places once they are built; `None` while they are being built.
    #[must_use]
    pub fn places_ready(&self) -> Option<&str> {
        self.documents.get().map(|d| d.documents.places.as_str())
    }

    /// The marks once they are built; `None` while they are being built.
    #[must_use]
    pub fn marks_ready(&self) -> Option<&str> {
        self.documents.get().map(|d| d.marks.as_str())
    }

    /// The places followed by the marks once they are built; `None` while they are being built.
    #[must_use]
    pub fn places_with_marks_ready(&self) -> Option<&str> {
        self.documents.get().map(|d| d.places_with_marks.as_str())
    }

    /// The portal table, waiting for it to be built.
    #[must_use]
    pub fn document(&self) -> &str {
        &self.documents.wait().documents.portals
    }

    /// The places, waiting for them to be built.
    #[must_use]
    pub fn places(&self) -> &str {
        &self.documents.wait().documents.places
    }

    /// The marks, waiting for them to be built.
    #[must_use]
    pub fn marks(&self) -> &str {
        &self.documents.wait().marks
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

/// The marks of `content` for the world named `world_name`, its rooms told by `rooms`.
#[must_use]
pub fn marks_document(
    world_name: &str,
    content: &dyn WorldDatabase,
    rooms: Option<Rooms<'_>>,
) -> String {
    let source = ServerContent::new(content);
    let marks = marks::marks(&source, &WorldPlaces::of(&source), rooms);
    marks::document(world_name, &marks)
}
