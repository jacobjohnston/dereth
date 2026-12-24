//! A world's map marks: what a map needs worked out across everything the world places, beyond
//! its places ([`crate::documents`]): each house, what a dungeon holds (at its entrances), where a
//! portal on the land leads, who takes items, the bindstones, and where creatures spawn.
//!
//! The marks document is tab-separated text with LF line endings (`→` marks a tab):
//!
//! ```text
//! dereth-marks-store→1
//! world→<world name>
//! mark→<kind>→<name>→<at>→<detail or ->
//! ```
//!
//! The kinds ([`MarkKind`]), in the order they are listed:
//!
//! - `cottage`, `villa`, `mansion`: each house's slumlord.
//! - `lifestone`.
//! - `dungeon`: a portal on the land into a dungeon, its detail what the dungeon holds.
//! - `portal`: a portal on the land to elsewhere on the land; `drop` where such a portal leads.
//! - `meeting_hall`: a town's meeting hall portal; `apartments` a portal into a block of
//!   apartments.
//! - `vendor`; `npc` a creature that cannot be attacked and has something to say; `collector` one
//!   that also refuses items (a `Refuse` emote), which is how quests are turned in.
//! - `bindstone`: an allegiance bindstone.
//! - `spawn`: neighbouring landblocks whose encounters come mostly from one spawner, named for it,
//!   its detail the levels and commonest creatures; `camp` the creatures and spawners placed
//!   outdoors in one landblock, named for the commonest.
//!
//! What stands in a dungeon is not marked, since a dungeon has no spot on the land; its entrances'
//! detail sums it up. A room seen from outside (the cell dat's `SeenOutside`, which a caller
//! passes as `rooms`) is a building's, and what stands in it is marked; without the cell dat, a
//! room in a landblock with anything placed outdoors is taken for a building's.
//!
//! `at` is the outdoor position of the mark's spot, at height 0, written as the places write
//! positions. The detail is sentences, joined by an escaped line feed (`\n`). Names and details
//! are written as the places write names. Within a kind, marks are in name order, then by spot.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use crate::content::{id, Placement, Spot, Weenie, WorldSource};
use crate::documents::WorldPlaces;
use crate::text::{field, land_cell, position};

/// The marks document's first line.
pub const MARKS_HEADER: &str = "dereth-marks-store\t1\n";

/// How many landblocks make a spawn area worth marking.
const SPAWN_BLOCKS: usize = 3;
/// How deep spawners that make spawners are followed.
const SPAWN_DEPTH: u32 = 4;
/// How many creatures a spawn area is named for.
const SPAWN_NAMED: usize = 3;

/// What a mark is, in the order the document lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MarkKind {
    Cottage,
    Villa,
    Mansion,
    Lifestone,
    Dungeon,
    Portal,
    Drop,
    MeetingHall,
    Apartments,
    Vendor,
    Npc,
    Collector,
    Bindstone,
    Spawn,
    Camp,
}

impl MarkKind {
    /// Every kind, in the document's order.
    pub const ALL: [Self; 15] = [
        Self::Cottage,
        Self::Villa,
        Self::Mansion,
        Self::Lifestone,
        Self::Dungeon,
        Self::Portal,
        Self::Drop,
        Self::MeetingHall,
        Self::Apartments,
        Self::Vendor,
        Self::Npc,
        Self::Collector,
        Self::Bindstone,
        Self::Spawn,
        Self::Camp,
    ];

    /// The kind as the document writes it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Cottage => "cottage",
            Self::Villa => "villa",
            Self::Mansion => "mansion",
            Self::Lifestone => "lifestone",
            Self::Dungeon => "dungeon",
            Self::Portal => "portal",
            Self::Drop => "drop",
            Self::MeetingHall => "meeting_hall",
            Self::Apartments => "apartments",
            Self::Vendor => "vendor",
            Self::Npc => "npc",
            Self::Collector => "collector",
            Self::Bindstone => "bindstone",
            Self::Spawn => "spawn",
            Self::Camp => "camp",
        }
    }

    /// Reads [`Self::word`].
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.word() == word)
    }
}

/// A mark on the world's map.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub kind: MarkKind,
    pub name: String,
    /// Its spot as the game writes coordinates, north and east, to a hundredth.
    pub ns: f64,
    pub ew: f64,
    /// Sentences, one a line.
    pub detail: Option<String>,
}

