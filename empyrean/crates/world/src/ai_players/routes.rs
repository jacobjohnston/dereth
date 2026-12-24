//! Routes through the portal network, found for an Advocate's question so it gives a real way
//! somewhere: from where the player stands, walking and taking the world's portals (and the
//! recalls they know), to a town, a landmark, a region, a dungeon or map coordinates. The journeys
//! are the shared planner's (`dereth_navigation::plan_journey`) over the world's portal table
//! (`dereth_world_places`), so a portal's level limits and what else it asks are the player's own
//! to meet, and the land's regions say where a walk reaches. A route never passes through a
//! dungeon with monsters in it, and through another only when it saves a long walk (a hub of
//! portals like the Town Network aside).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use dereth_navigation::lands::LandRegions;
use dereth_navigation::{
    global, global_distance, plan_journey, Journey, JourneyConfig, Leg, PkStatus, PortalEdge,
    PortalStore, Realm, Recall, Refusal, Requirement, Teleport, Traveller,
};
use dereth_primitives::{CellId, Frame, LandblockId, Position as NavPos, Quat, Vec3};
use empyrean_entity::enums::{PositionType, PropertyInt, SpellId};
use empyrean_entity::ObjectGuid;

use super::knowledge::{compass, dist, far, map_of};
use super::{towns, wiki};
use crate::World;

/// Metres of walking a second route may add to three times the best.
const WALK: f32 = 3000.0;
/// Metres from a town's centre that count as being there.
const IN_TOWN: f32 = 250.0;
/// How much costlier than the best a second route may be (and [`WALK`] more).
const SECOND_WORSE: f32 = 3.0;
/// Metres of walking crossing a dungeon that is not a hub is reckoned worth: one is crossed only
/// when it saves that much.
const DUNGEON: f32 = 10_000.0;
/// Portals, each named differently, that make a dungeon a hub like the Town Network.
const HUB_PORTALS: usize = 3;
/// Places a region is tried at, the nearest landblocks first.
const MOST_GOALS: usize = 40;
/// The cell of the place every route's ends lead on to, which no world has.
const ARRIVED: CellId = CellId(0xFFFF_FFFF);

/// Regions of the land by name (hand-made: the world's data names none), with the words that
/// name them and their extent in map coordinates (south, north, west, east).
const REGIONS: [(&str, &[&str], [f64; 4]); 4] = [
    (
        "the Direlands",
        &["direlands"],
        [-95.0, 32.0, -102.0, -30.0],
    ),
    (
        "the Obsidian Plains",
        &["obsidian plains", "obsidian"],
        [-72.0, -52.0, -76.0, -54.0],
    ),
    (
        "the Valley of Death",
        &["valley of death"],
        [-41.0, -34.0, -68.0, -59.0],
    ),
    ("Aerlinthe", &["aerlinthe"], [82.0, 90.0, 38.0, 54.0]),
];

/// Words of a portal's name that say nothing of where it goes.
const PLAIN: [&str; 6] = ["portal", "gateway", "exit", "entrance", "hub", "network"];
/// Words that make a question one about getting somewhere (as tokens: singular).
const TRAVEL: [&str; 8] = [
    "portal",
    "route",
    "travel",
    "direction",
    "closest",
    "nearest",
    "fastest",
    "quickest",
];
const TRAVEL_PHRASES: [&str; 8] = [
    "get to",
    "go to",
    "way to",
    "head to",
    "getting to",
    "how far",
    "take me to",
    "reach",
];

/// Where something stands, as said: on the land, or in a dungeon (its landblock).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Area {
    Land,
    Dungeon(u16),
}

/// A place as said: its area and where it is in world metres.
#[derive(Debug, Clone, Copy)]
pub struct Loc {
    pub area: Area,
    pub at: [f32; 2],
}

/// The world's portals as the journey planner takes them, and what it needs to know of where
/// they stand.
#[derive(Debug, Default)]
pub struct Network {
    /// The world's portal table.
    pub store: PortalStore,
    /// Each interior cell a portal stands in or leads to: the part of a dungeon its cells join,
    /// or the outdoors for a building's.
    cells: HashMap<u32, Realm>,
    /// The land's regions, where the land is at hand.
    lands: Option<LandRegions>,
    /// Dungeons with monsters: a route ends in one, never crosses it.
    pub hostile: HashSet<u16>,
    /// Dungeons that are hubs of portals, each named differently: a route crosses them freely.
    pub hubs: HashSet<u16>,
}

/// The dungeon landblock of a realm; `None` for the land.
const fn block(r: Realm) -> Option<u16> {
    match r {
        Realm::Dungeon(lb) => Some(lb),
        Realm::Part(c) | Realm::Set { part: c, .. } => Some((c.0 >> 16) as u16),
        Realm::Outdoors | Realm::Land(_) => None,
    }
}

impl Network {
    /// The network of `store`, whose interior cells' realms are `cells`, over the land's `lands`
    /// when at hand; `hostile` are the dungeons with monsters.
    #[must_use]
    pub fn new(
        store: PortalStore,
        cells: HashMap<u32, Realm>,
        lands: Option<LandRegions>,
        hostile: HashSet<u16>,
    ) -> Self {
        let mut n = Self {
            store,
            cells,
            lands,
            hostile,
            hubs: HashSet::new(),
        };
        let mut names: HashMap<u16, Vec<String>> = HashMap::new();
        for e in n.store.portals() {
            if let Some(lb) = n.realm(&e.from, &HashMap::new()).and_then(block) {
                names.entry(lb).or_default().push(e.name.to_lowercase());
            }
        }
        n.hubs = names
            .into_iter()
            .filter(|(_, ps)| {
                let distinct: HashSet<&String> = ps.iter().collect();
                ps.len() >= HUB_PORTALS && distinct.len() == ps.len()
            })
            .map(|(lb, _)| lb)
            .collect();
        n
    }

    /// Where a body standing at `p` can walk: a region of the land (with the buildings on it),
    /// or the part of a dungeon its cells join; `extra` holds interior cells the network does not.
    fn realm(&self, p: &NavPos, extra: &HashMap<u32, Realm>) -> Option<Realm> {
        let cell = p.cell.0;
        let r = if cell & 0xFFFF < 0x100 {
            Realm::Outdoors
        } else {
            *self.cells.get(&cell).or_else(|| extra.get(&cell))?
        };
        Some(match r {
            Realm::Outdoors => self
                .lands
                .as_ref()
                .and_then(|l| l.region_at(p))
                .map_or(Realm::Outdoors, Realm::Land),
            r => r,
        })
    }

    /// `p` as said.
    fn loc(&self, p: &NavPos, extra: &HashMap<u32, Realm>) -> Loc {
        let g = global(p);
        Loc {
            area: self
                .realm(p, extra)
                .and_then(block)
                .map_or(Area::Land, Area::Dungeon),
            at: [g.x, g.y],
        }
    }
}

// ---------------------------------------------------------------- the world's portals

/// What the cells of interior cell `cell` join: the outdoors somewhere (a building), or only
/// other cells of its landblock (a part of a dungeon, named by its lowest cell); with every cell
/// found. A cell the data files lack is taken as its landblock's dungeon.
fn joined(w: &World, cell: u32) -> (Realm, Vec<u32>) {
    let base = cell & 0xFFFF_0000;
    let mut seen = std::collections::BTreeSet::from([cell]);
    let mut queue = vec![cell];
    while let Some(id) = queue.pop() {
        let Some(c) = w
            .dats
            .cell_dat()
            .read_from_dat::<empyrean_dat::file_types::EnvCell>(id)
        else {
            if id == cell {
                return (Realm::Dungeon((cell >> 16) as u16), vec![cell]);
            }
            continue;
        };
        for p in &c.portals {
            if p.other_cell_id == 0xFFFF_FFFF {
                return (Realm::Outdoors, seen.into_iter().collect());
            }
            let other = base | (p.other_cell_id & 0xFFFF);
            if seen.insert(other) {
                queue.push(other);
            }
        }
    }
    let lowest = seen.first().copied().unwrap_or(cell);
    (Realm::Part(CellId(lowest)), seen.into_iter().collect())
}

