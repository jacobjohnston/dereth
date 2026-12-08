//! Where an AI Player arrives: a spot chosen and tried before it enters the world, written into
//! the character so it appears there, as a player logging in where they left.
//!
//! A spot is tried with the same placement a login makes: one inside a wall or a static outdoors
//! is refused there, and ACE then relocates the character, so such a spot is never chosen.

use empyrean_entity::enums::{PhysicsState, PositionType, PropertyDataId, PropertyFloat};
use empyrean_entity::{LandblockId, Position, Vector2};

use super::{hunt, places, towns, walk};
use crate::entity::position_extensions;
use crate::physics::phys_ext;
use crate::World;
use dereth_primitives::num::math as m;

/// The body a player enters the world with: solid, falling, in its pink bubble.
const PLAYER_STATE: PhysicsState = PhysicsState(
    PhysicsState::Gravity.0
        | PhysicsState::IgnoreCollisions.0
        | PhysicsState::Hidden.0
        | PhysicsState::EdgeSlide.0,
);
/// Metres a placement may move a body and still be where it was meant to stand.
const SETTLE: f32 = 0.25;
/// Metres apart AI Players arrive; closer only where no such spot is found.
const APART: f32 = 6.0;
const CROWDED: f32 = 2.5;
/// Metres an arrival keeps from a townsperson, a shop door or the lifestone, and from a portal.
const FROM_PLACE: f32 = 3.0;
const FROM_PORTAL: f32 = 6.0;
/// Spots tried at each spacing.
const TRIES: usize = 30;
/// Metres from its ground's centre a hunter arrives.
const ON_GROUND: f32 = 40.0;

/// What an AI Player arrives as.
#[derive(Debug, Clone, Copy)]
pub enum Arrival {
    Town(usize),
    Ground(u16),
    Advocate(usize),
}

/// Metres from the centre of a town that lists no places its AI Players arrive, by its size.
const fn spread(size: towns::Size) -> f32 {
    match size {
        towns::Size::Hub => 70.0,
        towns::Size::Town => 50.0,
        towns::Size::Outpost => 30.0,
    }
}

/// A spot for character `id` to arrive at as `arrival`, where its body will stand.
pub fn choose(w: &mut World, id: u32, arrival: Arrival) -> Option<Position> {
    let taken = taken(w, id, matches!(arrival, Arrival::Advocate(_)));
    match arrival {
        Arrival::Advocate(town) => {
            // Its post, or a step from it.
            let post = super::advocates::post(w, town).at;
            let centre = centre(w, town);
            [(0.0, 0.0), (0.5, 2.0), (2.0, 6.0)]
                .iter()
                .find_map(|&(near, far)| {
                    (0..if far > 0.0 { TRIES } else { 1 }).find_map(|_| {
                        let spot = around(w, post, near, far);
                        fits(w, id, spot, centre, &taken, &[], 0.0)
                    })
                })
        }
        Arrival::Ground(ground) => {
            let centre = hunt::centre_of(ground);
            [(APART, ON_GROUND), (CROWDED, ON_GROUND * 2.0)]
                .iter()
                .find_map(|&(apart, far)| {
                    (0..TRIES).find_map(|_| {
                        let spot = around(w, centre, 0.0, far);
                        let toward = around(w, spot, 5.0, 5.0);
                        fits(w, id, spot, toward, &taken, &[], apart)
                    })
                })
        }
        Arrival::Town(town) => {
            let t = towns::get(w, town);
            let centre = centre(w, town);
            let marks = places::of_town(w, town);
            let outdoors: Vec<places::Place> =
                marks.iter().filter(|p| !p.indoors).copied().collect();
            [(APART, 1.0), (CROWDED, 1.5)]
                .iter()
                .find_map(|&(apart, wider)| {
                    (0..TRIES).find_map(|_| {
                        // By something of the town's, where a player would be: its places stand
                        // all through it. Anywhere near the centre where it lists none.
                        let spot = if marks.is_empty() {
                            around(w, centre, 0.0, spread(t.size) * wider)
                        } else {
                            let p = marks[w.ai_players.below(marks.len())];
                            around(w, p.at, 4.0, 14.0 * wider)
                        };
                        fits(w, id, spot, centre, &taken, &outdoors, apart)
                    })
                })
        }
    }
}

/// Town `town`'s centre in world metres.
fn centre(w: &World, town: usize) -> [f32; 2] {
    let t = towns::get(w, town);
    #[allow(clippy::cast_possible_truncation)]
    [
        ((t.ew + 101.95) * 240.0) as f32,
        ((t.ns + 101.95) * 240.0) as f32,
    ]
}

/// A spot from `near` to `far` metres round `at`, evenly over the ring.
fn around(w: &mut World, at: [f32; 2], near: f32, far: f32) -> [f32; 2] {
    let angle = w.ai_players.unit() * std::f32::consts::TAU;
    let r = (near * near + w.ai_players.unit() * (far * far - near * near)).sqrt();
    [at[0] + m::cosf(angle) * r, at[1] + m::sinf(angle) * r]
}

