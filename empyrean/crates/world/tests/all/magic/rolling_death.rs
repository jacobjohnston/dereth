//! Divergence: V-player-rolling-death
//! Rolling Death cast by a player: the ball is made on the floor ahead and rolls level, as a
//! trap's does; a trap's cast keeps ACE's rules.
//! Fixture: retail dats and world.pack in the real-content tier.

#[cfg(feature = "real-content")]
mod real_content {
    use crate::support::creature_world::real_content::*;
    use empyrean_world::entity::position_extensions::get_terrain_z;
    use empyrean_world::entity::spell::Spell;
    use empyrean_world::world_objects::spell_projectile;
    use empyrean_world::world_objects::world_object_magic as magic;

    const FLAME_ROLLING_DEATH: u32 = 2792;
    const COW: u32 = 14;
    const ROLLING_BALL_TRAP: u32 = 21745;
    const HOLTBURG: u16 = 0xA9B4;
    /// The ball's sphere: 0.8 m at its scale of 2.25.
    const RADIUS: f32 = 1.8;

    fn cell_of(lb: u16, x: f32, y: f32) -> u32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        // a cell index from a position on the block
        let cell = u32::from(lb) << 16 | (((x / 24.0) as u32) * 8 + (y / 24.0) as u32 + 1);
        cell
    }

    fn land(h: &H, lb: u16, x: f32, y: f32) -> f32 {
        get_terrain_z(
            &h.w,
            &Position::from_components(cell_of(lb, x, y), x, y, 0.0, 0.0, 0.0, 0.0, 1.0, false),
        )
    }

    /// A new `wcid` standing at `(x, y, z)` of `lb`, on the land when `z` is `None`.
    fn place(
        h: &mut H,
        wcid: u32,
        guid: u32,
        lb: u16,
        x: f32,
        y: f32,
        z: Option<f32>,
    ) -> ObjectGuid {
        let g = ObjectGuid::new(guid);
        let mut o = CtorEnv::with_world(&h.w, |env| {
            factory::create_new_world_object_by_wcid(env, wcid, g)
        })
        .expect("weenie exists");
        let z = z.unwrap_or_else(|| land(h, lb, x, y) + 0.005);
        o.set_location(Some(Position::from_components(
            cell_of(lb, x, y),
            x,
            y,
            z,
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

    /// The spell projectiles in the world (dynamic guids).
    fn projectiles(h: &H) -> Vec<ObjectGuid> {
        (0x8000_0000..0x8001_0000)
            .map(ObjectGuid::new)
            .filter(|&g| h.w.objects.get(g).is_some_and(|o| o.is_spell_projectile()))
            .collect()
    }

    /// Casts and returns the ball, whether or not it is still in flight.
    fn cast(h: &mut H, caster: ObjectGuid, target: Option<ObjectGuid>) -> (ObjectGuid, bool) {
        let spell = Spell::new(&h.w, FLAME_ROLLING_DEATH, true);
        let before = projectiles(h);
        let sps = magic::create_spell_projectiles(
            &mut h.w, caster, &spell, target, None, false, false, 0,
        );
        let made: Vec<_> = projectiles(h)
            .into_iter()
            .filter(|g| !before.contains(g))
            .collect();
        assert_eq!(made.len(), 1, "one ball is made");
        (made[0], sps == made)
    }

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

    fn burst(h: &H, g: ObjectGuid) -> bool {
        h.w.objects
            .get(g)
            .is_none_or(|_| body_has(h, g, PhysicsState::NoDraw))
    }

    /// From a roof in Holtburg (the developer's report spot, 10 m over the street) at a cow
    /// below: the ball is made on the roof and rolls level toward the cow at its 2 m/s. ACE
    /// buried half of it in the roof, and the sweep to the caster's eye burst it as it was made.
    #[test]
    fn a_players_rolling_death_from_a_roof_rolls_toward_its_target() {
        let mut h = world();
        let feet = 76.381_82;
        let me = player_at(
            &mut h,
            Position::from_components(
                cell_of(HOLTBURG, 79.718_28, 140.777_5),
                79.718_28,
                140.777_5,
                feet,
                0.0,
                0.0,
                0.502_441,
                -0.864_612,
                false,
            ),
        );
        let cow = place(
            &mut h,
            COW,
            0x8000_0F01,
            HOLTBURG,
            111.359_79,
            157.566_5,
            Some(66.0057),
        );
        let (ball, flying) = cast(&mut h, me, Some(cow));
        assert!(flying && !burst(&h, ball), "the ball is in flight");
        let (x, y, z) = at(&h, ball);
        assert!(
            (z - (feet + RADIUS + 0.05)).abs() < 0.01,
            "made on the roof: {z}"
        );
        let v = velocity(&h, ball);
        assert!(v.z.abs() < 1e-4, "level: {v:?}");
        assert!((v.length() - 2.0).abs() < 0.01, "at its speed: {v:?}");
        let (to_x, to_y) = (111.359_79 - 79.718_28, 157.566_5 - 140.777_5);
        let along = (v.x * to_x + v.y * to_y) / (v.length() * (to_x * to_x + to_y * to_y).sqrt());
        assert!(along > 0.999, "toward the cow: {v:?}");
        run(&mut h, 30);
        assert!(!burst(&h, ball), "still rolling after a second");
        let (x2, y2, z2) = at(&h, ball);
        assert!(
            (((x2 - x) * (x2 - x) + (y2 - y) * (y2 - y)).sqrt() - 2.0).abs() < 0.1,
            "rolled 2 m"
        );
        assert!((z2 - z).abs() < 1e-3, "and stayed level");
    }

    /// On open land with no target: the ball is made resting on the land ahead, clear of its
    /// slope, and rolls level along the caster's facing (north) until the land rises into it.
    #[test]
    fn a_players_untargeted_rolling_death_rolls_ahead_on_the_land() {
        let mut h = world();
        let me = player(&mut h, 96.0, 96.0);
        let (ball, flying) = cast(&mut h, me, None);
        assert!(flying && !burst(&h, ball), "the ball is in flight");
        let (x, y, z) = at(&h, ball);
        assert!(
            (x - 96.0).abs() < 0.01 && y > 100.0,
            "ahead of the caster: {x}, {y}"
        );
        let under = land(&h, HOME, x, y);
        assert!(
            z - RADIUS >= under && z - RADIUS < under + 0.5,
            "resting on the land ({under}): {z}"
        );
        let v = velocity(&h, ball);
        assert!(
            v.x.abs() < 1e-4 && v.z.abs() < 1e-4 && (v.y - 2.0).abs() < 0.01,
            "{v:?}"
        );
        run(&mut h, 30);
        let (_, y2, z2) = at(&h, ball);
        assert!(
            !burst(&h, ball) && y2 > y + 1.9,
            "rolled north: {y} -> {y2}"
        );
        assert!((z2 - z).abs() < 1e-3, "and stayed level");
        run(&mut h, 600);
        assert!(burst(&h, ball), "it bursts when the land rises into it");
    }

    /// A Rolling Ball of Death trap is not a player, so ACE's rules stand: its ball is made two
    /// thirds of the trap's height and the spell's offset over its feet, takes no notice of the
    /// land, and here the rising land meets it as it is made, so it bursts at once.
    #[test]
    fn a_traps_rolling_death_keeps_aces_rules() {
        let mut h = world();
        let trap = place(
            &mut h,
            ROLLING_BALL_TRAP,
            0x8000_0F02,
            HOME,
            96.0,
            96.0,
            None,
        );
        let spell = Spell::new(&h.w, FLAME_ROLLING_DEATH, true);
        let kind = spell_projectile::get_projectile_spell_type(&h.w, FLAME_ROLLING_DEATH);
        let ace = magic::calculate_projectile_origins(&h.w, trap, &spell, kind, None);
        let (ball, flying) = cast(&mut h, trap, None);
        let (_, y, _) = at(&h, ball);
        assert!(
            (y - (96.0 + ace[0].y)).abs() < 0.01,
            "ACE's spot ahead: {y}"
        );
        assert!(
            !flying && burst(&h, ball),
            "the land meets it as it is made"
        );
        assert!(spell_projectile::fields(&h.w, ball).world_entry_collision);
    }
}