impl Mark {
    /// Its spot, out of doors at height 0.
    #[must_use]
    pub fn at(&self) -> Spot {
        spot((self.ns, self.ew))
    }
}

/// The game's coordinates `(ns, ew)` as a point on the land: the land cell it falls in and the
/// point in its landblock, at height 0.
#[must_use]
pub fn spot((ns, ew): (f64, f64)) -> Spot {
    let global = |v: f64| ((v + 101.95) * 240.0).clamp(0.0, 256.0 * 192.0 - 0.001);
    let (gx, gy) = (global(ew), global(ns));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let block = |g: f64| (g / 192.0).floor() as u32;
    let (bx, by) = (block(gx), block(gy));
    #[allow(clippy::cast_possible_truncation)]
    let (x, y) = (
        (gx - f64::from(bx) * 192.0) as f32,
        (gy - f64::from(by) * 192.0) as f32,
    );
    Spot::at(land_cell((bx << 24) | (by << 16), x, y), [x, y, 0.0])
}

/// `at` as the game's coordinates: north, then east.
#[must_use]
pub fn coords(at: &Spot) -> (f64, f64) {
    let along = |n: u32, v: f32| (f64::from(n) * 192.0 + f64::from(v)) / 240.0 - 101.95;
    (
        along((at.cell >> 16) & 0xFF, at.origin[1]),
        along(at.cell >> 24, at.origin[0]),
    )
}

/// The `mark` lines of `marks`.
#[must_use]
pub fn mark_lines(marks: &[Mark]) -> String {
    let mut out = String::new();
    for m in marks {
        let detail = m.detail.as_deref().map_or_else(
            || "-".to_owned(),
            |d| d.lines().map(field).collect::<Vec<_>>().join("\\n"),
        );
        let _ = writeln!(
            out,
            "mark\t{}\t{}\t{}\t{detail}",
            m.kind.word(),
            field(&m.name),
            position(&m.at()),
        );
    }
    out
}

/// The marks document for the world named `world_name`.
#[must_use]
pub fn document(world_name: &str, marks: &[Mark]) -> String {
    let mut out = String::from(MARKS_HEADER);
    out.push_str("world\t");
    out.push_str(&field(world_name));
    out.push('\n');
    out.push_str(&mark_lines(marks));
    out
}

fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn mark(kind: MarkKind, name: &str, (ns, ew): (f64, f64), detail: Option<String>) -> Mark {
    Mark {
        kind,
        name: name.to_owned(),
        ns: round(ns),
        ew: round(ew),
        detail,
    }
}

/// A creature anyone may fight: not marked unattackable.
fn attackable(w: &Weenie) -> bool {
    w.flag(id::bool::ATTACKABLE) != Some(false)
}

/// A house's type by its slumlord ([`id::int::HOUSE_TYPE`]): the weenie's, else by its name.
fn house_type(w: &Weenie) -> Option<i32> {
    w.int(id::int::HOUSE_TYPE)
        .filter(|t| (1..=4).contains(t))
        .or_else(|| {
            ["cottage", "villa", "mansion", "apartment"]
                .iter()
                .zip(1..)
                .find(|(n, _)| w.name().eq_ignore_ascii_case(n))
                .map(|(_, t)| t)
        })
}

const APARTMENT: i32 = 4;

/// `(ns, ew)` as the game writes a place: `42.2N 33.8E`.
fn coords_text((ns, ew): (f64, f64)) -> String {
    format!(
        "{:.1}{} {:.1}{}",
        ns.abs(),
        if ns >= 0.0 { "N" } else { "S" },
        ew.abs(),
        if ew >= 0.0 { "E" } else { "W" }
    )
}

/// Level limits as a sentence: `For levels 30 to 60.`
fn limits_text(min: Option<i32>, max: Option<i32>) -> Option<String> {
    match (min.filter(|&l| l > 0), max.filter(|&l| l > 0)) {
        (Some(lo), Some(hi)) => Some(format!("For levels {lo} to {hi}.")),
        (Some(lo), None) => Some(format!("For levels {lo} and up.")),
        (None, Some(hi)) => Some(format!("For levels up to {hi}.")),
        (None, None) => None,
    }
}