/// Learns the realm of each interior cell of `positions` not yet in `cells`.
fn learn<'a>(
    w: &World,
    cells: &mut HashMap<u32, Realm>,
    positions: impl IntoIterator<Item = &'a NavPos>,
) {
    for p in positions {
        let cell = p.cell.0;
        if cell & 0xFFFF < 0x100 || cells.contains_key(&cell) {
            continue;
        }
        let (realm, all) = joined(w, cell);
        for c in all {
            cells.entry(c).or_insert(realm);
        }
        cells.insert(cell, realm);
    }
}

/// The land's regions, read from the cell file's terrain; `None` where the world has no land at
/// hand (tests).
fn lands(w: &World) -> Option<LandRegions> {
    use dereth_physics::source::LandSource as _;
    let table = *super::super::physics::phys_ext::dat_land_source(w)?.height_table();
    let cell_dat = w.dats.cell_dat();
    let started = std::time::Instant::now();
    let regions = LandRegions::build(&|id: LandblockId| {
        let file = id.terrain_id().0;
        if !cell_dat.contains_file(file) {
            return None;
        }
        let bytes = cell_dat.get_reader_for_file(file)?;
        let lb = <empyrean_dat::file_types::CellLandblock as empyrean_dat::DatFileType>::unpack_in(
            cell_dat.container_era(),
            file,
            &bytes,
        )
        .ok()?;
        dereth_physics::land::LandblockCollision::build(
            id,
            Box::new(lb.height),
            Box::new(lb.terrain),
            lb.lbi_exists != 0,
            8,
            &table,
        )
        .ok()
        .map(Arc::new)
    });
    log::info!(
        "AI Players: the land's regions, {} landblocks, in {:?}",
        regions.blocks(),
        started.elapsed()
    );
    Some(regions)
}

/// The world's portal network, built once: its portal table, the realms its portals stand in
/// and lead to, the land's regions, and which dungeons have monsters.
pub fn network(w: &mut World) -> Arc<Network> {
    if let Some(n) = &w.ai_players.routes {
        return Arc::clone(n);
    }
    let places = towns::world_places(w);
    let table = places.portal_table("world", dereth_world_places::Source::Published);
    let store = PortalStore::from_text(&table).unwrap_or_else(|e| {
        log::warn!("AI Players: the world's portal table does not read: {e:?}");
        PortalStore::new("world")
    });
    let mut cells = HashMap::new();
    learn(
        w,
        &mut cells,
        store
            .portals()
            .iter()
            .flat_map(|e| std::iter::once(&e.from).chain(e.to.as_ref())),
    );
    let mut dungeons: Vec<u16> = cells.values().filter_map(|r| block(*r)).collect();
    dungeons.sort_unstable();
    dungeons.dedup();
    let hostile = dungeons
        .into_iter()
        .filter(|lb| {
            let instances = w.content.get_cached_instances_by_landblock(*lb);
            instances
                .iter()
                .any(|i| !super::levels::creatures_of(w, i.weenie_class_id).is_empty())
        })
        .collect();
    let n = Arc::new(Network::new(store, cells, lands(w), hostile));
    w.ai_players.routes = Some(Arc::clone(&n));
    n
}

/// Where a portal weenie `wcid` leads.
fn leads(w: &World, wcid: u32) -> Option<NavPos> {
    let wee = w.content.get_cached_weenie(wcid)?;
    let d = wee
        .properties_position
        .as_ref()?
        .get(&PositionType::Destination)
        .filter(|d| d.obj_cell_id != 0)?;
    Some(NavPos::new(
        CellId(d.obj_cell_id),
        Frame::new(
            Vec3::new(d.position_x, d.position_y, d.position_z),
            Quat::IDENTITY,
        ),
    ))
}

/// Where a route starts: where the player stands, their level, the recalls they can cast, and
/// what portals ask of them.
#[derive(Debug, Clone)]
pub struct Start {
    pub at: NavPos,
    pub level: i32,
    pub teleports: Vec<Teleport>,
    pub traveller: Traveller,
}

/// What player `who` is, as the portals of `net` ask: their level, the quests they hold, their
/// player-killer standing, whether they are Olthoi, carry vitae or are an Advocate, and the
/// events that run.
fn traveller(w: &World, net: &Network, who: ObjectGuid, level: i32) -> Traveller {
    use crate::world_objects::player_combat;
    let mut t = Traveller::at_level(Some(level));
    let Some(o) = w.objects.get(who) else {
        return t;
    };
    t.pk = if player_combat::is_pk(w, who) {
        Some(PkStatus::Pk)
    } else if player_combat::is_pkl(w, who) {
        Some(PkStatus::PkLite)
    } else {
        player_combat::is_npk(w, who).then_some(PkStatus::Npk)
    };
    t.olthoi = matches!(
        o.heritage_group(),
        empyrean_entity::enums::HeritageGroup::Olthoi
            | empyrean_entity::enums::HeritageGroup::OlthoiAcid
    );
    t.vitae = crate::world_objects::managers::enchantment_manager::has_vitae(w, who);
    t.advocate = o.is_advocate();
    let owner = crate::managers::quest_manager::QuestOwner::Creature(who);
    let mut quests = std::collections::BTreeSet::new();
    for r in net.store.portals().iter().flat_map(|e| &e.requires) {
        match r {
            // As the portal asks it: the quest held, and not to be done again yet.
            Requirement::Quest(q) => {
                if crate::managers::quest_manager::has_quest(w, &owner, q)
                    && !crate::managers::quest_manager::can_solve(w, &owner, q)
                {
                    quests.insert(q.clone());
                }
            }
            Requirement::Event { name, .. } => {
                let on = crate::managers::event_manager::get_event_status(w, name)
                    == empyrean_entity::enums::GameEventState::On;
                t.events.insert(name.clone(), on);
            }
            _ => {}
        }
    }
    t.quests = Some(quests);
    t
}

/// Where player `who` stands, their level, the recalls they know and what portals ask of them.
fn start_of(w: &World, net: &Network, who: ObjectGuid) -> Option<Start> {
    let o = w.objects.get(who)?;
    let l = o.location()?;
    let level = o.get_property(PropertyInt::Level).unwrap_or(1);
    let lifestone = o.linked_lifestone();
    let ties = [
        (SpellId::PortalRecall, o.last_portal_did()),
        (SpellId::PortalTieRecall1, o.linked_portal_one_did()),
        (SpellId::PortalTieRecall2, o.linked_portal_two_did()),
    ];
    let table = crate::entity::spell_formula::spell_table(w);
    let known = |id: SpellId| {
        crate::world_objects::player_spells::spell_is_known(w, who, id.0)
            .then(|| table.spells.get(&id.0).map(|s| s.name.clone()))
            .flatten()
            .map(|n| (id.0, n))
    };
    let teleport = |(spell, name): (u32, String), to: NavPos| Teleport {
        recall: Recall::Spell(spell),
        name,
        item: None,
        to,
        mana: 0,
    };
    let mut teleports = Vec::new();
    if let Some((p, k)) = lifestone.zip(known(SpellId::LifestoneRecall1)) {
        teleports.push(teleport(k, super::planner::nav_pos(&p)));
    }
    for (spell, did) in ties {
        if let Some((k, to)) = known(spell).zip(did.and_then(|d| leads(w, d))) {
            teleports.push(teleport(k, to));
        }
    }
    Some(Start {
        at: super::planner::nav_pos(&l),
        level,
        teleports,
        traveller: traveller(w, net, who, level),
    })
}