/// Where everyone else stands or is bound: AI Players (standing, heading or arriving), real
/// players, and, but for an Advocate, the Advocates' posts.
fn taken(w: &World, me: u32, advocate: bool) -> Vec<[f32; 2]> {
    let mut out: Vec<[f32; 2]> = w
        .ai_players
        .bots
        .iter()
        .filter(|(id, _)| **id != me)
        .flat_map(|(_, b)| b.walk.as_ref().map(|wk| wk.to))
        .collect();
    out.extend(
        w.ai_players
            .arrivals
            .iter()
            .filter(|(id, _)| **id != me)
            .map(|(_, at)| *at),
    );
    for g in crate::managers::player_manager::get_all_online(w) {
        if g.full() == me {
            continue;
        }
        if let Some(l) = w.objects.get(g).and_then(|o| o.location()) {
            if !l.indoors() {
                let g = walk::global(&l);
                out.push([g[0], g[1]]);
            }
        }
    }
    if !advocate {
        out.extend(w.ai_players.posts.values().map(|p| p.at));
    }
    out
}

/// The position at world metres `spot`, facing `toward`, where character `id` stands on open,
/// walkable ground outdoors, `apart` metres from everyone in `taken` and clear of `marks`.
fn fits(
    w: &mut World,
    id: u32,
    spot: [f32; 2],
    toward: [f32; 2],
    taken: &[[f32; 2]],
    marks: &[places::Place],
    apart: f32,
) -> Option<Position> {
    let far = |a: [f32; 2], d: f32| m::hypotf(a[0] - spot[0], a[1] - spot[1]) >= d;
    if !taken.iter().all(|t| far(*t, apart)) {
        return None;
    }
    let clear = marks.iter().all(|p| {
        far(
            p.at,
            if p.kind == places::Kind::Portal {
                FROM_PORTAL
            } else {
                FROM_PLACE
            },
        )
    });
    if !clear {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    let map = Vector2::new(
        (f64::from(spot[0]) / 240.0 - 101.95) as f32,
        (f64::from(spot[1]) / 240.0 - 101.95) as f32,
    );
    let mut pos = Position::from_map_coordinates(map);
    if position_extensions::adjust_map_coords(w, &mut pos).is_err()
        || pos.indoors()
        || !position_extensions::is_walkable(w, &pos)
    {
        return None;
    }
    walk::face(&mut pos, [toward[0], toward[1], 0.0]);
    let placed = placed_at(w, id, &pos)?;
    let stands = placed.landblock_id().raw() & 0xFFFF < 0x100
        && m::hypotf(
            placed.position_x - pos.position_x,
            placed.position_y - pos.position_y,
        ) <= SETTLE;
    stands.then_some(placed)
}

/// Writes `pos` as character `id`'s location, where it enters the world.
pub fn set_location(w: &mut World, id: u32, pos: &Position) {
    if let Some(p) = w.player_manager.offline_players.get_mut(&id) {
        p.biota.set_position(PositionType::Location, pos);
    }
}

/// Where character `id`'s body would stand entering the world at `pos`, as the login places it;
/// `None` where it would not be placed.
pub fn placed_at(w: &mut World, id: u32, pos: &Position) -> Option<Position> {
    let (setup, scale) =
        w.player_manager
            .offline_players
            .get(&id)
            .map_or((0x0200_0001, 1.0), |p| {
                (
                    p.get_property(PropertyDataId::Setup).unwrap_or(0x0200_0001),
                    p.get_property(PropertyFloat::DefaultScale).unwrap_or(1.0),
                )
            });
    #[allow(clippy::cast_possible_truncation)]
    probe(w, setup, scale as f32, pos)
}

/// Where a body of setup `setup` at `scale` would stand placed at `pos`.
fn probe(w: &mut World, setup: u32, scale: f32, pos: &Position) -> Option<Position> {
    let cell = phys_ext::get_landcell_loading(w, pos.cell())?;
    let mut at = phys_ext::to_physics_position(pos);
    at.cell = cell;
    let h = phys_ext::make_anim_object(w, setup, true);
    phys_ext::set_scale_static(w, h, scale);
    phys_ext::set_state(w, h, PLAYER_STATE);
    let placed = w.physics.placement_transition(h, &at).and_then(|t| {
        let cell = t.sphere_path.curr_cell?;
        Some((cell, t.sphere_path.curr_pos.frame.origin))
    });
    phys_ext::destroy_object(w, h);
    let (cell, origin) = placed?;
    // Entry discards a placement that ends in another landblock.
    if cell.landblock() != at.cell.landblock() {
        return None;
    }
    let mut out = *pos;
    out.set_landblock_id(LandblockId::new(cell.0));
    out.position_x = origin.x;
    out.position_y = origin.y;
    out.position_z = origin.z;
    Some(out)
}
