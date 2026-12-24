//! A creature keeps to the move it makes in a world that holds it to one
//! ([`TransitionRules::hold_to_move`], a server's), and passes the floor in this client's rules: a
//! landing on the floor and a steep wall at once throws it along its move, and a step turned down
//! such a wall is several times as long as the one it took. Fixture: one room with a floor and a
//! wall leaning back over it by ten degrees, as dungeon rock does.
//! Behaviour: none (the server's rule, V-creatures-stay-on-the-floor; the client never sets it)

use std::sync::Arc;

use dereth_physics::geom::bsp::{BspNode, BspNodeKind, BspTree};
use dereth_physics::geom::{Plane, Polygon, Sphere};
use dereth_physics::math::V3;
use dereth_physics::obj::WeenieRestrictions;
use dereth_physics::source::{CellPortal, EnvCellGeometry};
use dereth_physics::transition::TransitionRules;
use dereth_physics::{MoveOrTeleport, PhysHandle, PhysicsWorld, StaticLandSource};
use dereth_primitives::motion::MotionSource;
use dereth_primitives::{CellId, Frame, LocalTime, ObjectId, Position, Quat, Vec3};

use crate::common::physics_fixture::sphere_body;

const ROOM: CellId = CellId(0x5848_0171);
const HALF: f32 = 20.0;
/// How far the room reaches to either side.
const SIDE: f32 = 5.0;
/// The wall's lean: its normal's upright part, too steep to stand on and still ground to land on.
const LEAN: f32 = 0.172;

fn node(kind: BspNodeKind, children: Option<u32>, in_polys: Vec<u32>) -> BspNode {
    BspNode {
        sphere: Sphere::new(Vec3::ZERO, HALF * 4.0),
        splitting_plane: Plane {
            normal: Vec3::new(0.0, 0.0, 1.0),
            d: 1000.0,
        },
        pos_child: children,
        neg_child: children,
        kind,
        in_polys,
    }
}

fn leaf(in_polys: Vec<u32>) -> BspNode {
    let kind = BspNodeKind::Leaf {
        leaf_index: 0,
        solid: false,
    };
    node(kind, None, in_polys)
}

/// The room: its floor at z = 0, and a wall that meets it at y = 0 and leans away to the north.
fn room(hold_to_move: bool) -> PhysicsWorld {
    let run = 10.0 * LEAN / (1.0 - LEAN * LEAN).sqrt();
    let floor = Polygon::new(vec![
        Vec3::new(-SIDE, -HALF, 0.0),
        Vec3::new(SIDE, -HALF, 0.0),
        Vec3::new(SIDE, HALF, 0.0),
        Vec3::new(-SIDE, HALF, 0.0),
    ]);
    let wall = Polygon::new(vec![
        Vec3::new(-SIDE, 0.0, 0.0),
        Vec3::new(SIDE, 0.0, 0.0),
        Vec3::new(SIDE, run, 10.0),
        Vec3::new(-SIDE, run, 10.0),
    ]);
    assert!(
        (wall.plane.normal.z - LEAN).abs() < 1e-3,
        "{:?}",
        wall.plane
    );
    assert!(wall.plane.normal.y < 0.0, "{:?}", wall.plane);
    let mut land = StaticLandSource::linear();
    land.add_cell(EnvCellGeometry {
        id: ROOM,
        physics_bsp: Some(Arc::new(BspTree {
            nodes: vec![leaf(vec![0, 1])],
            polygons: vec![floor, wall].into(),
        })),
        cell_bsp: Some(Arc::new(BspTree {
            nodes: vec![node(BspNodeKind::Node, Some(1), vec![]), leaf(vec![])],
            polygons: vec![].into(),
        })),
        portals: vec![CellPortal {
            other_cell_id: 0xFFFF_FFFF,
            portal: Polygon::new(vec![
                Vec3::new(-HALF, -HALF, 0.0),
                Vec3::new(HALF, -HALF, 0.0),
                Vec3::new(HALF, -HALF, 2.0),
                Vec3::new(-HALF, -HALF, 2.0),
            ]),
            portal_side: true,
            other_portal_id: 0,
            exact_match: false,
        }],
        ..EnvCellGeometry::default()
    });
    let mut w = PhysicsWorld::new(Arc::new(land));
    w.set_transition_rules(TransitionRules {
        hold_to_move,
        ..TransitionRules::default()
    });
    w
}

fn at(y: f32, z: f32) -> Position {
    Position::new(ROOM, Frame::new(Vec3::new(0.0, y, z), Quat::IDENTITY))
}

/// A creature that runs, drawn `pull` meters south every sub-step while it sticks to a target.
#[derive(Debug)]
struct Runner {
    pull: f32,
}