/// Where a route ends: near a point, inside an extent of land (world metres: west, south, east,
/// north), or at one of some places (where a dungeon's portals lead, or a landmark).
#[derive(Debug, Clone, Default)]
pub struct Target {
    pub name: String,
    pub near: Option<([f32; 2], f32)>,
    pub within: Option<[f32; 4]>,
    pub ends: Vec<NavPos>,
}

/// The land cell position at world metres `g`.
fn land_pos(g: [f32; 2]) -> NavPos {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let block = |v: f32| (v / 192.0).floor().clamp(0.0, 254.0) as u32;
    let (bx, by) = (block(g[0]), block(g[1]));
    #[allow(clippy::cast_precision_loss)]
    let (x, y) = (g[0] - bx as f32 * 192.0, g[1] - by as f32 * 192.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let cell = |v: f32| (v / 24.0).floor().clamp(0.0, 7.0) as u32;
    NavPos::new(
        CellId((bx << 24) | (by << 16) | (cell(x) * 8 + cell(y) + 1)),
        Frame::new(Vec3::new(x, y, 0.0), Quat::IDENTITY),
    )
}

/// A spot of the world's places as a position.
fn spot_pos(at: &dereth_world_places::Spot) -> NavPos {
    NavPos::new(
        CellId(at.cell),
        Frame::new(
            Vec3::new(at.origin[0], at.origin[1], at.origin[2]),
            Quat::IDENTITY,
        ),
    )
}

impl Target {
    /// The places a route to it may end at, from `start` over the portals `edges`: its ends, its
    /// point, and for an extent the nearest of where `start` and each portal and recall would
    /// walk in.
    fn goals(&self, start: &Start, edges: &[&PortalEdge]) -> Vec<NavPos> {
        let mut out = self.ends.clone();
        if let Some((p, _)) = self.near {
            out.push(land_pos(p));
        }
        let Some([x0, y0, x1, y1]) = self.within else {
            return out;
        };
        let inside = |g: [f32; 2]| (x0..=x1).contains(&g[0]) && (y0..=y1).contains(&g[1]);
        let here = global(&start.at);
        let mut walk_in: Vec<NavPos> = Vec::new();
        if start.at.cell.0 & 0xFFFF < 0x100 {
            walk_in.push(land_pos([here.x.clamp(x0, x1), here.y.clamp(y0, y1)]));
        }
        let landings = edges
            .iter()
            .filter_map(|e| e.to)
            .chain(start.teleports.iter().map(|t| t.to))
            .filter(|p| p.cell.0 & 0xFFFF < 0x100);
        for p in landings {
            let g = global(&p);
            if inside([g.x, g.y]) {
                walk_in.push(p);
            }
        }
        walk_in.sort_by(|a, b| {
            global_distance(a, &start.at).total_cmp(&global_distance(b, &start.at))
        });
        let mut blocks = HashSet::new();
        out.extend(
            walk_in
                .into_iter()
                .filter(|p| blocks.insert(p.cell.0 >> 16))
                .take(MOST_GOALS),
        );
        out
    }
}

/// How a step ends: through a portal, by a recall, or arriving.
#[derive(Debug, Clone, PartialEq)]
pub enum Via {
    Portal(PortalEdge),
    Recall(String),
    Arrive,
}

impl Via {
    /// The name of what it takes, if anything.
    fn taken(&self) -> &str {
        match self {
            Self::Portal(e) => &e.name,
            Self::Recall(n) => n,
            Self::Arrive => "",
        }
    }
}

/// One step: the metres walked from where it starts, then what is taken; and where it leaves
/// the player.
#[derive(Debug, Clone)]
pub struct Step {
    pub from: Loc,
    pub walk: f32,
    pub via: Via,
    pub to: Loc,
}

#[derive(Debug, Clone)]
pub struct Route {
    pub steps: Vec<Step>,
    pub seconds: f32,
}

impl Route {
    /// The first thing taken (a portal or recall), if any.
    #[must_use]
    pub fn first(&self) -> &Via {
        self.steps.first().map_or(&Via::Arrive, |s| &s.via)
    }
}

/// Journey `j` from `from` as steps: the walking before each portal or recall, and the walk at
/// the end.
fn steps(net: &Network, extra: &HashMap<u32, Realm>, from: &NavPos, j: &Journey) -> Vec<Step> {
    let mut out = Vec::new();
    let (mut here, mut start, mut walk) = (*from, *from, 0.0);
    for leg in &j.legs {
        let (via, to) = match leg {
            Leg::Walk { to } => {
                walk += global_distance(&here, to);
                here = *to;
                continue;
            }
            Leg::Portal { edge } => (Via::Portal(edge.clone()), edge.to.unwrap_or(edge.from)),
            Leg::Teleport { teleport } => (Via::Recall(teleport.name.clone()), teleport.to),
            Leg::HandBack { hand_back } => (Via::Recall(hand_back.name.clone()), hand_back.to),
            Leg::Drop { drop } => (Via::Arrive, drop.land),
        };
        out.push(Step {
            from: net.loc(&start, extra),
            walk,
            via,
            to: net.loc(&to, extra),
        });
        (here, start, walk) = (to, to, 0.0);
    }
    if walk > 0.0 || out.is_empty() {
        out.push(Step {
            from: net.loc(&start, extra),
            walk,
            via: Via::Arrive,
            to: net.loc(&here, extra),
        });
    }
    out
}

/// Seconds the planner reckons `metres` of walking take.
fn walk_seconds(metres: f32) -> f32 {
    let c = JourneyConfig::default();
    metres * c.detour / c.speed
}

/// What a route found by [`search`] is, or why there is none.
#[derive(Debug)]
pub enum Found {
    Route(Route),
    /// Only portals that turn the player away lead there: each by name, with why.
    Refused(Vec<(String, Refusal)>),
    None,
}

/// The cheapest route from `start` to `target` not taking a portal or recall named `not`, as
/// [`journey`] finds it.
#[must_use]
pub fn search(
    net: &Network,
    extra: &HashMap<u32, Realm>,
    start: &Start,
    target: &Target,
    not: Option<&str>,
) -> Found {
    match journey(net, extra, start, target, not) {
        Way::Journey(j) => Found::Route(Route {
            steps: steps(net, extra, &start.at, &j),
            seconds: j.seconds,
        }),
        Way::Refused(why) => Found::Refused(why),
        Way::None => Found::None,
    }
}

/// A journey found by [`journey`], or why there is none.
#[derive(Debug)]
pub enum Way {
    Journey(Journey),
    /// Only portals that turn the traveller away lead there: each by name, with why.
    Refused(Vec<(String, Refusal)>),
    None,
}

/// The cheapest journey from `start` to `target` not taking a portal or recall named `not`: the
/// shared journey planner over the portals that admit the traveller, crossing no dungeon with
/// monsters, and another dungeon that is not a hub only where that saves [`DUNGEON`] metres of
/// walking; the portals of a dungeon it ends in may be taken. `extra` holds the realms of interior
/// cells the network does not.
#[must_use]
pub fn journey(
    net: &Network,
    extra: &HashMap<u32, Realm>,
    start: &Start,
    target: &Target,
    not: Option<&str>,
) -> Way {
    // The places it may end at are searched at once: each leads, by a step the planner takes as
    // a portal (the same for every one), to a place of its own.
    let arrived = NavPos::new(ARRIVED, Frame::default());
    let realm = |p: &NavPos| {
        if p.cell == ARRIVED {
            Some(Realm::Dungeon(0xFFFF))
        } else {
            net.realm(p, extra)
        }
    };
    let here = realm(&start.at);
    let ending: HashSet<u16> = target
        .ends
        .iter()
        .filter_map(|e| realm(e).and_then(block))
        .collect();
    let config = JourneyConfig::default();
    let not = |name: &str| not.is_some_and(|n| n.eq_ignore_ascii_case(name));
    let teleports: Vec<Teleport> = start
        .teleports
        .iter()
        .filter(|t| !not(&t.name))
        .cloned()
        .collect();
    // Whether a portal standing in realm `r` may be taken: on the land, in a hub, where the
    // player stands, or (`crossing`) in a dungeon without monsters.
    let allowed = |r: Option<Realm>, crossing: bool| {
        r == here
            || r.and_then(block).is_none_or(|lb| {
                net.hubs.contains(&lb)
                    || ending.contains(&lb)
                    || (crossing && !net.hostile.contains(&lb))
            })
    };
    let crossings = |j: &Journey| {
        j.legs
            .iter()
            .filter(|l| matches!(l, Leg::Portal { edge } if !allowed(realm(&edge.from), false)))
            .count()
    };
    let plan = |edges: &[&PortalEdge]| -> Option<Journey> {
        let mut best: Option<Journey> = None;
        for crossing in [false, true] {
            let taken: Vec<&PortalEdge> = edges
                .iter()
                .copied()
                .filter(|e| !not(&e.name) && allowed(realm(&e.from), crossing))
                .collect();
            let ends: Vec<PortalEdge> = target
                .goals(start, &taken)
                .into_iter()
                .map(|goal| PortalEdge {
                    source: dereth_navigation::EdgeSource::Learned,
                    wcid: None,
                    name: String::new(),
                    from: goal,
                    to: Some(arrived),
                    verified: 0,
                    uses: 0,
                    failures: 0,
                    levels: (None, None),
                    retired: None,
                    requires: Vec::new(),
                    shape: None,
                })
                .collect();
            let all: Vec<&PortalEdge> = taken.iter().copied().chain(&ends).collect();
            let Some(mut j) = plan_journey(&start.at, &arrived, &all, &teleports, &realm, &config)
            else {
                continue;
            };
            if let Some(end) = j
                .legs
                .iter()
                .position(|l| matches!(l, Leg::Portal { edge } if edge.to == Some(arrived)))
            {
                j.legs.truncate(end);
                j.seconds -= config.portal_seconds;
            }
            #[allow(clippy::cast_precision_loss)]
            let cost = |j: &Journey| j.seconds + crossings(j) as f32 * walk_seconds(DUNGEON);
            if best.as_ref().is_none_or(|b| cost(&j) < cost(b)) {
                best = Some(j);
            }
        }
        best
    };
    if let Some(j) = plan(&net.store.routable_for(&start.traveller)) {
        return Way::Journey(j);
    }
    let Some(j) = plan(&net.store.routable_for_anyone()) else {
        return Way::None;
    };
    let mut why: Vec<(String, Refusal)> = Vec::new();
    for leg in &j.legs {
        if let Leg::Portal { edge } = leg {
            if let Some(r) = edge.refusal(&start.traveller) {
                let named = (edge.name.clone(), r);
                if !why.contains(&named) {
                    why.push(named);
                }
            }
        }
    }
    if why.is_empty() {
        Way::None
    } else {
        Way::Refused(why)
    }
}

/// The journey AI Player `who` would take to `to`, walking, through the portals that admit it and
/// by the recalls it knows (but `skip`); or why there is none.
pub fn way_for(
    w: &mut World,
    who: ObjectGuid,
    to: &empyrean_entity::Position,
    skip: &[u32],
) -> Way {
    let net = network(w);
    let Some(mut start) = start_of(w, &net, who) else {
        return Way::None;
    };
    start
        .teleports
        .retain(|t| !matches!(t.recall, Recall::Spell(s) if skip.contains(&s)));
    let target = Target {
        name: String::new(),
        ends: vec![super::planner::nav_pos(to)],
        ..Target::default()
    };
    let mut extra = HashMap::new();
    learn(
        w,
        &mut extra,
        std::iter::once(&start.at).chain(&target.ends),
    );
    journey(&net, &extra, &start, &target, None)
}

/// The best route, and a second beginning with something else when it is not much worse; or
/// why there is none.
pub fn routes(
    net: &Network,
    extra: &HashMap<u32, Realm>,
    start: &Start,
    target: &Target,
) -> Result<Vec<Route>, Vec<(String, Refusal)>> {
    let best = match search(net, extra, start, target, None) {
        Found::Route(r) => r,
        Found::Refused(why) => return Err(why),
        Found::None => return Ok(Vec::new()),
    };
    let first = best.first().taken().to_owned();
    let other = (!first.is_empty())
        .then(|| match search(net, extra, start, target, Some(&first)) {
            Found::Route(r) => Some(r),
            _ => None,
        })
        .flatten()
        .filter(|r| r.seconds <= best.seconds * SECOND_WORSE + walk_seconds(WALK));
    Ok(std::iter::once(best).chain(other).collect())
}

/// Why a portal named `name` turns the player away, in plain words.
#[must_use]
pub fn refusal_said(name: &str, why: &Refusal) -> String {
    match why {
        Refusal::BelowLevel(min) => format!("You need level {min} for the {name}."),
        Refusal::AboveLevel(max) => {
            format!("The {name} only takes characters up to level {max}.")
        }
        Refusal::Retired(_) => format!("The {name} does not work."),
        Refusal::Requires(r) => match r {
            Requirement::Closed => format!("The {name} is closed."),
            Requirement::Quest(_) => {
                format!("The {name} only lets you through once you have done its quest.")
            }
            Requirement::NoPk => format!("The {name} does not take player killers."),
            Requirement::NoPkLite => format!("The {name} does not take lite player killers."),
            Requirement::NoNpk => format!("The {name} only takes player killers."),
            Requirement::OlthoiOnly => format!("The {name} only takes Olthoi."),
            Requirement::NoOlthoi => format!("The {name} does not take Olthoi."),
            Requirement::NoVitae => {
                format!("You need to work off your vitae before the {name} takes you.")
            }
            Requirement::AccountAge => {
                format!("The {name} only takes characters whose account is two weeks old.")
            }
            Requirement::Account(_) => format!("The {name} needs a fuller subscription."),
            Requirement::Advocate => format!("The {name} only takes Advocates."),
            Requirement::Event { .. } => {
                format!("The {name} only stands while its event runs, and it is not running now.")
            }
            Requirement::Night => format!("The {name} only stands at night."),
            Requirement::Day => format!("The {name} only stands by day."),
            Requirement::Temporary => {
                format!("The {name} only stands for a while after something opens it.")
            }
            Requirement::Other(_) => format!("The {name} asks something you do not have."),
        },
    }
}

// ---------------------------------------------------------------- the question

/// Why a portal named `name` turns an AI Player away, as it says so itself.
#[must_use]
pub fn refusal_mine(name: &str, why: &Refusal) -> String {
    match why {
        Refusal::BelowLevel(min) => format!("I need level {min} for the {name}."),
        Refusal::Requires(Requirement::NoVitae) => {
            format!("I need to work off my vitae before the {name} takes me.")
        }
        Refusal::Requires(Requirement::Quest(_)) => {
            format!("The {name} only lets me through once I have done its quest.")
        }
        _ => refusal_said(name, why),
    }
}

/// Map coordinates in free text, as `62.2S 77.1E` or `62.2 S, 77.1 E`: north, then east.
#[must_use]
pub fn find_coords(text: &str) -> Option<(f64, f64)> {
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.trim_end_matches(['.', '?', '!', ';', ')'])
                .to_ascii_uppercase()
        })
        .collect();
    let mut ns = None;
    let mut ew = None;
    let mut i = 0;
    while i < words.len() {
        let wd = &words[i];
        let (num, dir) = match wd.chars().last() {
            Some(c @ ('N' | 'S' | 'E' | 'W')) if wd.len() > 1 => (&wd[..wd.len() - 1], c),
            _ => match words.get(i + 1).map(String::as_str) {
                Some(d @ ("N" | "S" | "E" | "W")) => {
                    i += 1;
                    (wd.as_str(), d.chars().next().unwrap_or('N'))
                }
                _ => {
                    i += 1;
                    continue;
                }
            },
        };
        if let Ok(v) = num.parse::<f64>() {
            match dir {
                'N' => ns = Some(v),
                'S' => ns = Some(-v),
                'E' => ew = Some(v),
                _ => ew = Some(-v),
            }
        }
        i += 1;
    }
    Some((ns?, ew?))
}