/// `lines` as a detail, one sentence a line; `None` for none.
fn sentences(lines: impl IntoIterator<Item = String>) -> Option<String> {
    let text: Vec<String> = lines.into_iter().collect();
    (!text.is_empty()).then(|| text.join("\n"))
}

/// Creatures, each with its level.
type Made = Arc<Vec<(String, Option<i32>)>>;

/// The creatures a weenie stands for: itself when it is one anyone may fight, else what it
/// spawns, followed through spawners of spawners; each with its level.
struct Spawns<'a> {
    content: &'a dyn WorldSource,
    known: HashMap<u32, Made>,
}

impl Spawns<'_> {
    fn of(&mut self, wcid: u32) -> Made {
        self.follow(wcid, 0)
    }

    fn follow(&mut self, wcid: u32, depth: u32) -> Made {
        if let Some(found) = self.known.get(&wcid) {
            return Arc::clone(found);
        }
        let out = Arc::new(
            self.content
                .weenie(wcid)
                .map(|w| self.of_weenie(&w, depth))
                .unwrap_or_default(),
        );
        self.known.insert(wcid, Arc::clone(&out));
        out
    }

    fn of_weenie(&mut self, w: &Weenie, depth: u32) -> Vec<(String, Option<i32>)> {
        if w.weenie_type == id::kind::CREATURE {
            return if attackable(w) {
                vec![(w.name().to_owned(), w.int(id::int::LEVEL))]
            } else {
                Vec::new()
            };
        }
        let mut out = Vec::new();
        if depth < SPAWN_DEPTH {
            for s in w.spawns.iter().filter(|s| s.wcid != w.class_id) {
                out.extend(self.follow(s.wcid, depth + 1).iter().cloned());
            }
        }
        out
    }
}

/// What a dungeon or an area holds.
#[derive(Debug, Default)]
struct Inside {
    lifestones: u32,
    vendors: u32,
    npcs: u32,
    apartments: u32,
    creatures: BTreeMap<String, u32>,
    levels: Option<(i32, i32)>,
}

impl Inside {
    fn creature(&mut self, name: &str, level: Option<i32>) {
        *self.creatures.entry(name.to_owned()).or_default() += 1;
        if let Some(l) = level.filter(|&l| l > 0) {
            self.levels = Some(self.levels.map_or((l, l), |(a, b)| (a.min(l), b.max(l))));
        }
    }

