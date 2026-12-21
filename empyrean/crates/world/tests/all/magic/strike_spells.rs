//! Divergence: V-strike-pieces-skip-sight-test, V-untargeted-strikes-fall
//! The falling-strike war spells: made over their target and sent down at it.
//! Fixture: retail dats and world.pack in the real-content tier.

#[cfg(feature = "real-content")]
mod real_content {
    use crate::support::creature_world::real_content::*;
    use empyrean_world::entity::spell::Spell;
    use empyrean_world::world_objects::monster_combat;
    use empyrean_world::world_objects::world_object_magic as magic;

    const STONE_FISTS: u32 = 1838;
    const DEMON_FISTS: u32 = 2045;
    const FIRESTORM: u32 = 1834;
    const METEOR_STRIKE: u32 = 4246;
    const DRUDGE_SKULKER: u32 = 7;
    const MOB: u32 = 0x8000_0F00;

    /// A new `wcid` standing on the ground at `(x, y)` of `HOME`.
    fn place(h: &mut H, wcid: u32, guid: u32, x: f32, y: f32) -> ObjectGuid {
        let g = ObjectGuid::new(guid);
        let mut o = CtorEnv::with_world(&h.w, |env| {
            factory::create_new_world_object_by_wcid(env, wcid, g)
        })
        .expect("weenie exists");
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        // a cell index from a position on the block
        let cell = u32::from(HOME) << 16 | (((x / 24.0) as u32) * 8 + (y / 24.0) as u32 + 1);
        let z = ground(h, x, y);
        o.set_location(Some(Position::from_components(
            cell,
            x,
            y,
            z + 0.005,
            0.0,
            0.0,
            0.0,
            1.0,
            false,
        )));
        h.w.objects.insert(o).expect("fresh guid");
        creature::post_insert(&mut h.w, g);
        assert!(
            lm::add_object(&mut h.w, g, false),
            "placed on the landblock"
        );
        g
    }