/// Whether `said` asks how to get somewhere.
#[must_use]
pub fn asks_the_way(said: &str) -> bool {
    let low = said.to_lowercase();
    wiki::tokens(&low)
        .iter()
        .any(|t| TRAVEL.contains(&t.as_str()))
        || TRAVEL_PHRASES.iter().any(|p| low.contains(p))
}

/// World metres of map coordinates.
fn metres(ns: f64, ew: f64) -> [f32; 2] {
    #[allow(clippy::cast_possible_truncation)]
    let at = [
        ((ew + 101.95) * 240.0) as f32,
        ((ns + 101.95) * 240.0) as f32,
    ];
    at
}

/// The words of `name` that say where it is.
fn telling(name: &str) -> Vec<String> {
    wiki::tokens(name)
        .into_iter()
        .filter(|t| !PLAIN.contains(&t.as_str()))
        .collect()
}

/// Whether word `a` is `b` or a near misspelling of it (one letter off from five letters, two from
/// six).
fn close(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let allowed = match a.len().min(b.len()) {
        0..=4 => return false,
        5 => 1,
        _ => 2,
    };
    if a.len().abs_diff(b.len()) > allowed {
        return false;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let here = (prev + usize::from(ca != cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = here;
        }
    }
    row[b.len()] <= allowed
}

/// The place `said` names: coordinates, else the regions, towns, landmarks and portals whose
/// telling words it holds the most of, all of them. Region and town names may be misspelt a little.
pub fn target_of(w: &World, net: &Network, said: &str) -> Option<Target> {
    if let Some((ns, ew)) = find_coords(said) {
        return Some(Target {
            name: super::situation::coords(ns, ew),
            near: Some((metres(ns, ew), 30.0)),
            ..Target::default()
        });
    }
    let asked: HashSet<String> = wiki::tokens(said).into_iter().collect();
    let holds = |words: &[String]| !words.is_empty() && words.iter().all(|t| asked.contains(t));
    let nearly = |words: &[String]| {
        !words.is_empty() && words.iter().all(|t| asked.iter().any(|a| close(t, a)))
    };
    let mut best = 0;
    let mut found: Vec<(usize, Target)> = Vec::new();
    let mut add = |n: usize, t: Target| {
        best = best.max(n);
        found.push((n, t));
    };
    for (region, words, [s, n, wst, e]) in REGIONS {
        for wd in words {
            let wd = wiki::tokens(wd);
            if nearly(&wd) {
                let (a, b) = (metres(s, wst), metres(n, e));
                add(
                    wd.len(),
                    Target {
                        name: region.to_owned(),
                        within: Some([a[0], a[1], b[0], b[1]]),
                        ..Target::default()
                    },
                );
            }
        }
    }
    for (_, t) in towns::of(w) {
        let wd = wiki::tokens(&t.name);
        if nearly(&wd) {
            add(
                wd.len(),
                Target {
                    near: Some((metres(t.ns, t.ew), IN_TOWN)),
                    name: t.name,
                    ..Target::default()
                },
            );
        }
    }
    // The world's named landmarks, at their drop points.
    for l in towns::world_places(w)
        .towns
        .iter()
        .filter(|t| t.kind == dereth_world_places::towns::TownKind::Landmark)
    {
        let wd = telling(&l.name);
        if holds(&wd) {
            add(
                wd.len(),
                Target {
                    name: l.name.clone(),
                    ends: vec![spot_pos(&l.at)],
                    ..Target::default()
                },
            );
        }
    }
    let mut by_name: HashMap<&str, Vec<NavPos>> = HashMap::new();
    for e in net.store.portals() {
        if let Some(to) = e.to {
            by_name.entry(e.name.as_str()).or_default().push(to);
        }
    }
    for (n, ends) in by_name {
        let wd = telling(n);
        if holds(&wd) {
            add(
                wd.len(),
                Target {
                    name: n.to_owned(),
                    ends,
                    ..Target::default()
                },
            );
        }
    }
    let mut out: Option<Target> = None;
    found.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    for (_, t) in found.into_iter().filter(|(n, _)| *n == best) {
        let o = out.get_or_insert_with(|| Target {
            name: t.name.clone(),
            ..Target::default()
        });
        // The region or town names it; portals of the same name only add ways in.
        if t.within.is_some() || (t.near.is_some() && o.within.is_none()) {
            o.name.clone_from(&t.name);
        }
        o.near = o.near.or(t.near);
        o.within = o.within.or(t.within);
        o.ends.extend(t.ends);
    }
    out
}

// ---------------------------------------------------------------- saying it

/// A place as said: the town there or its coordinates, and the region it lies in.
fn place(w: &World, at: Loc, by: Option<&PortalEdge>) -> String {
    match at.area {
        Area::Dungeon(_) => {
            let n = by.map_or_else(|| "a dungeon".to_owned(), |p| p.name.clone());
            let n = n.strip_prefix("Portal to ").unwrap_or(&n);
            let n = n.strip_suffix(" Portal").unwrap_or(n);
            format!("{n} (indoors)")
        }
        Area::Land => {
            let (ns, ew) = map_of(at.at);
            let c = super::situation::coords(ns, ew);
            let town = towns::of(w)
                .into_iter()
                .find(|(_, t)| dist(metres(t.ns, t.ew), at.at) <= IN_TOWN * 2.0)
                .map(|(_, t)| t.name);
            let region = REGIONS
                .iter()
                .find(|(_, _, [s, n, wst, e])| (*s..=*n).contains(&ns) && (*wst..=*e).contains(&ew))
                .map(|r| format!(", in {}", r.0))
                .unwrap_or_default();
            match town {
                Some(t) => format!("{t} ({c}){region}"),
                None => format!("{c}{region}"),
            }
        }
    }
}

/// How far and which way: `120 m SW`.
fn walking(leg: &Step, to: [f32; 2]) -> String {
    if leg.walk < 15.0 {
        "step".to_owned()
    } else if leg.from.area == Area::Land {
        format!("walk {} {}", far(leg.walk), compass(leg.from.at, to))
    } else {
        format!("walk {}", far(leg.walk))
    }
}

/// The level limits of portal `e`, as `(min, max)` with 0 for none.
fn limits(e: &PortalEdge) -> (i32, i32) {
    (e.levels.0.unwrap_or(0), e.levels.1.unwrap_or(0))
}

/// Route `r` in words, one step after another.
fn say(
    w: &World,
    net: &Network,
    extra: &HashMap<u32, Realm>,
    target: &Target,
    r: &Route,
) -> String {
    let mut steps: Vec<String> = Vec::new();
    for leg in &r.steps {
        match &leg.via {
            Via::Portal(pt) => {
                let from = net.loc(&pt.from, extra);
                let at = if from.area == Area::Land {
                    let (ns, ew) = map_of(from.at);
                    format!(" at {}", super::situation::coords(ns, ew))
                } else {
                    String::new()
                };
                let (min, max) = limits(pt);
                let limit = match (min > 0, max > 0) {
                    (true, true) => format!(", levels {min}-{max}"),
                    (true, false) => format!(", level {min}+"),
                    (false, true) => format!(", up to level {max}"),
                    _ => String::new(),
                };
                steps.push(format!(
                    "{} to the {}{at}{limit} and take it to {}",
                    walking(leg, from.at),
                    pt.name,
                    place(w, leg.to, Some(pt))
                ));
            }
            Via::Recall(name) => {
                steps.push(format!("cast {name} to {}", place(w, leg.to, None)));
            }
            Via::Arrive if leg.walk < 30.0 => {}
            Via::Arrive => {
                let to = target.near.map_or_else(
                    || {
                        let mut p = leg.from.at;
                        if let Some([x0, y0, x1, y1]) = target.within {
                            p = [p[0].clamp(x0, x1), p[1].clamp(y0, y1)];
                        }
                        p
                    },
                    |(p, _)| p,
                );
                let into = if target.within.is_some() {
                    "into"
                } else {
                    "to"
                };
                steps.push(format!("{} {into} {}", walking(leg, to), target.name));
            }
        }
    }
    if steps.is_empty() {
        return format!("they are already in {}", target.name);
    }
    let portals = r
        .steps
        .iter()
        .filter(|l| matches!(l.via, Via::Portal(_)))
        .count();
    let walked: f32 = r.steps.iter().map(|l| l.walk).sum();
    format!(
        "{} ({portals} portal{}, {} on foot)",
        steps.join("; then "),
        if portals == 1 { "" } else { "s" },
        far(walked)
    )
}

/// One notebook page of a route: a step, where it starts, where its portal stands and leads.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub title: String,
    pub text: String,
    /// Where on the map the step's portal stands, or the place it ends (north, east).
    pub at: Option<(f32, f32)>,
}

