//! Divergence: V-idle-world, the world updates less often while no one is on.
//! A client connecting, before it picks a character, brings back 60 updates a second, and a
//! server starting with no one on begins at once a second.
//! Fixture: a virtual-time TestServer on synthetic dats.

use empyrean_testkit::TestServer;
use empyrean_world::managers::world_manager;

#[test]
fn a_client_connecting_brings_back_sixty_updates_a_second() {
    let mut ts = TestServer::new();
    ts.advance(301.0);
    assert_eq!(
        ts.world.world_manager.game_world_rate, 1,
        "empty for 5 minutes"
    );
    assert!(!world_manager::anyone_on(&ts.world));

    let _client = ts.connect("acct", "pw");
    assert!(world_manager::anyone_on(&ts.world), "at character select");
    ts.step();
    assert_eq!(ts.world.world_manager.game_world_rate, 60);
    assert_eq!(ts.world.world_manager.empty_since, None);
}

#[test]
fn a_server_starting_with_no_one_on_begins_at_once_a_second() {
    let mut ts = TestServer::new();
    world_manager::start_idle(&mut ts.world);
    ts.step();
    assert_eq!(ts.world.world_manager.game_world_rate, 1);

    let _client = ts.connect("acct", "pw");
    ts.step();
    assert_eq!(
        ts.world.world_manager.game_world_rate, 60,
        "the first client brings back 60"
    );
}