    /// What it holds as sentences, one a line: `Holds a lifestone and 3 vendors.` and
    /// `Drudge Skulker and Mosswart spawn here at levels 2 to 6.`
    fn text(&self) -> Option<String> {
        let count = |n: u32, one: &str, many: &str| match n {
            0 => None,
            1 => Some(one.to_owned()),
            n => Some(format!("{n} {many}")),
        };
        let held: Vec<String> = [
            count(self.lifestones, "a lifestone", "lifestones"),
            count(self.vendors, "a vendor", "vendors"),
            count(self.npcs, "a person to talk to", "people to talk to"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut out = Vec::new();
        if !held.is_empty() {
            out.push(format!("Holds {}.", and_list(&held)));
        }
        out.extend(self.spawn_text());
        sentences(out)
    }

    /// Its creatures as a sentence: `Drudge Skulker and Mosswart spawn here at levels 2 to 6.`
    fn spawn_text(&self) -> Option<String> {
        if self.creatures.is_empty() {
            return None;
        }
        let named = most_common(&self.creatures, SPAWN_NAMED);
        let verb = if self.creatures.len() == 1 {
            "spawns"
        } else {
            "spawn"
        };
        Some(match self.levels {
            Some((lo, hi)) if lo == hi => format!("{named} {verb} here at level {lo}."),
            Some((lo, hi)) => format!("{named} {verb} here at levels {lo} to {hi}."),
            None => format!("{named} {verb} here."),
        })
    }
}

/// `items` as a list in a sentence: `a, b and c`.
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The `n` commonest names of `counts`, then how many more: `Drudge, Mosswart and 4 more`.
fn most_common(counts: &BTreeMap<String, u32>, n: usize) -> String {
    let mut names: Vec<(&String, &u32)> = counts.iter().collect();
    names.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let mut shown: Vec<String> = names.iter().take(n).map(|(s, _)| (*s).clone()).collect();
    if names.len() > n {
        shown.push(format!("{} more", names.len() - n));
    }
    and_list(&shown)
}

/// Placed instances, each with its weenie.
type Placed<'a> = Vec<(&'a Placement, Arc<Weenie>)>;

/// Every mark of `content`, whose `places` are read already, in kind, then name, then spot
/// order. `rooms` says whether an interior cell is seen from outside (a building's room); `None`
/// for a cell it does not know.
#[must_use]
pub fn marks(
    content: &dyn WorldSource,
    places: &WorldPlaces,
    rooms: Option<&dyn Fn(u32) -> Option<bool>>,
) -> Vec<Mark> {
    let placements = content.placements();
    let mut weenies: HashMap<u32, Option<Arc<Weenie>>> = HashMap::new();
    let mut by_kind: HashMap<u32, Placed<'_>> = HashMap::new();
    for p in &placements {
        let w = weenies
            .entry(p.wcid)
            .or_insert_with(|| content.weenie(p.wcid))
            .clone();
        if let Some(w) = w {
            by_kind.entry(w.weenie_type).or_default().push((p, w));
        }
    }
    let mut take = |k: u32| by_kind.remove(&k).unwrap_or_default();
    let lifestones = take(id::kind::LIFESTONE);
    let vendors = take(id::kind::VENDOR);
    let creatures = take(id::kind::CREATURE);
    let houses = take(id::kind::SLUMLORD);
    let bindstones = take(id::kind::ALLEGIANCE_BINDSTONE);
    let spawners: Placed<'_> = take(id::kind::GENERIC)
        .into_iter()
        .filter(|(_, w)| !w.spawns.is_empty())
        .collect();

    // Without the cell dat, a room is a building's when its landblock has anything outdoors.
    let land_blocks: HashSet<u32> = placements
        .iter()
        .filter(|p| !p.at.indoors())
        .map(|p| p.at.landblock())
        .collect();
    let on_land = |cell: u32| {
        cell & 0xFFFF < 0x100
            || rooms
                .and_then(|r| r(cell))
                .unwrap_or_else(|| land_blocks.contains(&(cell >> 16)))
    };
    let at = |p: &Placement| coords(&p.at);
    let mut spawns = Spawns {
        content,
        known: HashMap::new(),
    };
    let mut out = Vec::new();

    // What each dungeon holds.
    let mut inside: HashMap<u32, Inside> = HashMap::new();
    for (p, _) in vendors.iter().filter(|(p, _)| !on_land(p.at.cell)) {
        inside.entry(p.at.landblock()).or_default().vendors += 1;
    }
    for (p, _) in lifestones.iter().filter(|(p, _)| !on_land(p.at.cell)) {
        inside.entry(p.at.landblock()).or_default().lifestones += 1;
    }
    for (p, w) in houses.iter().filter(|(p, _)| !on_land(p.at.cell)) {
        if house_type(w) == Some(APARTMENT) {
            inside.entry(p.at.landblock()).or_default().apartments += 1;
        }
    }
    for (p, w) in creatures.iter().filter(|(p, _)| !on_land(p.at.cell)) {
        let here = inside.entry(p.at.landblock()).or_default();
        if attackable(w) {
            here.creature(w.name(), w.int(id::int::LEVEL));
        } else if !w.emotes.is_empty() {
            here.npcs += 1;
        }
    }
    for (p, w) in spawners.iter().filter(|(p, _)| !on_land(p.at.cell)) {
        let made = spawns.of_weenie(w, 0);
        let here = inside.entry(p.at.landblock()).or_default();
        for (name, level) in made {
            here.creature(&name, level);
        }
    }

    // The apartments a dungeon leads to: its own, and those one portal further in (a block of
    // apartments is reached through a hall of portals).
    let mut onward: HashMap<u32, HashSet<u32>> = HashMap::new();
    for e in places.portals.iter().filter(|e| !on_land(e.from.cell)) {
        onward
            .entry(e.from.landblock())
            .or_default()
            .insert(e.to.landblock());
    }
    let apartments = |block: u32| -> u32 {
        let own = |b: &u32| inside.get(b).map_or(0, |h| h.apartments);
        own(&block)
            + onward.get(&block).map_or(0, |next| {
                next.iter().filter(|&&b| b != block).map(own).sum()
            })
    };

    // Portals on the land: into dungeons, apartments and meeting halls, or across the land.
    let mut drops: BTreeMap<(i64, i64), Mark> = BTreeMap::new();
    for e in places.portals.iter().filter(|e| on_land(e.from.cell)) {
        let name = e.name.as_str();
        let here = coords(&e.from);
        let limits = limits_text(e.min_level, e.max_level);
        let hall = name.contains("Meeting Hall");
        if !on_land(e.to.cell) {
            let block = e.to.landblock();
            let flats = apartments(block);
            let (kind, detail) = if hall {
                (MarkKind::MeetingHall, None)
            } else if flats > 0 {
                (
                    MarkKind::Apartments,
                    Some(format!("Leads to {flats} apartments.")),
                )
            } else {
                (MarkKind::Dungeon, inside.get(&block).and_then(Inside::text))
            };
            out.push(mark(
                kind,
                name,
                here,
                sentences(limits.into_iter().chain(detail)),
            ));
            continue;
        }
        let there = coords(&e.to);
        let detail =
            sentences(std::iter::once(format!("Leads to {}.", coords_text(there))).chain(limits));
        let kind = if hall {
            MarkKind::MeetingHall
        } else {
            MarkKind::Portal
        };
        out.push(mark(kind, name, here, detail));
        #[allow(clippy::cast_possible_truncation)]
        let key = (
            (there.0 * 10.0).round() as i64,
            (there.1 * 10.0).round() as i64,
        );
        drops
            .entry(key)
            .and_modify(|d| {
                if !d.name.split(", ").any(|n| n == name) {
                    d.name.push_str(", ");
                    d.name.push_str(name);
                }
            })
            .or_insert_with(|| {
                mark(
                    MarkKind::Drop,
                    name,
                    there,
                    Some(format!("A portal at {} leads here.", coords_text(here))),
                )
            });
    }
    out.extend(drops.into_values());

    for (p, w) in lifestones.iter().filter(|(p, _)| on_land(p.at.cell)) {
        out.push(mark(MarkKind::Lifestone, w.name(), at(p), None));
    }
    for (p, w) in vendors.iter().filter(|(p, _)| on_land(p.at.cell)) {
        out.push(mark(MarkKind::Vendor, w.name(), at(p), None));
    }
    for (p, w) in creatures.iter().filter(|(p, _)| on_land(p.at.cell)) {
        if attackable(w) || w.emotes.is_empty() {
            continue;
        }
        let kind = if w.emotes.contains(&id::emote::REFUSE) {
            MarkKind::Collector
        } else {
            MarkKind::Npc
        };
        out.push(mark(kind, w.name(), at(p), None));
    }
    for (p, w) in houses.iter().filter(|(p, _)| on_land(p.at.cell)) {
        let kind = match house_type(w) {
            Some(1) => MarkKind::Cottage,
            Some(2) => MarkKind::Villa,
            Some(3) => MarkKind::Mansion,
            _ => continue,
        };
        out.push(mark(kind, w.name(), at(p), None));
    }
    for (p, w) in bindstones.iter().filter(|(p, _)| on_land(p.at.cell)) {
        out.push(mark(MarkKind::Bindstone, w.name(), at(p), None));
    }

    out.extend(spawn_areas(content, &mut spawns));
    out.extend(camps(&mut spawns, &creatures, &spawners));

    out.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.ns.total_cmp(&b.ns))
            .then_with(|| a.ew.total_cmp(&b.ew))
    });
    out
}

