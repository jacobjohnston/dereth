//! Not ACE: the `damage_dealt` feed (Py `0x000A`) from melee in the arena: one record per hit with
//! the target's id, the killing hit with its amount, and nothing for a client without it.

use super::*;
use crate::support::damage_feed::{agree, flushed, hits};
use dereth_protocol::extensions::DamageHit;

fn health(w: &World, g: ObjectGuid) -> u32 {
    let o = w.objects.get(g).unwrap();
    o.health().current(o)
}

/// The player's swings from seed 0 up until one lands: what it took.
fn land_a_hit(w: &mut World, player: ObjectGuid, monster: ObjectGuid) -> u32 {
    let before = health(w, monster);
    for seed in 0..200u64 {
        ThreadSafeRandom::seed(seed);
        let e = empyrean_world::world_objects::player_combat::damage_target(
            w,
            player,
            monster,
            Some(player),
        )
        .expect("the monster is alive");
        if e.has_damage() {
            return before - health(w, monster);
        }
    }
    panic!("no seed lands a hit");
}

#[test]
fn a_melee_hit_is_one_record_with_the_target_and_the_amount_applied() {
    let (mut w, player, monster) = arena();
    agree(&mut w, S);
    let took = land_a_hit(&mut w, player, monster);
    assert!(took > 0);
    let sent = flushed(&mut w);
    assert_eq!(sent.len(), 1, "one message: {sent:?}");
    let (s, hits) = &sent[0];
    assert_eq!(*s, S);
    let [hit] = hits[..] else {
        panic!("one hit: {hits:?}")
    };
    assert_eq!(
        (hit.attacker, hit.target, hit.vital, hit.source),
        (
            player.full(),
            monster.full(),
            DamageHit::HEALTH,
            DamageHit::SOURCE_MELEE
        )
    );
    assert_eq!(hit.amount, took);
    assert_eq!(hit.flags & DamageHit::FLAG_KILLING_BLOW, 0);
    assert_eq!(hit.spell_id, 0);
    assert!(flushed(&mut w).is_empty(), "the queue is emptied");
}

#[test]
fn a_melee_kill_carries_its_amount_and_the_killing_blow() {
    let (mut w, player, monster) = arena();
    agree(&mut w, S);
    let hp = w.objects.get(monster).unwrap().health();
    let _ = empyrean_world::world_objects::creature_vitals::update_vital_delta(
        &mut w, monster, hp, -198,
    );
    assert_eq!(health(&w, monster), 2);
    let took = land_a_hit(&mut w, player, monster);
    assert_eq!(took, 2, "the hit takes what was left");
    let hits = hits(&mut w);
    let [hit] = hits[..] else {
        panic!("one hit: {hits:?}")
    };
    assert_eq!((hit.target, hit.amount), (monster.full(), 2));
    assert_ne!(hit.flags & DamageHit::FLAG_KILLING_BLOW, 0, "{hit:?}");
}

#[test]
fn a_monster_hit_reaches_the_player_it_hit() {
    let (mut w, player, monster) = arena();
    agree(&mut w, S);
    let before = health(&w, player);
    let mut seed = 0u64;
    let e = loop {
        ThreadSafeRandom::seed(seed);
        let e = DamageEvent::calculate_damage(&mut w, monster, player, None, None, None);
        if e.has_damage() {
            break e;
        }
        seed += 1;
    };
    empyrean_world::world_objects::player_combat::take_damage_event(
        &mut w,
        player,
        Some(monster),
        &e,
    );
    let hits = hits(&mut w);
    let [hit] = hits[..] else {
        panic!("one hit: {hits:?}")
    };
    assert_eq!(
        (hit.attacker, hit.target, hit.source),
        (monster.full(), player.full(), DamageHit::SOURCE_MELEE)
    );
    assert_eq!(hit.amount, before - health(&w, player));
    assert_eq!(hit.flags & DamageHit::FLAG_CRIT != 0, e.is_critical);
}

#[test]
fn a_client_without_the_extension_gets_no_feed() {
    let (mut w, player, monster) = arena();
    land_a_hit(&mut w, player, monster);
    assert!(w.sessions.get(S).unwrap().damage_feed.hits.is_empty());
    assert!(flushed(&mut w).is_empty());
}
