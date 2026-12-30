//! The towns AI Players fill: where each stands, its size and the level it is for.
//!
//! A world's towns are read from its own content (`dereth_world_places::towns`): the drop points
//! its portals lead to, each confirmed by the vendors round it. The table here is the fallback,
//! with each town's size, its centre and a first guess at its level (used only where the land
//! round a town gives none, see `levels::town_level`): a row the world's towns name stands, at its
//! centre unless their drop point is elsewhere; a row they lack stands by its era; and a town they
//! find that no row names joins the table.

use std::sync::Arc;

use dereth_primitives::era::EraId;
use dereth_world_places::towns::TownKind;
use dereth_world_places::WorldPlaces;

use crate::World;

/// How many AI Players a town holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Hub,
    Town,
    Outpost,
}

impl Size {
    #[must_use]
    pub const fn capacity(self) -> usize {
        match self {
            Self::Hub => 12,
            Self::Town => 8,
            Self::Outpost => 4,
        }
    }
}

/// One row of the table: a town's name, north and east map coordinates, the first era it stands
/// in, its size, the level it is for, and where its Advocate stands if set by hand (north, east).
#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub name: &'static str,
    pub ns: f64,
    pub ew: f64,
    pub era: EraId,
    pub size: Size,
    pub level: u32,
    pub post: Option<(f64, f64)>,
}

const fn town(name: &'static str, ns: f64, ew: f64, era: EraId, size: Size, level: u32) -> Row {
    Row {
        name,
        ns,
        ew,
        era,
        size,
        level,
        post: None,
    }
}

/// Town `t` with its Advocate's post set by hand, at map coordinates `ns`, `ew`.
#[allow(dead_code)]
const fn posted_at(t: Row, ns: f64, ew: f64) -> Row {
    Row {
        post: Some((ns, ew)),
        ..t
    }
}

use EraId::{Infiltration as I, Launch as L};
use Size::{Hub, Outpost, Town as T};

pub const TOWNS: [Row; 33] = [
    town("Al-Arqas", -31.17, 13.9, L, T, 10),
    town("Al-Jalima", 7.44, 4.83, L, T, 20),
    town("Arwic", 33.49, 56.78, L, Hub, 10),
    town("Ayan Baqur", -59.79, -87.91, I, Outpost, 60),
    town("Baishi", -49.43, 62.5, L, T, 30),
    town("Cragstone", 25.58, 49.19, L, Hub, 10),
    town("Dryreach", -7.9, 72.97, L, Outpost, 25),
    town("Eastham", 17.73, 63.37, L, T, 10),
    town("Fort Tethana", 1.55, -71.77, L, Outpost, 50),
    town("Glenden Wood", 29.74, 27.46, L, T, 5),
    town("Hebian-to", -39.17, 83.13, L, Hub, 15),
    town("Holtburg", 42.28, 33.31, L, Hub, 1),
    town("Kara", -83.29, 47.06, L, Outpost, 40),
    town("Khayyaban", -47.55, 24.71, L, T, 30),
    town("Kryst", -74.31, 84.41, I, Outpost, 60),
    town("Lin", -54.53, 73.21, L, T, 25),
    town("Lytelthorpe", 0.74, 51.43, L, T, 15),
    town("MacNiall's Freehold", -73.96, 92.19, I, Outpost, 70),
    town("Mayoi", -61.8, 82.09, L, T, 30),
    town("Nanto", -52.68, 82.27, L, Hub, 25),
    town("Qalaba'r", -74.34, 19.16, L, Hub, 35),
    town("Rithwic", 10.55, 58.27, L, T, 5),
    town("Samsur", -2.93, 19.44, L, T, 5),
    town("Sawato", -28.73, 59.39, L, T, 15),
    town("Shoushi", -33.57, 72.73, L, Hub, 1),
    town("Tou-Tou", -30.28, 94.77, L, Outpost, 40),
    town("Tufa", -14.0, 5.3, L, T, 15),
    town("Uziz", -25.14, 28.19, L, T, 20),
    town("Wai Jhou", -62.06, -51.3, I, Outpost, 60),
    town("Xarabydun", -41.87, 15.81, I, Outpost, 35),
    town("Yanshi", -12.13, 42.58, L, T, 15),
    town("Yaraq", -21.51, -1.52, L, Hub, 1),
    town("Zaikhal", 13.6, 0.61, L, Hub, 15),
];