/// The spawn areas: neighbouring landblocks whose encounters come mostly from the same spawner,
/// named for it, each marked at the landblock nearest its middle.
fn spawn_areas(content: &dyn WorldSource, spawns: &mut Spawns<'_>) -> Vec<Mark> {
    // Each landblock's commonest encounter.
    let mut counts: BTreeMap<u32, BTreeMap<u32, u32>> = BTreeMap::new();
    for e in content.encounters() {
        *counts
            .entry(e.landblock & 0xFFFF)
            .or_default()
            .entry(e.wcid)
            .or_default() += 1;
    }
    let region: BTreeMap<u32, u32> = counts
        .into_iter()
        .filter_map(|(block, c)| {
            c.into_iter()
                .max_by_key(|&(w, n)| (n, std::cmp::Reverse(w)))
                .map(|(w, _)| (block, w))
        })
        .collect();
    let mut out = Vec::new();
    let mut taken: HashSet<u32> = HashSet::new();
    for (&seed, &wcid) in &region {
        if !taken.insert(seed) {
            continue;
        }
        let mut members = vec![seed];
        let mut queue = vec![seed];
        while let Some(b) = queue.pop() {
            for n in neighbours(b) {
                if region.get(&n) == Some(&wcid) && taken.insert(n) {
                    members.push(n);
                    queue.push(n);
                }
            }
        }
        if members.len() < SPAWN_BLOCKS {
            continue;
        }
        let mut area = Inside::default();
        for (name, level) in spawns.of(wcid).iter() {
            area.creature(name, *level);
        }
        if area.creatures.is_empty() {
            continue;
        }
        let name = content
            .weenie(wcid)
            .map(|w| region_name(w.name()))
            .filter(|n| !n.is_empty() && !n.contains("Unnamed"))
            .unwrap_or_else(|| most_common(&area.creatures, SPAWN_NAMED));
        let centres: Vec<(f64, f64)> = members
            .iter()
            .map(|&b| coords(&Spot::at(b << 16, [96.0, 96.0, 0.0])))
            .collect();
        out.push(mark(
            MarkKind::Spawn,
            &name,
            nearest_middle(&centres),
            area.text(),
        ));
    }
    out
}