/// `at` on the map (north, east), when it is on the land.
#[allow(clippy::cast_possible_truncation)]
fn on_map(at: Loc) -> Option<(f32, f32)> {
    (at.area == Area::Land).then(|| {
        let (ns, ew) = map_of(at.at);
        (ns as f32, ew as f32)
    })
}

/// What a dungeon a portal leads into is, for a page.
fn kind(net: &Network, at: Loc) -> &'static str {
    match at.area {
        Area::Dungeon(lb) if net.hubs.contains(&lb) => " It is a hall of portals.",
        Area::Dungeon(lb) if net.hostile.contains(&lb) => " It is a dungeon with monsters.",
        Area::Dungeon(_) => " It is a dungeon.",
        Area::Land => "",
    }
}

/// Metres round a step within which portals of one name need telling apart, and within which a
/// town is named beside bare coordinates.
const SAME_NAME: f32 = 1000.0;
const NEAR_TOWN: f32 = 10_000.0;

/// `at` for a page: [`place`], and for bare coordinates on the land the nearest town.
fn page_place(w: &World, at: Loc, by: Option<&PortalEdge>) -> String {
    let p = place(w, at, by);
    let towns = towns::of(w);
    let bare = at.area == Area::Land
        && !towns
            .iter()
            .any(|(_, t)| dist(metres(t.ns, t.ew), at.at) <= IN_TOWN * 2.0);
    let town = towns
        .iter()
        .map(|(_, t)| (t, dist(metres(t.ns, t.ew), at.at)))
        .filter(|(_, d)| *d <= NEAR_TOWN)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    match town {
        Some((t, d)) if bare => format!(
            "{p}, {} {} of {}",
            far(d),
            compass(metres(t.ns, t.ew), at.at),
            t.name
        ),
        _ => p,
    }
}