/// One town of a world: its name, north and east map coordinates, its size, the level it is for,
/// where its Advocate stands if set by hand (north, east), and whether it stands in the world.
#[derive(Debug, Clone, PartialEq)]
pub struct Town {
    pub name: String,
    pub ns: f64,
    pub ew: f64,
    pub size: Size,
    pub level: u32,
    pub post: Option<(f64, f64)>,
    pub stands: bool,
}

/// Metres from a row's centre a found town may be and still be that row's, standing there.
const SAME_TOWN: f64 = 400.0;
/// Vendors a town no row names needs to be a town rather than an outpost.
const TOWN_VENDORS: usize = 12;

/// A name as compared: its letters and digits, in lower case.
fn plain(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Map coordinates (north, east) of a spot.
fn map_of(at: &dereth_world_places::Spot) -> (f64, f64) {
    let g = super::knowledge::global_of(at.cell, at.origin[0], at.origin[1]);
    super::knowledge::map_of(g)
}

/// The towns of a world of era `era` whose content found the towns `found`: every row of
/// [`TOWNS`], in order, then each found town no row names.
#[must_use]
pub fn derive(era: EraId, found: &[dereth_world_places::towns::Town]) -> Vec<Town> {
    let towns: Vec<(&dereth_world_places::towns::Town, (f64, f64))> = found
        .iter()
        .filter(|t| t.kind == TownKind::Town)
        .map(|t| (t, map_of(&t.at)))
        .collect();
    let mut taken = vec![false; towns.len()];
    let mut out: Vec<Town> = Vec::new();
    for row in &TOWNS {
        let by_name = towns
            .iter()
            .position(|(t, _)| plain(&t.name) == plain(row.name));
        let by_place = || {
            towns.iter().enumerate().position(|(i, (_, at))| {
                !taken[i] && super::distance_m(*at, (row.ns, row.ew)) <= SAME_TOWN
            })
        };
        let found = by_name.filter(|i| !taken[*i]).or_else(by_place);
        if let Some(i) = found {
            taken[i] = true;
        }
        // Where it stands in this world, when not where the table has it.
        let (ns, ew) = found
            .map(|i| towns[i].1)
            .filter(|at| super::distance_m(*at, (row.ns, row.ew)) > SAME_TOWN)
            .unwrap_or((row.ns, row.ew));
        out.push(Town {
            name: row.name.to_owned(),
            ns,
            ew,
            size: row.size,
            level: row.level,
            post: row.post,
            stands: found.is_some() || row.era <= era,
        });
    }
    for (i, (t, at)) in towns.iter().enumerate() {
        let near = out
            .iter()
            .any(|o| o.stands && super::distance_m((o.ns, o.ew), *at) <= SAME_TOWN);
        if taken[i] || near {
            continue;
        }
        out.push(Town {
            name: t.name.clone(),
            ns: at.0,
            ew: at.1,
            size: if t.vendors >= TOWN_VENDORS {
                Size::Town
            } else {
                Size::Outpost
            },
            level: 0,
            post: None,
            stands: true,
        });
    }
    out
}

/// The world's places (its portals, towns and landmarks) as its content gives them, read once.
pub fn world_places(w: &World) -> Arc<WorldPlaces> {
    Arc::clone(w.ai_players.world_places.get_or_init(|| {
        let started = std::time::Instant::now();
        let places = WorldPlaces::of(&empyrean_content::places::ServerContent::new(&*w.content));
        log::info!(
            "AI Players: the world's places: {} portals, {} towns and landmarks, in {:?}",
            places.portals.len(),
            places.towns.len(),
            started.elapsed()
        );
        Arc::new(places)
    }))
}

/// The world's towns, by index: every row of [`TOWNS`], then the towns its content found that
/// no row names. Worked out once.
pub fn all(w: &World) -> Arc<Vec<Town>> {
    if let Some(t) = w.ai_players.towns.get() {
        return Arc::clone(t);
    }
    let towns = Arc::new(derive(w.era.id, &world_places(w).towns));
    Arc::clone(w.ai_players.towns.get_or_init(|| towns))
}

/// Town `town` of the world.
#[must_use]
pub fn get(w: &World, town: usize) -> Town {
    all(w)[town].clone()
}

/// The towns standing in the world, with their indexes.
pub fn of(w: &World) -> Vec<(usize, Town)> {
    all(w)
        .iter()
        .enumerate()
        .filter(|(_, t)| t.stands)
        .map(|(i, t)| (i, t.clone()))
        .collect()
}

/// The world's town named `name`, ignoring case.
pub fn named(w: &World, name: &str) -> Option<(usize, Town)> {
    let name = name.trim();
    of(w)
        .into_iter()
        .find(|(_, t)| t.name.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dereth_world_places::Spot;

    /// A town found at map coordinates `ns`, `ew` with `vendors` vendors.
    fn found(name: &str, ns: f64, ew: f64, vendors: usize) -> dereth_world_places::towns::Town {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (
            ((ew + 101.95) * 240.0) as f32,
            ((ns + 101.95) * 240.0) as f32,
        );
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (bx, by) = ((x / 192.0) as u32, (y / 192.0) as u32);
        dereth_world_places::towns::Town {
            kind: TownKind::Town,
            name: name.to_owned(),
            at: Spot::at(
                (bx << 24) | (by << 16) | 1,
                [x - bx as f32 * 192.0, y - by as f32 * 192.0, 0.0],
            ),
            vendors,
            landmark: false,
        }
    }

    fn index(name: &str) -> usize {
        TOWNS.iter().position(|t| t.name == name).expect(name)
    }

    #[test]
    fn a_world_with_no_towns_found_has_the_table_by_era() {
        let launch = derive(EraId::Launch, &[]);
        assert_eq!(launch.len(), TOWNS.len());
        assert!(launch[index("Holtburg")].stands);
        assert!(!launch[index("Ayan Baqur")].stands, "not yet in 1999");
        assert!(derive(EraId::Eor, &[]).iter().all(|t| t.stands));
    }

    #[test]
    fn a_found_town_moves_its_row_and_a_new_one_joins() {
        let towns = derive(
            EraId::Launch,
            &[
                found("Hebian-To", -38.88, 82.63, 30),
                found("Yanshi", -10.74, 46.55, 17),
                found("Ayan Baqur", -60.46, -87.98, 12),
                found("Danby's Outpost", 23.17, -29.85, 4),
                found("Sanamar", 72.07, -60.9, 28),
                found("Freehold", -73.9, 92.1, 3),
                found("Ahurenga", 46.09, -89.77, 7),
            ],
        );
        let hebian = &towns[index("Hebian-to")];
        assert_eq!(hebian.name, "Hebian-to", "the table's name");
        assert!(
            (hebian.ns + 39.17).abs() < 0.01,
            "the table's centre, near the drop point"
        );
        assert!(
            (towns[index("Yanshi")].ew - 46.55).abs() < 0.01,
            "where it stands now"
        );
        assert!(towns[index("Ayan Baqur")].stands, "found, whatever its era");
        assert!(
            towns[index("MacNiall's Freehold")].stands,
            "found by where it is"
        );
        let extra: Vec<(&str, Size)> = towns[TOWNS.len()..]
            .iter()
            .map(|t| (t.name.as_str(), t.size))
            .collect();
        assert_eq!(
            extra,
            [
                ("Danby's Outpost", Size::Outpost),
                ("Sanamar", Size::Town),
                ("Ahurenga", Size::Outpost)
            ]
        );
    }
}
