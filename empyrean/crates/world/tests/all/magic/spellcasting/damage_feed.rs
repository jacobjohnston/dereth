//! Not ACE: the `damage_dealt` feed (Py `0x000A`) from magic: each projectile's hit on its own
//! body, stamina and mana drains, damage over time, and the killing hits whose amount retail's
//! messages leave out.

use super::*;
use crate::support::damage_feed::{agree, hits};
use dereth_protocol::extensions::DamageHit;
use empyrean_entity::models::PropertiesEnchantmentRegistry;
use empyrean_world::world_objects::managers::enchantment_manager;

const MONSTER2: ObjectGuid = ObjectGuid::new(0x8000_0101);
const DRAIN_STAMINA: u32 = 30;
const DRAIN_MANA: u32 = 31;

/// The test spells and a stamina and a mana drain like `DRAIN_HEALTH`.
fn drains() -> Vec<Def> {
    let mut all = defs();
    for (id, name, vital) in [
        (
            DRAIN_STAMINA,
            "A Stamina Drain",
            PropertyAttribute2nd::Stamina,
        ),
        (DRAIN_MANA, "A Mana Drain", PropertyAttribute2nd::Mana),
    ] {
        all.push(Def {
            id,
            name,
            school: MagicSchool::LifeMagic,
            meta: SpellType::Transfer,
            flags: 0,
            power: 1,
            db: DbSpell {
                source: Some(i32::from(vital.0)),
                destination: Some(i32::from(vital.0)),
                proportion: Some(0.1),
                loss_percent: Some(0.0),
                transfer_bitfield: Some(
                    (TransferFlags::TargetSource.0 | TransferFlags::CasterDestination.0)
                        .cast_unsigned(),
                ),
                ..DbSpell::default()
            },
        });
    }
    all
}

/// A Flame Bolt in flight from the player at the drudge.
fn a_bolt(h: &mut H) -> ObjectGuid {
    h.w.objects
        .get_mut(PLAYER)
        .unwrap()
        .set_spell_components_required(false);
    let _ = take_local();
    player_magic::handle_action_cast_targeted_spell(
        &mut h.w,
        PLAYER,
        MONSTER.full(),
        FLAME_BOLT,
        None,
    );
    let projectile = |w: &World| {
        let lb = w
            .landblock_manager
            .landblocks
            .get(LandblockId::new(LB | 0xFFFF))
            .expect("the landblock");
        lb.get_all_world_objects_for_diagnostics()
            .into_iter()
            .find(|&g| {
                w.objects
                    .get(g)
                    .is_some_and(WorldObject::is_spell_projectile)
            })
    };
    assert!(
        h.run_until(1.0, |h| projectile(&h.w).is_some()),
        "a projectile is launched"
    );
    projectile(&h.w).unwrap()
}

fn health(h: &H, g: ObjectGuid) -> u32 {
    h.vital(g, PropertyAttribute2nd::MaxHealth)
}

/// Each projectile of an area spell lands on its own creature: two drudges of one name give two
/// hits with their own ids, in one message.
#[test]
fn an_area_spell_on_two_same_named_creatures_gives_a_hit_on_each() {
    let mut h = H::new();
    h.player(100.0, 100.0);
    h.target(100.0, 110.0);
    h.creature(Class::Creature, MONSTER2, "Drudge", 102.0, 110.0);
    assert!(lm::add_object(&mut h.w, MONSTER2, false));
    agree(&mut h.w, SESSION);
    let sp = a_bolt(&mut h);
    let _ = hits(&mut h.w);

    spell_projectile::damage_target(&mut h.w, sp, MONSTER, 30.0, false, false, false);
    spell_projectile::damage_target(&mut h.w, sp, MONSTER2, 30.0, true, false, false);

    let sent = crate::support::damage_feed::flushed(&mut h.w);
    assert_eq!(sent.len(), 1, "one message: {sent:?}");
    let got = &sent[0].1;
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(
        got.iter().map(|x| x.target).collect::<Vec<_>>(),
        [MONSTER.full(), MONSTER2.full()]
    );
    for (hit, g) in got.iter().zip([MONSTER, MONSTER2]) {
        assert_eq!(hit.attacker, PLAYER.full());
        assert_eq!(hit.amount, 100 - health(&h, g));
        assert_eq!(
            (hit.vital, hit.source, hit.spell_id),
            (DamageHit::HEALTH, DamageHit::SOURCE_SPELL, FLAME_BOLT)
        );
        assert_eq!(
            hit.damage_type,
            DamageType::Fire.0.cast_unsigned(),
            "{hit:?}"
        );
    }
    assert_eq!(got[0].flags & DamageHit::FLAG_CRIT, 0);
    assert_ne!(
        got[1].flags & DamageHit::FLAG_CRIT,
        0,
        "the second was a crit"
    );
}

/// A bolt that kills: retail's chat says nothing of the amount; the feed has it.
#[test]
fn a_killing_bolt_carries_its_amount() {
    let mut h = H::new();
    h.player(100.0, 100.0);
    h.target(100.0, 110.0);
    agree(&mut h.w, SESSION);
    let sp = a_bolt(&mut h);
    lower(&mut h, MONSTER, PropertyAttribute2nd::MaxHealth, 7);
    let _ = hits(&mut h.w);

    spell_projectile::damage_target(&mut h.w, sp, MONSTER, 30.0, false, false, false);

    assert_eq!(health(&h, MONSTER), 0);
    let got = hits(&mut h.w);
    let [hit] = got[..] else {
        panic!("one hit: {got:?}")
    };
    assert_eq!((hit.target, hit.amount), (MONSTER.full(), 7));
    assert_ne!(hit.flags & DamageHit::FLAG_KILLING_BLOW, 0, "{hit:?}");
}