    fn ground(h: &H, x: f32, y: f32) -> f32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        // a cell index from a position on the block
        let cell = u32::from(HOME) << 16 | (((x / 24.0) as u32) * 8 + (y / 24.0) as u32 + 1);
        empyrean_world::entity::position_extensions::get_terrain_z(
            &h.w,
            &Position::from_components(cell, x, y, 0.0, 0.0, 0.0, 0.0, 1.0, false),
        )
    }

    /// The player at 96, 96 facing north, and a drudge 20 m north of it.
    fn scene() -> (H, ObjectGuid, ObjectGuid) {
        let mut h = world();
        let me = player(&mut h, 96.0, 96.0);
        let mob = place(&mut h, DRUDGE_SKULKER, MOB, 96.0, 116.0);
        (h, me, mob)
    }

    fn cast(h: &mut H, caster: ObjectGuid, id: u32, target: Option<ObjectGuid>) -> Vec<ObjectGuid> {
        let spell = Spell::new(&h.w, id, true);
        magic::create_spell_projectiles(&mut h.w, caster, &spell, target, None, false, false, 0)
    }

    /// Runs the world for `frames` thirtieths of a second.
    fn run(h: &mut H, frames: u32) {
        for _ in 0..frames {
            h.advance(1.0 / 30.0);
            h.tick();
        }
    }

    fn at(h: &H, g: ObjectGuid) -> (f32, f32, f32) {
        let l = h.o(g).location().expect("a location");
        (l.position_x, l.position_y, l.position_z)
    }

    fn velocity(h: &H, g: ObjectGuid) -> empyrean_common::dotnet::Vector3 {
        phys_ext::velocity(&h.w, h.o(g).phys.expect("a body"))
    }

    fn impacted(h: &H, g: ObjectGuid) -> bool {
        h.w.objects
            .get(g)
            .is_none_or(|_| body_has(h, g, PhysicsState::NoDraw))
    }

    /// Stone Fists and Demon Fists make every piece in flight, and each comes down. Their pieces
    /// are 9.4 m spheres (a 0.5 m sphere at scale 18.8), and the caster's line-of-sight sweep
    /// from a piece not straight overhead struck the ground first, so all but one burst as made.
    #[test]
    fn stone_fists_and_demon_fists_make_every_piece_and_bring_it_down() {
        for (id, pieces) in [(STONE_FISTS, 9), (DEMON_FISTS, 18)] {
            let (mut h, me, mob) = scene();
            let sps = cast(&mut h, me, id, Some(mob));
            assert_eq!(sps.len(), pieces, "spell {id}: every piece is in flight");
            let made: Vec<_> = sps.iter().map(|&g| at(&h, g)).collect();
            for &g in &sps {
                assert!(!impacted(&h, g), "spell {id}: {g} is in flight");
                assert!(velocity(&h, g).z < -10.0, "spell {id}: {g} falls");
            }
            run(&mut h, 120);
            let mut on_ground = 0;
            for (&g, m) in sps.iter().zip(&made) {
                assert!(impacted(&h, g), "spell {id}: {g} has landed");
                let now = at(&h, g);
                assert!(
                    now.2 < m.2 - 1.0,
                    "spell {id}: {g} came down from {m:?} to {now:?}"
                );
                // a 9.4 m sphere stops one radius over the ground, or higher on what it meets
                if now.2 - ground(&h, now.0, now.1) < 10.5 {
                    on_ground += 1;
                }
            }
            assert!(
                on_ground * 3 >= pieces,
                "spell {id}: {on_ground} of {pieces} reach the ground"
            );
        }
    }

    /// MeteorStrike's spell has no target type, so a cast names no target: its nine pieces fall
    /// on the ground ten metres in front of the caster rather than flying level from 15 m up.
    #[test]
    fn an_untargeted_meteorstrike_falls_on_the_ground_ahead_of_the_caster() {
        let (mut h, me, _) = scene();
        let sps = cast(&mut h, me, METEOR_STRIKE, None);
        assert_eq!(sps.len(), 9);
        for &g in &sps {
            let v = velocity(&h, g);
            assert!(v.z < -10.0, "{g} falls: {v:?}");
            assert!(h.o(g).projectile.unwrap().target.is_none());
        }
        run(&mut h, 90);
        for &g in &sps {
            assert!(impacted(&h, g), "{g} has landed");
            let (x, y, z) = at(&h, g);
            let off = ((x - 96.0).powi(2) + (y - 106.0).powi(2)).sqrt();
            assert!(off < 8.0, "{g} lands near the ground ahead: {x}, {y}");
            assert!(z - ground(&h, x, y) < 2.0, "{g} lands on the ground: {z}");
        }
    }

    /// Firestorm cast with no target falls on the caster's selected creature.
    #[test]
    fn an_untargeted_firestorm_falls_on_the_casters_selection() {
        let (mut h, me, mob) = scene();
        h.w.objects
            .get_mut(me)
            .unwrap()
            .set_health_query_target(Some(mob.full()));
        let sps = cast(&mut h, me, FIRESTORM, None);
        assert_eq!(sps.len(), 9);
        assert_eq!(h.o(sps[0]).projectile.unwrap().target, Some(mob));
        for &g in &sps {
            let (x, y, _) = at(&h, g);
            assert!(
                (x - 96.0).abs() < 4.0 && (100.0..116.0).contains(&y),
                "{g} over the drudge: {x}, {y}"
            );
            assert!(velocity(&h, g).z < -10.0, "{g} falls");
        }
    }

    /// A monster's Firestorm with no target named falls on its attack target.
    #[test]
    fn a_monsters_untargeted_firestorm_falls_on_its_attack_target() {
        let (mut h, me, mob) = scene();
        monster_combat::set_attack_target(&mut h.w, mob, Some(me));
        let sps = cast(&mut h, mob, FIRESTORM, None);
        assert_eq!(sps.len(), 9);
        assert_eq!(h.o(sps[0]).projectile.unwrap().target, Some(me));
        for &g in &sps {
            let (x, y, _) = at(&h, g);
            assert!(
                (x - 96.0).abs() < 4.0 && (96.0..112.0).contains(&y),
                "{g} over the player: {x}, {y}"
            );
            assert!(velocity(&h, g).z < -10.0, "{g} falls");
        }
    }
}
