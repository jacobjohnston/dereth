//! Not ACE: who the `damage_dealt` extension's feed (Py `0x000A`) goes to, and its cap a tick.
//! The hits themselves are tested where they happen (`creature_combat`, `spellcasting`).

use super::*;
use crate::support::damage_feed::{agree, flushed};
use dereth_protocol::extensions::{DamageDealt, DamageHit};
use empyrean_world::damage_feed;
use empyrean_world::world_objects::kinds::KindData;

const S2: SessionId = SessionId {
    client_id: 2,
    generation: 1,
};
const S3: SessionId = SessionId {
    client_id: 3,
    generation: 1,
};

fn session_for(w: &mut World, s: SessionId, player: ObjectGuid, account: u32) {
    let mut d = SessionData::default();
    d.set_player(Some(player));
    d.set_account(
        account,
        format!("acct{account}"),
        empyrean_entity::enums::AccessLevel::Player,
    );
    w.sessions.insert(s, d);
}

#[test]
fn a_hit_goes_to_the_attacker_the_player_target_and_a_pets_owner_and_no_one_else() {
    let mut w = world();
    let a = combatant_in(&mut w, &spec("Player", 0x5000_0001, None, 100, 2, true));
    let b = combatant_in(&mut w, &spec("Player", 0x5000_0002, None, 100, 2, true));
    let c = combatant_in(&mut w, &spec("Player", 0x5000_0003, None, 100, 2, true));
    let m = combatant_in(&mut w, &spec("Creature", 0x8000_0001, None, 100, 2, false));
    let mut pet = WorldObject::allocate(Class::CombatPet);
    pet.guid = ObjectGuid::new(0x8000_0002);
    if let KindData::CombatPet(d) = &mut pet.kind {
        d.pet.p_pet_owner = Some(c);
    }
    let pet_guid = pet.guid;
    w.objects.insert(pet).expect("fresh guid");
    let pet = pet_guid;
    session_for(&mut w, S, a, 1);
    session_for(&mut w, S2, b, 2);
    session_for(&mut w, S3, c, 3);
    for s in [S, S2, S3] {
        agree(&mut w, s);
    }
    let hit = |attacker: ObjectGuid, target: ObjectGuid| DamageHit {
        attacker: attacker.full(),
        target: target.full(),
        vital: DamageHit::HEALTH,
        source: DamageHit::SOURCE_MELEE,
        amount: 5,
        ..DamageHit::default()
    };
    let to = |w: &mut World| {
        let mut s: Vec<SessionId> = flushed(w).into_iter().map(|(s, _)| s).collect();
        s.sort_by_key(|s| s.client_id);
        s
    };
    damage_feed::report(&mut w, hit(a, b));
    assert_eq!(to(&mut w), [S, S2], "both players, not the bystander");
    damage_feed::report(&mut w, hit(m, a));
    assert_eq!(to(&mut w), [S], "the player hit");
    damage_feed::report(&mut w, hit(a, m));
    assert_eq!(to(&mut w), [S], "the attacker");
    damage_feed::report(&mut w, hit(pet, m));
    assert_eq!(to(&mut w), [S3], "the pet's owner");
    damage_feed::report(&mut w, hit(m, pet));
    assert_eq!(to(&mut w), [S3], "the pet's owner, when it is hit");
    damage_feed::report(&mut w, hit(a, a));
    assert_eq!(to(&mut w), [S], "once to one session");
}

#[test]
fn a_tick_sends_at_most_64_hits_and_leaves_the_rest_out() {
    let mut w = world();
    let p = combatant_in(&mut w, &spec("Player", 0x5000_0001, None, 100, 2, true));
    let m = combatant_in(&mut w, &spec("Creature", 0x8000_0001, None, 100, 2, false));
    with_session(&mut w, p);
    agree(&mut w, S);
    for i in 0..70 {
        damage_feed::report(
            &mut w,
            DamageHit {
                attacker: p.full(),
                target: m.full(),
                vital: DamageHit::HEALTH,
                amount: i + 1,
                ..DamageHit::default()
            },
        );
    }
    assert_eq!(w.sessions.get(S).unwrap().damage_feed.dropped, 6);
    let sent = flushed(&mut w);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.len(), DamageDealt::MOST);
    assert_eq!(sent[0].1[63].amount, 64, "the first 64 in order");
    assert_eq!(w.sessions.get(S).unwrap().damage_feed.dropped, 0);
}
