//! Where a staged battle is fought: two blocks of ranks facing each other across a gap, off to the
//! side whoever starts it is looking.

use dereth_primitives::num::math as m;
use empyrean_common::staged_battles::Preset;
use empyrean_entity::Position;

use super::{Draw, Side};
use crate::ai_players::walk;
use crate::entity::position_extensions;
use crate::World;

/// Meters from whoever starts it to the nearest file.
const CLEARANCE: f32 = 12.0;
/// How far a place may be drawn from its spot in the rank, in spacings.
const SCATTER: f32 = 0.3;
/// Tries at each place.
const TRIES: u32 = 6;

/// The ground a battle is on, in world meters.
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub center: [f32; 2],
    /// The way whoever starts it looks, along the ranks, and the way the monsters are from the
    /// center, both as headings.
    along: f32,
    across: f32,
    gap: f32,
    spacing: f32,
}

fn way(heading: f32) -> [f32; 2] {
    [m::sinf(heading), m::cosf(heading)]
}

/// How many stand in a rank of a side of `count`: twice as wide as deep.
fn files(count: usize) -> usize {
    (1..).find(|f| f * f >= count * 2).unwrap_or(1)
}

#[allow(clippy::cast_precision_loss)]
fn real(n: usize) -> f32 {
    n as f32
}

/// The heading `p` faces, in radians clockwise from north.
#[must_use]
pub fn heading(p: &Position) -> f32 {
    -2.0 * m::atan2f(p.rotation_z, p.rotation_w)
}

impl Field {
    /// The field for `preset` seen from `from`, or centered on it.
    #[must_use]
    pub fn new(preset: &Preset, from: &Position, centered: bool) -> Self {
        let along = heading(from);
        let (monsters, fighters) = preset.totals();
        let most = usize::try_from(monsters.max(fighters)).unwrap_or(1);
        let off = if centered {
            0.0
        } else {
            real(files(most)) * preset.spacing / 2.0 + CLEARANCE
        };
        let at = walk::global(from);
        let f = way(along);
        Self {
            center: [at[0] + f[0] * off, at[1] + f[1] * off],
            along,
            across: along + std::f32::consts::FRAC_PI_2,
            gap: preset.gap,
            spacing: preset.spacing,
        }
    }

    /// World meters of place `i` of `count` on `side`: its front rank first.
    #[must_use]
    pub fn spot(&self, side: Side, i: usize, count: usize) -> [f32; 2] {
        let files = files(count);
        let (rank, file) = (real(i / files), real(i % files));
        let sign = if side == Side::Monsters { 1.0 } else { -1.0 };
        let back = sign * (self.gap / 2.0 + rank * self.spacing);
        let over = (file - (real(files) - 1.0) / 2.0) * self.spacing;
        let (f, r) = (way(self.along), way(self.across));
        [
            self.center[0] + r[0] * back + f[0] * over,
            self.center[1] + r[1] * back + f[1] * over,
        ]
    }

    /// Open, walkable ground at place `i` of `count` on `side`, facing the other side.
    pub fn place(
        &self,
        w: &World,
        side: Side,
        i: usize,
        count: usize,
        draw: &mut Draw,
    ) -> Option<Position> {
        let spot = self.spot(side, i, count);
        let facing = self.across
            + if side == Side::Monsters {
                std::f32::consts::PI
            } else {
                0.0
            };
        (0..TRIES).find_map(|n| {
            #[allow(clippy::cast_precision_loss)]
            let reach = self.spacing * SCATTER * (1.0 + n as f32);
            let mut off = || (draw.unit() * 2.0 - 1.0) * reach;
            open(w, [spot[0] + off(), spot[1] + off()], facing)
        })
    }

    /// Whether there is ground to fight on: the center and each side's front hold someone.
    #[must_use]
    pub fn stands(&self, w: &World) -> bool {
        let front = [Side::Monsters, Side::Fighters].map(|s| self.spot(s, 0, 1));
        front
            .into_iter()
            .chain([self.center])
            .all(|at| open(w, at, 0.0).is_some())
    }
}

/// The position at world meters `at`, if someone can stand there.
fn open(w: &World, at: [f32; 2], facing: f32) -> Option<Position> {
    let inside = |v: f32| (1.0..254.0 * 192.0).contains(&v);
    if !inside(at[0]) || !inside(at[1]) {
        return None;
    }
    let p = walk::ground_at(w, at[0], at[1], facing);
    position_extensions::is_walkable(w, &p).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sides_face_each_other_across_the_gap_clear_of_whoever_starts_it() {
        let preset =
            empyrean_common::staged_battles::parse(empyrean_common::staged_battles::BUILTIN)
                .unwrap()
                .into_iter()
                .find(|p| p.name == "elementals")
                .unwrap();
        let mut from = Position::new();
        from.set_landblock_id(empyrean_entity::LandblockId::new(0x7F7F_0001));
        from.rotation_w = 1.0;
        let me = walk::global(&from);
        let field = Field::new(&preset, &from, false);
        let spots: Vec<_> = (0..60).map(|i| field.spot(Side::Monsters, i, 60)).collect();
        let others: Vec<_> = (0..30).map(|i| field.spot(Side::Fighters, i, 30)).collect();
        let apart = |a: &[f32; 2], b: &[f32; 2]| m::hypotf(a[0] - b[0], a[1] - b[1]);
        for s in &spots {
            assert!(others.iter().all(|o| apart(s, o) >= preset.gap - 0.01));
            assert_eq!(spots.iter().filter(|o| apart(s, o) < 2.9).count(), 1);
        }
        for s in spots.iter().chain(&others) {
            assert!(apart(s, &[me[0], me[1]]) >= CLEARANCE - 0.01);
        }
    }
}
