//! Divergence: V-creatures-stay-on-the-floor
//! A creature in the air that lands on a floor and a steep wall at once stays by the wall, on the
//! floor; by ACE's rules, which a player's body keeps, it is thrown out of the room.
//! Fixture: one synthetic room, a floor and a wall leaning back over it by ten degrees.

use std::sync::Arc;
use std::time::Duration;

use dereth_physics::geom::bsp::{BspNode, BspNodeKind, BspTree};
use dereth_physics::geom::{Plane, Polygon, Sphere};
use dereth_physics::obj::WeenieRestrictions;
use dereth_physics::source::{CellPortal, EnvCellGeometry, StaticLandSource};
use dereth_physics::SetupGeometry;
use dereth_primitives::{CellId, Frame, ObjectId, Position, Quat, Vec3};
use empyrean_common::clock::ClockSnapshot;
use empyrean_common::dotnet::datetime::DotNetDateTime;
use empyrean_dat::FakeDats;
use empyrean_testkit::land;
use empyrean_world::physics::phys_ext;
use empyrean_world::World;

const ROOM: CellId = CellId(0x5848_0171);
/// The upright part of the wall's normal: too steep to stand on, and still ground to land on.
const LEAN: f32 = 0.172;

fn room() -> StaticLandSource {
    let run = 10.0 * LEAN / (1.0 - LEAN * LEAN).sqrt();
    let quad = |corners: [(f32, f32, f32); 4]| {
        Polygon::new(corners.map(|(x, y, z)| Vec3::new(x, y, z)).to_vec())
    };
    let node = |kind, children, in_polys| BspNode {
        sphere: Sphere::new(Vec3::ZERO, 80.0),
        splitting_plane: Plane {
            normal: Vec3::new(0.0, 0.0, 1.0),
            d: 1000.0,
        },
        pos_child: children,
        neg_child: children,
        kind,
        in_polys,
    };
    let leaf = |in_polys| {
        let kind = BspNodeKind::Leaf {
            leaf_index: 0,
            solid: false,
        };
        node(kind, None, in_polys)
    };
    let floor = quad([
        (-5.0, -20.0, 0.0),
        (5.0, -20.0, 0.0),
        (5.0, 20.0, 0.0),
        (-5.0, 20.0, 0.0),
    ]);
    let wall = quad([
        (-5.0, 0.0, 0.0),
        (5.0, 0.0, 0.0),
        (5.0, run, 10.0),
        (-5.0, run, 10.0),
    ]);
    let doorway = quad([
        (-5.0, -20.0, 0.0),
        (5.0, -20.0, 0.0),
        (5.0, -20.0, 2.0),
        (-5.0, -20.0, 2.0),
    ]);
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
            portal: doorway,
            portal_side: true,
            other_portal_id: 0,
            exact_match: false,
        }],
        ..EnvCellGeometry::default()
    });
    land
}

fn at(x: f32, y: f32, z: f32) -> Position {
    Position::new(ROOM, Frame::new(Vec3::new(x, y, z), Quat::IDENTITY))
}

/// Where a body comes down that asks for 0.31 m along the wall, its feet a hair under the floor
/// and its side in the wall.
fn landed(player: bool) -> Vec3 {
    let now = ClockSnapshot {
        portal_year_ticks: 0.0,
        unix_time: 0.0,
        utc: DotNetDateTime::new(2026, 1, 1),
        monotonic: Duration::ZERO,
    };
    let dats = empyrean_testkit::dats::with_stat_tables(FakeDats::new())
        .build()
        .expect("fake dats");
    let mut w = World::new(now, dats);
    phys_ext::use_land_source(&mut w, Arc::new(room()));
    let sphere = Sphere::new(Vec3::new(0.0, 0.0, 1.44), 1.44);
    let geometry = SetupGeometry {
        spheres: vec![sphere],
        sorting_sphere: sphere,
        radius: 1.44,
        height: 2.9,
        step_up_height: 0.6,
        step_down_height: 0.6,
        ..land::test_setup_geometry()
    };
    let h = w
        .physics
        .create(ObjectId(0x8000_3B32), Arc::new(geometry), true);
    assert!(w.physics.enter_world(h, &at(0.0, -4.0, 0.01)));
    let record = WeenieRestrictions {
        is_creature: true,
        is_player: player,
        ..WeenieRestrictions::default()
    };
    w.physics.set_weenie_restrictions(h, Some(record));
    let body = w.physics.get_mut(h).expect("the body");
    body.transient_state.set_contact(false);
    body.transient_state.set_on_walkable_bit(false);
    let from = at(0.0, -1.0314, -0.000_001);
    let to = at(0.306_36, -1.0515, -0.005_444_5);
    let swept = phys_ext::transition(&mut w, h, &from, &to, false).expect("the move");
    swept.sphere_path.curr_pos.frame.origin
}

#[test]
fn a_creature_landing_on_a_floor_and_a_steep_wall_at_once_stays_on_the_floor() {
    let end = landed(false);
    assert!(end.x.abs() < 0.5 && end.z > -0.01, "{end:?}");
}

#[test]
fn a_player_landing_on_a_floor_and_a_steep_wall_at_once_moves_by_aces_rules() {
    let end = landed(true);
    assert!(end.x > 10.0 && end.z < -0.05, "{end:?}");
}