/// The camps: the creatures and spawners placed outdoors in one landblock, named for its
/// commonest creatures and marked at the one nearest their middle.
fn camps(spawns: &mut Spawns<'_>, creatures: &Placed<'_>, spawners: &Placed<'_>) -> Vec<Mark> {
    let mut camps: BTreeMap<u32, (Inside, Vec<(f64, f64)>)> = BTreeMap::new();
    for (p, w) in creatures
        .iter()
        .filter(|(p, w)| !p.at.indoors() && attackable(w))
    {
        let camp = camps.entry(p.at.landblock()).or_default();
        camp.0.creature(w.name(), w.int(id::int::LEVEL));
        camp.1.push(coords(&p.at));
    }
    for (p, w) in spawners.iter().filter(|(p, _)| !p.at.indoors()) {
        let made = spawns.of_weenie(w, 0);
        if made.is_empty() {
            continue;
        }
        let camp = camps.entry(p.at.landblock()).or_default();
        for (name, level) in made {
            camp.0.creature(&name, level);
        }
        camp.1.push(coords(&p.at));
    }
    camps
        .values()
        .filter(|(camp, _)| !camp.creatures.is_empty())
        .map(|(camp, spots)| {
            mark(
                MarkKind::Camp,
                &most_common(&camp.creatures, SPAWN_NAMED),
                nearest_middle(spots),
                camp.spawn_text(),
            )
        })
        .collect()
}

/// The four landblocks beside `b` (`0xXXYY`).
fn neighbours(b: u32) -> impl Iterator<Item = u32> {
    let (x, y) = (b >> 8, b & 0xFF);
    [
        (x > 0).then(|| b - 0x100),
        (x < 0xFF).then(|| b + 0x100),
        (y > 0).then(|| b - 1),
        (y < 0xFF).then(|| b + 1),
    ]
    .into_iter()
    .flatten()
}

/// Of `spots`, the one nearest their mean.
fn nearest_middle(spots: &[(f64, f64)]) -> (f64, f64) {
    #[allow(clippy::cast_precision_loss)]
    let n = spots.len().max(1) as f64;
    let mean = (
        spots.iter().map(|s| s.0).sum::<f64>() / n,
        spots.iter().map(|s| s.1).sum::<f64>() / n,
    );
    let d = |p: &(f64, f64)| (p.0 - mean.0).powi(2) + (p.1 - mean.1).powi(2);
    spots
        .iter()
        .copied()
        .min_by(|a, b| d(a).total_cmp(&d(b)))
        .unwrap_or(mean)
}

/// A spawner's name as a place: `Low North Forest Mix Generator` is `Low North Forest`.
fn region_name(name: &str) -> String {
    let mut name = name.trim();
    for tail in [" Generator", " Gen", " Mix"] {
        name = name.strip_suffix(tail).unwrap_or(name).trim_end();
    }
    name.to_owned()
}

#[cfg(test)]
#[path = "marks_tests.rs"]
mod tests;