/// How many portals named `name` stand within `reach` metres of `at` in its area.
fn named_near(
    net: &Network,
    extra: &HashMap<u32, Realm>,
    at: Loc,
    reach: f32,
    name: &str,
) -> usize {
    net.store
        .portals()
        .iter()
        .filter(|e| e.name.eq_ignore_ascii_case(name))
        .map(|e| net.loc(&e.from, extra))
        .filter(|l| l.area == at.area && (l.area != Area::Land || dist(l.at, at.at) <= reach))
        .count()
}

/// Route `r` as notebook pages, one per step.
fn pages(
    w: &World,
    net: &Network,
    extra: &HashMap<u32, Realm>,
    start: &Start,
    target: &Target,
    r: &Route,
) -> Vec<Page> {
    let legs: Vec<&Step> = r
        .steps
        .iter()
        .filter(|l| l.via != Via::Arrive || l.walk >= 30.0)
        .collect();
    let mut by = None;
    let mut out = Vec::new();
    for (i, leg) in legs.iter().enumerate() {
        let from = if i == 0 {
            page_place(w, net.loc(&start.at, extra), None)
        } else {
            page_place(w, leg.from, by)
        };
        let mut text = format!("You are at {from}.\n");
        let mut spot = None;
        match &leg.via {
            Via::Portal(pt) => {
                let pt_from = net.loc(&pt.from, extra);
                spot = on_map(pt_from);
                let at = if pt_from.area == Area::Land {
                    let (ns, ew) = map_of(pt_from.at);
                    format!(" at {}", super::situation::coords(ns, ew))
                } else {
                    String::new()
                };
                let mut go = walking(leg, pt_from.at);
                if let Some(c) = go.get_mut(0..1) {
                    c.make_ascii_uppercase();
                }
                let _ = writeln!(text, "{go} to the {}{at}.", pt.name);
                let same = named_near(net, extra, leg.from, leg.walk + SAME_NAME, &pt.name);
                if same > 1 {
                    let which = if at.is_empty() {
                        format!("the one {} from where you arrive", far(leg.walk))
                    } else {
                        format!("the one{at}")
                    };
                    let _ = writeln!(
                        text,
                        "{same} portals near here are named {}, so take {which}.",
                        pt.name
                    );
                }
                let (min, max) = limits(pt);
                match (min > 0, max > 0) {
                    (true, true) => {
                        let _ = writeln!(text, "It takes levels {min} to {max}.");
                    }
                    (true, false) => {
                        let _ = writeln!(text, "It takes level {min} and up.");
                    }
                    (false, true) => {
                        let _ = writeln!(text, "It takes levels up to {max}.");
                    }
                    _ => {}
                }
                let _ = write!(
                    text,
                    "It takes you to {}.{}",
                    page_place(w, leg.to, Some(pt)),
                    kind(net, leg.to)
                );
                by = Some(pt);
            }
            Via::Recall(name) => {
                let _ = write!(
                    text,
                    "Cast {name}. It takes you to {}.",
                    page_place(w, leg.to, None)
                );
                by = None;
            }
            Via::Arrive => {
                let into = if target.within.is_some() {
                    "into"
                } else {
                    "to"
                };
                let to = target.near.map_or(leg.from.at, |(p, _)| p);
                spot = on_map(Loc {
                    area: Area::Land,
                    at: to,
                })
                .filter(|_| leg.from.area == Area::Land);
                let mut go = walking(leg, to);
                if let Some(c) = go.get_mut(0..1) {
                    c.make_ascii_uppercase();
                }
                let _ = write!(text, "{go} {into} {}. You are there.", target.name);
            }
        }
        out.push(Page {
            title: format!("To {} ({}/{})", target.name, i + 1, legs.len()),
            text,
            at: spot,
        });
    }
    out
}