impl MotionSource for Runner {
    fn adjust_position_offset(&mut self, offset: &mut Frame, _quantum: f64) {
        offset.origin.y -= self.pull;
    }
    fn advance(&mut self, _quantum: f64) -> Frame {
        Frame::default()
    }
    fn tick_movement(&mut self, _now: LocalTime) {}
    fn hit_ground(&mut self) {}
    fn leave_ground(&mut self) {}
    fn process_hooks(&mut self) {}
    fn has_collision_geometry(&self) -> bool {
        true
    }
    fn motion_max_speed(&self, _use_adjusted: bool) -> Option<f32> {
        Some(10.0)
    }
}

/// How far a creature in the air is moved that asks for 0.31 m, its feet a hair under the floor and
/// its side in the wall, and how high it ends.
fn landed(hold_to_move: bool, player: bool) -> (f32, f32) {
    let mut w = room(hold_to_move);
    let h = w.create(ObjectId(0x8000_3B32), sphere_body(1.44, 0.6, 2.9), true);
    assert!(w.enter_world(h, &at(-4.0, 0.01)), "the creature stands");
    let o = w.get_mut(h).expect("the creature");
    o.transient_state.set_contact(false);
    o.transient_state.set_on_walkable_bit(false);
    if player {
        o.weenie = Some(WeenieRestrictions {
            is_player: true,
            ..WeenieRestrictions::default()
        });
    }
    let from = at(-1.0314, -0.000_001);
    let mut to = at(-1.0515, -0.005_444_5);
    to.frame.origin.x = 0.306_36;
    let t = w.transition(h, &from, &to, false).expect("the move");
    let end = t.sphere_path.curr_pos.frame.origin;
    (end.sub(from.frame.origin).mag2().sqrt(), end.z)
}

#[test]
fn a_landing_on_a_floor_and_a_steep_wall_at_once_throws_no_creature_held_to_its_move() {
    let (thrown, z) = landed(false, false);
    assert!(
        thrown > 10.0 && z < -0.05,
        "this client's: {thrown} m to {z}"
    );
    let (moved, z) = landed(true, false);
    assert!(moved < 0.5 && z > -0.01, "{moved} m to {z}");
}

#[test]
fn a_player_lands_by_this_clients_rules_in_every_world() {
    assert_eq!(landed(true, true), landed(false, true));
    assert_eq!(landed(true, true), landed(false, false));
}

/// The creature's lowest height over two seconds after it leaps at the wall and `then` happens.
fn lowest(hold_to_move: bool, pull: f32, then: impl FnOnce(&mut PhysicsWorld, PhysHandle)) -> f32 {
    let mut w = room(hold_to_move);
    let viewer = w.create(ObjectId(0x5000_0001), sphere_body(0.5, 0.3, 1.0), true);
    assert!(w.enter_world(viewer, &at(-8.0, 0.01)), "the viewer stands");
    w.set_player(viewer);
    let h = w.create(ObjectId(0x8000_00F6), sphere_body(0.9, 0.6, 1.8), true);
    assert!(w.enter_world(h, &at(-2.0, 0.01)), "the creature stands");
    let o = w.get_mut(h).expect("the creature");
    o.set_motion(Box::new(Runner { pull: 0.0 }));
    let mut now = 1.0;
    // Leaping at the wall, and against it.
    let mut landed = false;
    w.get_mut(h)
        .expect("the creature")
        .set_velocity(Vec3::new(0.0, 5.7, 3.0), now);
    for _ in 0..30 {
        now += 1.0 / 30.0;
        w.use_time(LocalTime(now), false);
        let o = w.get(h).expect("the creature");
        if o.transient_state.in_contact() && !o.transient_state.on_walkable() {
            landed = true;
            break;
        }
    }
    assert!(landed, "the creature comes to rest against the wall");
    let o = w.get_mut(h).expect("the creature");
    o.set_motion(Box::new(Runner { pull }));
    then(&mut w, h);
    let mut lowest = f32::MAX;
    for _ in 0..60 {
        now += 1.0 / 30.0;
        w.use_time(LocalTime(now), false);
        lowest = lowest.min(w.get(h).expect("the creature").position.frame.origin.z);
    }
    lowest
}

#[test]
fn a_creature_held_to_its_move_and_walked_off_a_steep_wall_stays_on_the_floor() {
    let walked_back = |hold_to_move| {
        lowest(hold_to_move, 0.0, |w, h| {
            let corrected = w.move_or_teleport(h, &at(-3.0, 0.01), false, true);
            assert!(
                matches!(corrected, MoveOrTeleport::Interpolated { .. }),
                "{corrected:?}"
            );
        })
    };
    let z = walked_back(false);
    assert!(z < -5.0, "this client's: {z}");
    let z = walked_back(true);
    assert!(z > -0.1, "it went {z} m down through the floor");
}

#[test]
fn a_creature_held_to_its_move_and_drawn_off_a_steep_wall_stays_on_the_floor() {
    let z = lowest(false, 0.5, |_, _| {});
    assert!(z < -5.0, "this client's: {z}");
    let z = lowest(true, 0.5, |_, _| {});
    assert!(z > -0.1, "it went {z} m down through the floor");
}