/// A stamina drain and a mana drain: the vital and what it lost.
#[test]
fn stamina_and_mana_drains_report_their_vital() {
    for (id, vital, max) in [
        (
            DRAIN_STAMINA,
            DamageHit::STAMINA,
            PropertyAttribute2nd::MaxStamina,
        ),
        (DRAIN_MANA, DamageHit::MANA, PropertyAttribute2nd::MaxMana),
    ] {
        let mut h = H::with_dats(dats_with(drains(), 0));
        let mut content = content();
        for d in drains().into_iter().filter(|d| d.id >= DRAIN_STAMINA) {
            content = content.spell(DbSpell {
                id: d.id,
                name: d.name.into(),
                ..d.db
            });
        }
        h.w.content = Arc::new(content);
        h.player(100.0, 100.0);
        h.target(100.0, 101.0);
        agree(&mut h.w, SESSION);
        lower(&mut h, PLAYER, max, 1);
        let spell = Spell::new(&h.w, id, true);
        let before = h.vital(MONSTER, max);
        world_object_magic::handle_cast_spell_transfer(&mut h.w, PLAYER, &spell, Some(MONSTER));
        let took = before - h.vital(MONSTER, max);
        assert!(took > 0, "{id}");

        let got = hits(&mut h.w);
        let [hit] = got[..] else {
            panic!("one hit: {got:?}")
        };
        assert_eq!(
            (hit.attacker, hit.target, hit.vital, hit.source),
            (
                PLAYER.full(),
                MONSTER.full(),
                vital,
                DamageHit::SOURCE_DRAIN
            ),
            "{id}"
        );
        assert_eq!((hit.amount, hit.spell_id, hit.flags), (took, id, 0), "{id}");
    }
}

fn dot(caster: ObjectGuid, amount: f32, spell: u32) -> PropertiesEnchantmentRegistry {
    PropertiesEnchantmentRegistry {
        caster_object_id: caster.full(),
        stat_mod_value: amount,
        spell_id: i32::try_from(spell).unwrap(),
        ..Default::default()
    }
}

/// A damage over time tick is a periodic hit from its caster; the tick that kills carries what was
/// left and the killing blow. A nether tick is a nether DoT.
#[test]
fn a_damage_over_time_tick_and_the_killing_tick_are_reported() {
    let mut h = H::new();
    h.player(100.0, 100.0);
    h.target(100.0, 101.0);
    agree(&mut h.w, SESSION);

    enchantment_manager::apply_damage_tick(
        &mut h.w,
        MONSTER,
        &[dot(PLAYER, 12.0, 77)],
        DamageType::Undef,
        false,
    );
    let took = 100 - health(&h, MONSTER);
    assert!(took > 0);
    let got = hits(&mut h.w);
    let [hit] = got[..] else {
        panic!("one hit: {got:?}")
    };
    assert_eq!(
        (
            hit.attacker,
            hit.target,
            hit.source,
            hit.amount,
            hit.spell_id
        ),
        (
            PLAYER.full(),
            MONSTER.full(),
            DamageHit::SOURCE_DOT,
            took,
            77
        )
    );
    assert_eq!(hit.flags, DamageHit::FLAG_PERIODIC);

    enchantment_manager::apply_damage_tick(
        &mut h.w,
        MONSTER,
        &[dot(PLAYER, 5.0, 78)],
        DamageType::Nether,
        false,
    );
    let got = hits(&mut h.w);
    assert_eq!(got[0].source, DamageHit::SOURCE_NETHER_DOT, "{got:?}");

    lower(&mut h, MONSTER, PropertyAttribute2nd::MaxHealth, 4);
    enchantment_manager::apply_damage_tick(
        &mut h.w,
        MONSTER,
        &[dot(PLAYER, 12.0, 77)],
        DamageType::Undef,
        false,
    );
    assert_eq!(health(&h, MONSTER), 0);
    let got = hits(&mut h.w);
    let [hit] = got[..] else {
        panic!("one hit: {got:?}")
    };
    assert_eq!(hit.amount, 4, "what was left");
    assert_eq!(
        hit.flags,
        DamageHit::FLAG_PERIODIC | DamageHit::FLAG_KILLING_BLOW
    );
}

/// A client that did not agree to the feed is sent none, from a spell or a tick.
#[test]
fn a_client_without_the_extension_gets_no_feed_from_magic() {
    let mut h = H::new();
    h.player(100.0, 100.0);
    h.target(100.0, 110.0);
    let sp = a_bolt(&mut h);
    spell_projectile::damage_target(&mut h.w, sp, MONSTER, 30.0, false, false, false);
    enchantment_manager::apply_damage_tick(
        &mut h.w,
        MONSTER,
        &[dot(PLAYER, 12.0, 77)],
        DamageType::Undef,
        false,
    );
    assert!(health(&h, MONSTER) < 100);
    assert!(hits(&mut h.w).is_empty());
}