/// The `routes` section for question `said` from `speaker` (with `before`, their last question,
/// for a follow-up like "is that the closest?" or one naming only the place), or `None` when it
/// doesn't ask the way.
pub fn section(
    w: &mut World,
    speaker: ObjectGuid,
    said: &str,
    before: Option<&str>,
) -> Option<String> {
    let asks = asks_the_way(said);
    // A place named after a question about the way ("how about the Direlands?") asks it too.
    let follows = !asks && before.is_some_and(asks_the_way);
    if !asks && !follows {
        return None;
    }
    let net = network(w);
    let target = target_of(w, &net, said).or_else(|| {
        before
            .filter(|b| asks && asks_the_way(b))
            .and_then(|b| target_of(w, &net, b))
    });
    if follows && target.is_none() {
        return None;
    }
    let Some(target) = target else {
        return Some(
            "no destination found in the question; if they want a way somewhere, ask which town, \
             region, dungeon or coordinates, and never guess a chain of portals"
                .to_owned(),
        );
    };
    let start = start_of(w, &net, speaker)?;
    let mut extra = HashMap::new();
    learn(
        w,
        &mut extra,
        std::iter::once(&start.at).chain(&target.ends),
    );
    let from = place(w, net.loc(&start.at, &extra), None);
    if let Some((p, r)) = target.near {
        let g = global(&start.at);
        if start.at.cell.0 & 0xFFFF < 0x100 && dist([g.x, g.y], p) <= r {
            return Some(format!(
                "they are already in {} ({from}); say so plainly",
                target.name
            ));
        }
    }
    let found = match routes(&net, &extra, &start, &target) {
        Ok(found) => found,
        Err(why) => {
            let said: Vec<String> = why.iter().map(|(n, r)| refusal_said(n, r)).collect();
            return Some(format!(
                "no way to {} from where they stand ({from}) that they may take: the portals that \
                 lead there turn them away; tell them why plainly, in these words: {}",
                target.name,
                said.join(" ")
            ));
        }
    };
    if found.is_empty() {
        return Some(format!(
            "no way to {} found from where they stand ({from}) by walking and the portals a level \
             {} may take; say so plainly",
            target.name, start.level
        ));
    }
    let notes = found
        .iter()
        .map(|r| pages(w, &net, &extra, &start, &target, r))
        .collect();
    w.ai_players
        .route_pages
        .insert(speaker.full(), (target.name.clone(), notes));
    let mut s = format!(
        "computed by the server from where they stand ({from}), level {}, to {}; the only routes \
         to give, best first: ",
        start.level, target.name
    );
    for (i, r) in found.iter().enumerate() {
        let _ = write!(
            s,
            "{}{}) {}",
            if i > 0 { " | " } else { "" },
            i + 1,
            say(w, &net, &extra, &target, r)
        );
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dereth_navigation::EdgeSource;

    fn land(x: f32, y: f32) -> NavPos {
        land_pos([x, y])
    }

    /// A place inside dungeon landblock `lb`, whose cells are one part.
    fn inside(lb: u16, x: f32, y: f32) -> NavPos {
        NavPos::new(
            CellId((u32::from(lb) << 16) | 0x0100),
            Frame::new(Vec3::new(x, y, 0.0), Quat::IDENTITY),
        )
    }

    fn portal(name: &str, from: NavPos, to: NavPos, min: i32) -> PortalEdge {
        PortalEdge {
            source: EdgeSource::Published,
            wcid: Some(1),
            name: name.to_owned(),
            from,
            to: Some(to),
            verified: 0,
            uses: 0,
            failures: 0,
            levels: ((min > 0).then_some(min), None),
            retired: None,
            requires: Vec::new(),
            shape: None,
        }
    }

    fn net(edges: Vec<PortalEdge>, hostile: &[u16]) -> Network {
        let mut cells = HashMap::new();
        for e in &edges {
            for p in std::iter::once(&e.from).chain(e.to.as_ref()) {
                if p.cell.0 & 0xFFFF >= 0x100 {
                    cells.insert(p.cell.0, Realm::Part(p.cell));
                }
            }
        }
        let mut store = PortalStore::new("w");
        store.merge(edges);
        Network::new(store, cells, None, hostile.iter().copied().collect())
    }

    fn start(x: f32, y: f32, level: i32) -> Start {
        Start {
            at: land(x, y),
            level,
            teleports: Vec::new(),
            traveller: Traveller::at_level(Some(level)),
        }
    }

    fn near(x: f32, y: f32) -> Target {
        Target {
            name: "there".to_owned(),
            near: Some(([x, y], 50.0)),
            ..Target::default()
        }
    }

    fn route(n: &Network, s: &Start, t: &Target) -> Route {
        match search(n, &HashMap::new(), s, t, None) {
            Found::Route(r) => r,
            other => panic!("no route: {other:?}"),
        }
    }

    fn taken(r: &Route) -> Vec<&str> {
        assert!(
            r.steps
                .iter()
                .all(|s| s.via == Via::Arrive || !s.via.taken().is_empty()),
            "no step on from where the route ends"
        );
        r.steps
            .iter()
            .map(|s| s.via.taken())
            .filter(|n| !n.is_empty())
            .collect()
    }

    /// A town with a hub portal; the hub leads far away and into a monster dungeon.
    fn world() -> Network {
        let hub = 7;
        net(
            vec![
                portal(
                    "Portal to Hub",
                    land(1100.0, 1000.0),
                    inside(hub, 0.0, 0.0),
                    0,
                ),
                portal(
                    "Far Town Portal",
                    inside(hub, 20.0, 0.0),
                    land(40_000.0, 1000.0),
                    0,
                ),
                portal("Lair", inside(hub, 40.0, 0.0), inside(9, 0.0, 0.0), 0),
                portal(
                    "Lair Back Door",
                    inside(9, 10.0, 0.0),
                    inside(12, 0.0, 0.0),
                    0,
                ),
                portal(
                    "High Portal",
                    land(1000.0, 1200.0),
                    land(39_000.0, 1000.0),
                    50,
                ),
                portal(
                    "Home Portal",
                    inside(hub, 60.0, 0.0),
                    land(1000.0, 900.0),
                    0,
                ),
            ],
            &[9],
        )
    }

    #[test]
    fn a_hub_has_portals_each_named_differently() {
        let n = world();
        assert!(n.hubs.contains(&7));
        assert!(!n.hubs.contains(&9), "the lair has one");
    }

    /// A cave without monsters whose exits share one name, and a longer way round by land.
    fn cave(road: bool) -> Network {
        let mut ps = vec![
            portal("Cave Portal", land(1100.0, 1000.0), inside(11, 0.0, 0.0), 0),
            portal(
                "Surface Portal",
                inside(11, 10.0, 0.0),
                land(40_000.0, 1000.0),
                0,
            ),
            portal(
                "Surface Portal",
                inside(11, 200.0, 0.0),
                land(9_000.0, 1000.0),
                0,
            ),
        ];
        if road {
            ps.push(portal(
                "Road Portal",
                land(1000.0, 1300.0),
                land(39_000.0, 1000.0),
                0,
            ));
        }
        net(ps, &[])
    }

    #[test]
    fn a_route_crosses_a_dungeon_only_when_it_saves_a_long_walk() {
        let to = near(40_000.0, 1000.0);
        let r = route(&cave(true), &start(1000.0, 1000.0, 10), &to);
        assert_eq!(taken(&r), ["Road Portal"], "the way round, though longer");
        let r = route(&cave(false), &start(1000.0, 1000.0, 10), &to);
        assert_eq!(
            taken(&r),
            ["Cave Portal", "Surface Portal"],
            "through the cave when it is the only way short of walking"
        );
        let r = route(
            &cave(false),
            &start(1000.0, 1000.0, 10),
            &near(9_000.0, 1000.0),
        );
        assert!(
            taken(&r).is_empty(),
            "a walk shorter than a crossing is worth"
        );
    }

    #[test]
    fn a_route_walks_to_the_hub_and_takes_the_far_portal() {
        let n = world();
        let r = route(&n, &start(1000.0, 1000.0, 10), &near(40_000.0, 1000.0));
        assert_eq!(taken(&r), ["Portal to Hub", "Far Town Portal"]);
        assert!((r.steps[0].walk - 100.0).abs() < 0.5, "{}", r.steps[0].walk);
        assert_eq!(r.steps[1].from.area, Area::Dungeon(7));
    }

    #[test]
    fn a_portal_above_the_players_level_is_not_taken() {
        let n = world();
        let r = route(&n, &start(1000.0, 1000.0, 60), &near(39_000.0, 1000.0));
        assert_eq!(
            r.first().taken(),
            "High Portal",
            "level 60 takes the high portal"
        );
        let r = route(&n, &start(1000.0, 1000.0, 10), &near(39_000.0, 1000.0));
        assert_eq!(
            r.first().taken(),
            "Portal to Hub",
            "level 10 goes by the hub"
        );
    }

    #[test]
    fn a_place_only_a_refusing_portal_leads_to_says_why_plainly() {
        let n = net(
            vec![
                portal(
                    "Deep Portal",
                    land(1000.0, 1100.0),
                    inside(20, 0.0, 0.0),
                    30,
                ),
                PortalEdge {
                    requires: vec![Requirement::Quest("vaultkey".to_owned())],
                    ..portal(
                        "Vault Portal",
                        land(1000.0, 1200.0),
                        inside(21, 0.0, 0.0),
                        0,
                    )
                },
            ],
            &[],
        );
        let deep = Target {
            name: "the deep".to_owned(),
            ends: vec![inside(20, 0.0, 0.0)],
            ..Target::default()
        };
        let mut novice = start(1000.0, 1000.0, 10);
        novice.traveller.quests = Some(std::collections::BTreeSet::new());
        let why = routes(&n, &HashMap::new(), &novice, &deep).expect_err("refused");
        let said: Vec<String> = why.iter().map(|(n, r)| refusal_said(n, r)).collect();
        assert_eq!(said, ["You need level 30 for the Deep Portal."]);
        let vault = Target {
            ends: vec![inside(21, 0.0, 0.0)],
            ..deep.clone()
        };
        let why = routes(&n, &HashMap::new(), &novice, &vault).expect_err("refused");
        assert_eq!(
            refusal_said(&why[0].0, &why[0].1),
            "The Vault Portal only lets you through once you have done its quest."
        );
        novice.traveller.quests = Some(["VaultKey".to_owned()].into_iter().collect());
        assert_eq!(
            routes(&n, &HashMap::new(), &novice, &vault).map(|r| r.len()),
            Ok(1)
        );
        let veteran = start(1000.0, 1000.0, 40);
        let r = route(&n, &veteran, &deep);
        assert_eq!(taken(&r), ["Deep Portal"]);
    }

    #[test]
    fn a_route_never_crosses_a_dungeon_with_monsters() {
        let n = world();
        let back = Target {
            name: "behind the lair".to_owned(),
            ends: vec![inside(12, 0.0, 0.0)],
            ..Target::default()
        };
        assert!(matches!(
            search(&n, &HashMap::new(), &start(1000.0, 1000.0, 10), &back, None),
            Found::None
        ));
        // It may end in one.
        let lair = Target {
            name: "Lair".to_owned(),
            ends: vec![inside(9, 0.0, 0.0)],
            ..Target::default()
        };
        let r = route(&n, &start(1000.0, 1000.0, 10), &lair);
        assert_eq!(taken(&r), ["Portal to Hub", "Lair"]);
    }

    #[test]
    fn a_recall_is_taken_when_it_lands_nearer() {
        let n = world();
        let mut s = start(1000.0, 1000.0, 10);
        s.teleports.push(Teleport {
            recall: Recall::Spell(1),
            name: "Lifestone Recall".to_owned(),
            item: None,
            to: land(40_100.0, 1000.0),
            mana: 0,
        });
        let r = route(&n, &s, &near(40_000.0, 1000.0));
        assert_eq!(r.first().taken(), "Lifestone Recall");
        let both = routes(&n, &HashMap::new(), &s, &near(40_000.0, 1000.0)).expect("routes");
        assert_eq!(both.len(), 2);
        assert_eq!(
            both[1].first().taken(),
            "Portal to Hub",
            "the second begins differently"
        );
    }

    #[test]
    fn a_region_is_reached_at_its_edge() {
        let n = world();
        let region = Target {
            name: "the West".to_owned(),
            within: Some([39_500.0, -5000.0, 48_000.0, 5000.0]),
            ..Target::default()
        };
        let r = route(&n, &start(1000.0, 1000.0, 10), &region);
        assert_eq!(taken(&r), ["Portal to Hub", "Far Town Portal"]);
        assert!(
            r.steps.iter().all(|s| s.via != Via::Arrive),
            "the far town lies inside it"
        );
    }

    #[test]
    fn a_dungeon_no_portal_leads_into_has_no_route() {
        let n = world();
        let nowhere = Target {
            name: "nowhere".to_owned(),
            ends: vec![inside(30, 0.0, 0.0)],
            ..Target::default()
        };
        let mut extra = HashMap::new();
        extra.insert(0x001E_0100, Realm::Part(CellId(0x001E_0100)));
        assert!(matches!(
            search(&n, &extra, &start(1000.0, 1000.0, 10), &nowhere, None),
            Found::None
        ));
    }

    #[test]
    fn coordinates_and_the_way_are_read_from_a_question() {
        assert_eq!(
            find_coords("take me to 62.2S 77.1E please"),
            Some((-62.2, 77.1))
        );
        assert_eq!(find_coords("at 1.5 N, 71.8 W?"), Some((1.5, -71.8)));
        assert_eq!(find_coords("where is the lifestone"), None);
        assert!(asks_the_way("I need a portal TO the Direlands"));
        assert!(asks_the_way("how do I get to Mayoi?"));
        assert!(asks_the_way("is that really the closest?"));
        assert!(!asks_the_way("where can I buy scarabs?"));
    }

    #[test]
    fn a_near_misspelling_of_a_long_word_is_close() {
        assert!(close("plains", "planes"));
        assert!(close("direlands", "dirlands"));
        assert!(close("rithwic", "rithwick"));
        assert!(!close("tufa", "tuff"));
        assert!(!close("arwic", "arctic"));
        assert!(!close("holtburg", "hebian"));
    }
}
