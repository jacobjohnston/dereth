//! Divergence: V-faux-player-battles
//! Staged battles: many monsters against creature fighters and faux players. Not ACE.

#[cfg(feature = "real-content")]
mod real {
    use std::collections::{BTreeMap, BTreeSet};

    use dereth_protocol::objects::ItemDeleteObject;
    use empyrean_common::staged_battles::{named, parse, Preset, BUILTIN};
    use empyrean_entity::Vector2;
    use empyrean_world::entity::position_extensions;
    use empyrean_world::staged_battles::{self as battles, Side};
    use empyrean_world::world_objects::{player_location, player_tracking};
    use empyrean_world::World;

    use crate::support::real_content_bot::real::*;

    /// A real player on the open ground outside Holtburg.
    fn outside_holtburg() -> Loop {
        let mut l = create_character(&[44, 6, 21, 22, 24]);
        l.enter_world();
        let mut spot = Position::from_map_coordinates(Vector2::new(33.31, 42.28));
        position_extensions::adjust_map_coords(&mut l.ts.world, &mut spot).expect("a spot");
        player_location::teleport(&mut l.ts.world, l.g, &spot, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(1.0);
        assert!(!l.location().indoors());
        // The first faux player waits for a thread the virtual clock does not.
        let maker = battles::fighters::maker().expect("the command crate sets it");
        while !(maker.ready)(&mut l.ts.world) {
            std::thread::yield_now();
        }
        l
    }

    fn preset(text: &str) -> Preset {
        parse(&format!("[[battle]]\nname = \"test\"\n{text}"))
            .expect("the preset reads")
            .remove(0)
    }

    /// Everything a battle could leave behind: the databases' rows and what the world holds.
    #[derive(Debug, PartialEq)]
    struct Traces {
        rows: i64,
        characters: usize,
        online: usize,
        offline: usize,
        names: usize,
        accounts: usize,
        sessions: usize,
        /// Spells and missiles in the air.
        shots: usize,
        strangers: BTreeMap<u32, usize>,
    }

    /// What there is now. Of the objects in the world, only classes a battle brings are counted.
    fn traces(l: &mut Loop) -> Traces {
        l.admin_command("@save-world");
        l.advance(1.0);
        let w = &l.ts.world;
        let (mut shots, mut strangers) = (0, BTreeMap::new());
        for id in empyrean_world::managers::landblock_manager::get_loaded_landblocks(w) {
            let Some(lb) = w.landblock_manager.landblocks.get(id) else {
                continue;
            };
            for g in lb.get_all_world_objects_for_diagnostics() {
                let Some(o) = w.objects.get(g) else { continue };
                shots += usize::from(o.projectile.is_some());
                let class = o.biota.weenie_class_id;
                if o.is_corpse() || o.is_player() || [7093, 38847, 38844, 14875].contains(&class) {
                    *strangers.entry(class).or_insert(0) += 1;
                }
            }
        }
        let mut db = w.shard.base_database();
        let pm = &w.player_manager;
        Traces {
            rows: db.count_biotas().expect("a count"),
            characters: db.get_all_player_biotas_in_parallel().len(),
            online: pm.online_players.len(),
            offline: pm.offline_players.len(),
            names: pm.player_names.len(),
            accounts: pm.player_accounts.values().map(|a| a.len()).sum(),
            sessions: w.sessions.iter().count(),
            shots,
            strangers,
        }
    }

    fn all_stand(w: &World) -> bool {
        let ((m, f), (all_m, all_f)) = battles::standing(w);
        battles::busy(w) && (m, f) == (all_m, all_f) && all_f > 0
    }

    fn cleared(l: &mut Loop) {
        assert!(
            l.ts.run_until(10.0, |ts| !battles::busy(&ts.world)),
            "the field is cleared: {:?}",
            battles::status(&l.ts.world)
        );
        // What was in the air, and any death under way, has had its time.
        l.advance(8.0);
    }

    /// What the client was shown since `mark` and never told is gone, that the world has no more.
    fn still_shown(l: &Loop, mark: usize) -> BTreeMap<u32, (u16, String)> {
        // In the order it was told: one shown again after it went counts as shown.
        let mut left = BTreeMap::new();
        for raw in &l.ts.received_raw(l.id)[mark..] {
            let one = std::slice::from_ref(raw);
            for c in decode::all_of::<ItemCreateObject>(one) {
                let instance = c.0.physicsdesc.timestamps.instance;
                left.insert(c.0.id.0, (instance, c.0.wdesc.name));
            }
            for d in decode::all_of::<ItemDeleteObject>(one) {
                // A client passes over one that names another instance than it was shown.
                if left
                    .get(&d.id.0)
                    .is_some_and(|l| l.0 == d.instance_sequence)
                {
                    left.remove(&d.id.0);
                }
            }
        }
        left.retain(|g, _| !l.ts.world.objects.contains(ObjectGuid::new(*g)));
        left
    }

    const CREATURES: &str = "seed = 4\nrefill_seconds = 1.0\ngap = 14.0
        [[battle.monsters]]\nclass = 7093\ncount = 5
        [[battle.creatures]]\nclass = 38847\ncount = 3
        [[battle.creatures]]\nclass = 38844\ncount = 2";

    #[test]
    fn monsters_and_creatures_fight_are_topped_up_and_leave_nothing() {
        let mut l = outside_holtburg();
        let me = l.g;
        battles::set_safe(&mut l.ts.world, me, true);
        let before = traces(&mut l);
        let start = battles::begin(&mut l.ts.world, preset(CREATURES), Some(me), None);
        println!("{}", start.expect("it starts"));
        assert!(
            l.ts.run_until(10.0, |ts| all_stand(&ts.world)),
            "everyone comes: {:?}",
            battles::status(&l.ts.world)
        );
        let first: BTreeSet<ObjectGuid> = battles::members(&l.ts.world, Side::Monsters)
            .into_iter()
            .collect();
        assert!(
            l.ts.run_until(180.0, |ts| {
                battles::tally(&ts.world).is_some_and(|t| t.fallen.0 >= 2)
            }),
            "monsters fall: {:?}",
            battles::status(&l.ts.world)
        );
        assert!(
            l.ts.run_until(20.0, |ts| {
                battles::members(&ts.world, Side::Monsters)
                    .iter()
                    .any(|g| !first.contains(g))
                    && battles::standing(&ts.world).0 .0 >= 4
            }),
            "others take their places: {:?}",
            battles::status(&l.ts.world)
        );
        // A save with the battle on writes none of it either.
        let on = traces(&mut l);
        assert_eq!((on.rows, on.characters), (before.rows, before.characters));
        println!("{:#?}", battles::status(&l.ts.world));
        l.admin_command("@battle stop");
        cleared(&mut l);
        assert_eq!(traces(&mut l), before);
    }

    const PLAYERS: &str = "seed = 9\nrefill_seconds = 1.0\ngap = 16.0
        [[battle.monsters]]\nclass = 14875\ncount = 6
        [[battle.players]]\nkinds = [\"war-mage\", \"void-mage\"]\nlevel = 200\ncount = 4\noutfits = 1
        [[battle.players]]\nkinds = [\"archer\", \"sword-and-board\"]\nlevel = 200\ncount = 2\noutfits = 1";

    #[test]
    fn faux_players_cast_every_shape_and_leave_nothing() {
        let mut l = outside_holtburg();
        let me = l.g;
        battles::set_safe(&mut l.ts.world, me, true);
        let before = traces(&mut l);
        battles::begin(&mut l.ts.world, preset(PLAYERS), Some(me), None).expect("it starts");
        assert!(
            l.ts.run_until(20.0, |ts| all_stand(&ts.world)),
            "everyone comes: {:?}",
            battles::status(&l.ts.world)
        );
        let w = &l.ts.world;
        assert_eq!(empyrean_world::ai_players::real_online_count(w), 1);
        for g in battles::members(w, Side::Fighters) {
            assert!(empyrean_world::ai_players::is_ai_player(w, g.full()));
        }
        let shapes = [
            "bolts", "arcs", "streaks", "volleys", "blasts", "walls", "strikes", "rings", "buffs",
            "debuffs", "heals",
        ];
        let every = |w: &World| {
            battles::tally(w).is_some_and(|t| {
                shapes.iter().all(|s| t.casts.contains_key(s)) && t.spells.len() >= 40
            })
        };
        assert!(
            l.ts.run_until(240.0, |ts| every(&ts.world)),
            "every shape is cast: {:#?}",
            battles::status(&l.ts.world)
        );
        println!("{:#?}", battles::status(&l.ts.world));
        assert!(battles::tally(&l.ts.world).unwrap().strikes > 0);
        let on = traces(&mut l);
        assert_eq!((on.rows, on.characters), (before.rows, before.characters));
        l.admin_command("@battle stop");
        cleared(&mut l);
        assert_eq!(traces(&mut l), before);
    }

    #[test]
    fn a_fallen_faux_player_goes_and_another_comes_or_not_as_the_preset_says() {
        for replaced in [true, false] {
            let mut l = outside_holtburg();
            let me = l.g;
            battles::set_safe(&mut l.ts.world, me, true);
            let before = traces(&mut l);
            let text = format!("replace_fighters = {replaced}\n{PLAYERS}");
            battles::begin(&mut l.ts.world, preset(&text), Some(me), None).expect("it starts");
            assert!(l.ts.run_until(20.0, |ts| all_stand(&ts.world)));
            l.advance(3.0);
            let one = battles::members(&l.ts.world, Side::Fighters)[0];
            empyrean_world::world_objects::creature_death::smite(&mut l.ts.world, one, me, false);
            assert!(
                l.ts.run_until(20.0, |ts| ts.world.objects.get(one).is_none()),
                "the fallen one goes"
            );
            l.advance(4.0);
            assert_eq!(battles::standing(&l.ts.world).1, (6, 6), "of six");
            let up = battles::members(&l.ts.world, Side::Fighters).len();
            assert!(if replaced { up >= 5 } else { up <= 5 }, "{replaced}: {up}");
            l.admin_command("@battle stop");
            cleared(&mut l);
            assert_eq!(traces(&mut l), before);
        }
    }

    #[test]
    fn a_safe_player_is_never_targeted_and_nothing_about_them_changes() {
        let mut l = outside_holtburg();
        let me = l.g;
        let at = l.location();
        let monsters = "minutes = 0\nsafe = true
            [[battle.monsters]]\nclass = 7093\ncount = 4
            [[battle.creatures]]\nclass = 38847\ncount = 1";
        // Centered on the player, in the middle of it.
        battles::begin(&mut l.ts.world, preset(monsters), Some(me), Some(at)).expect("it starts");
        assert!(battles::is_safe(&l.ts.world, me));
        let full = l.health(me);
        for _ in 0..40 {
            l.advance(1.0);
            assert_eq!(l.health(me), full);
            for g in battles::members(&l.ts.world, Side::Monsters) {
                assert_ne!(monster_combat::attack_target(&l.ts.world, g), Some(me));
            }
        }
        // Not safe, they come for the player.
        battles::set_safe(&mut l.ts.world, me, false);
        assert!(
            l.ts.run_until(60.0, |ts| {
                battles::members(&ts.world, Side::Monsters)
                    .iter()
                    .any(|g| monster_combat::attack_target(&ts.world, *g) == Some(me))
            }),
            "a monster turns on the player"
        );
    }

    /// Divergence: V-faux-player-battles
    #[test]
    fn a_client_is_told_of_what_ended_too_far_off_to_reach_it() {
        let mut l = outside_holtburg();
        let me = l.g;
        // Three landblocks off, past the ones a delete reaches.
        let mut at = Position::from_map_coordinates(Vector2::new(33.31, 44.7));
        position_extensions::adjust_map_coords(&mut l.ts.world, &mut at).expect("a spot");
        let mark = l.mark();
        battles::begin(&mut l.ts.world, preset(CREATURES), Some(me), Some(at)).expect("it starts");
        assert!(l.ts.run_until(20.0, |ts| all_stand(&ts.world)));
        let far = battles::members(&l.ts.world, Side::Monsters);
        for g in &far {
            player_tracking::add_tracked_object(&mut l.ts.world, me, *g);
        }
        l.advance(0.5);
        let shown = l.since::<ItemCreateObject>(mark);
        assert!(shown
            .iter()
            .any(|c| far.contains(&ObjectGuid::new(c.0.id.0))));
        l.admin_command("@battle stop");
        cleared(&mut l);
        let left = still_shown(&l, mark);
        assert!(left.is_empty(), "{} left: {left:?}", left.len());
    }

    /// Divergence: V-faux-player-battles
    #[test]
    fn a_client_is_told_everything_in_a_battle_is_gone() {
        let mut l = outside_holtburg();
        let me = l.g;
        battles::set_safe(&mut l.ts.world, me, true);
        let mark = l.mark();
        let text = format!(
            "{PLAYERS}
            [[battle.creatures]]\nclass = 38844\ncount = 6
            [[battle.creatures]]\nclass = 38841\ncount = 4"
        );
        let mut p = preset(&text);
        p.monsters[0].count = 20;
        battles::begin(&mut l.ts.world, p, Some(me), None).expect("it starts");
        assert!(l.ts.run_until(20.0, |ts| all_stand(&ts.world)));
        l.advance(20.0);
        l.admin_command("@battle stop");
        cleared(&mut l);
        let left = still_shown(&l, mark);
        assert!(left.is_empty(), "{} left: {left:?}", left.len());
    }

    #[test]
    fn a_shutdown_with_a_battle_on_leaves_nothing() {
        let mut l = outside_holtburg();
        let me = l.g;
        battles::set_safe(&mut l.ts.world, me, true);
        let before = traces(&mut l);
        battles::begin(&mut l.ts.world, preset(PLAYERS), Some(me), None).expect("it starts");
        assert!(l.ts.run_until(20.0, |ts| all_stand(&ts.world)));
        l.advance(5.0);
        battles::shut_down(&mut l.ts.world);
        assert!(!battles::busy(&l.ts.world));
        l.advance(8.0);
        assert_eq!(traces(&mut l), before);
    }

    #[test]
    fn a_battle_is_refused_indoors_twice_over_and_by_an_unknown_name() {
        let mut l = create_character(&[44, 6, 21, 22, 24]);
        l.enter_world();
        let me = Some(l.g);
        let refused = |l: &mut Loop, name: &str| {
            battles::start(&mut l.ts.world, name, me, None, None).expect_err("refused")
        };
        assert!(refused(&mut l, "skirmish").contains("outdoors"));
        assert!(refused(&mut l, "tea-party").contains("There is no battle called"));
        let w = &mut l.ts.world;
        assert!(battles::start(w, "skirmish", None, None, None)
            .expect_err("nowhere")
            .contains("needs a place"));
        assert!(!battles::busy(w));
        let mut l = outside_holtburg();
        let lines = battles::preview(&mut l.ts.world, "elementals", me, None).expect("a preview");
        assert!(lines[1].starts_with("60 monsters"), "{lines:?}");
        assert!(!battles::busy(&l.ts.world), "a preview makes nothing");
        battles::start(&mut l.ts.world, "skirmish", Some(l.g), None, Some(1)).expect("it starts");
        assert!(refused(&mut l, "skirmish").contains("on already"));
        l.advance(62.0);
        cleared(&mut l);
    }

    #[test]
    fn every_built_in_battle_can_be_fought_on_the_end_of_retail_world() {
        let mut l = outside_holtburg();
        let me = Some(l.g);
        let all = parse(BUILTIN).unwrap();
        assert!(named(&all, "siege").is_some());
        for p in &all {
            battles::preview(&mut l.ts.world, &p.name, me, None).expect("it can be fought");
        }
    }
}
