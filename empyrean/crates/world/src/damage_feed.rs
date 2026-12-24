//! Not ACE: the `damage_dealt` extension (Py `0x000A`). Each hit is reported once where its vital
//! goes down, with the target's id, and queued for the attacker, a player target and a combat
//! pet's owner whose clients agreed to it; each queue goes out once a world tick. Retail's chat
//! and combat messages are unchanged.

use dereth_protocol::extensions::{DamageDealt, DamageHit, DAMAGE_DEALT};
use empyrean_entity::enums::{AttackConditions, DamageType, PropertyAttribute2nd};
use empyrean_entity::ObjectGuid;
use empyrean_net::SessionId;

use crate::world_objects::creature_combat::CombatType;
use crate::World;

/// A session's hits waiting for the next flush.
#[derive(Debug, Default, Clone)]
pub struct Queue {
    pub hits: Vec<DamageHit>,
    /// Hits past [`DamageDealt::MOST`] since the last flush, left out.
    pub dropped: u32,
}

/// A hit's `source` and `flags` for a physical hit its caller knows more of than the target does
/// (the attacker's sneak attack or overpower), read by the next [`physical`] report.
#[derive(Debug, Clone, Copy)]
pub struct Known {
    pub source: u8,
    pub flags: u16,
}

/// Runs `f` with `w.damage_known` set from a damage event's combat type and conditions.
pub fn with_known<R>(
    w: &mut World,
    combat_type: CombatType,
    conditions: AttackConditions,
    f: impl FnOnce(&mut World) -> R,
) -> R {
    let mut flags = 0;
    if conditions.contains(AttackConditions::SneakAttack) {
        flags |= DamageHit::FLAG_SNEAK;
    }
    if conditions.contains(AttackConditions::Overpower) {
        flags |= DamageHit::FLAG_OVERPOWER;
    }
    let before = w.damage_known.replace(Known {
        source: source_of(combat_type),
        flags,
    });
    let r = f(w);
    w.damage_known = before;
    r
}

fn source_of(combat_type: CombatType) -> u8 {
    match combat_type {
        CombatType::Melee => DamageHit::SOURCE_MELEE,
        CombatType::Missile => DamageHit::SOURCE_MISSILE,
        CombatType::Magic => DamageHit::SOURCE_SPELL,
    }
}

/// The retail `DamageType` as the wire carries it.
#[must_use]
pub fn damage_type(t: DamageType) -> u32 {
    t.0.cast_unsigned()
}

/// A hit on health from melee, missile or anything else physical: `source` hit `target` for
/// `amount`. The source kind is the caller's [`with_known`], else the attacker's combat type.
pub fn physical(
    w: &mut World,
    source: Option<ObjectGuid>,
    target: ObjectGuid,
    damage_type: DamageType,
    amount: u32,
    crit: bool,
    conditions: AttackConditions,
) {
    let known = w.damage_known.take().unwrap_or_else(|| Known {
        source: source.map_or(DamageHit::SOURCE_OTHER, |s| combat_source(w, s)),
        flags: 0,
    });
    let mut flags = known.flags;
    if crit {
        flags |= DamageHit::FLAG_CRIT;
    }
    if conditions.contains(AttackConditions::SneakAttack) {
        flags |= DamageHit::FLAG_SNEAK;
    }
    if conditions.contains(AttackConditions::Overpower) {
        flags |= DamageHit::FLAG_OVERPOWER;
    }
    report(
        w,
        DamageHit {
            attacker: source.map_or(0, ObjectGuid::full),
            target: target.full(),
            vital: DamageHit::HEALTH,
            source: known.source,
            flags,
            amount,
            damage_type: self::damage_type(damage_type),
            spell_id: 0,
        },
    );
}

/// Melee or missile, as the attacker fights now; other for a hotspot or anything not a creature.
fn combat_source(w: &World, attacker: ObjectGuid) -> u8 {
    let Some(o) = w.objects.get(attacker) else {
        return DamageHit::SOURCE_OTHER;
    };
    if o.is_player() {
        source_of(crate::world_objects::player_combat::get_combat_type(
            w, attacker,
        ))
    } else if o.creature.is_some() {
        source_of(crate::world_objects::creature_combat::get_combat_type(
            w, attacker,
        ))
    } else {
        DamageHit::SOURCE_OTHER
    }
}

/// Reports `hit`, setting killing_blow when it is on health and leaves the target at 0.
pub fn report(w: &mut World, mut hit: DamageHit) {
    if hit.vital == DamageHit::HEALTH && hit.amount > 0 && health_is_zero(w, hit.target) {
        hit.flags |= DamageHit::FLAG_KILLING_BLOW;
    }
    report_as_is(w, hit);
}

/// Reports `hit` with the flags it has: queued for each session that should see it.
pub fn report_as_is(w: &mut World, hit: DamageHit) {
    if hit.amount == 0
        || !w
            .sessions
            .iter()
            .any(|(_, s)| s.extensions.contains(&DAMAGE_DEALT))
    {
        return;
    }
    let mut to: Vec<SessionId> = Vec::new();
    for g in [hit.attacker, hit.target] {
        if g == 0 {
            continue;
        }
        let g = ObjectGuid::new(g);
        let player = match w.objects.get(g) {
            Some(o) if o.is_player() => Some(g),
            Some(o) if o.is_combat_pet() => crate::world_objects::pet::p_pet_owner(w, g),
            _ => None,
        };
        if let Some(s) = player.and_then(|p| crate::managers::player_manager::player_session(w, p))
        {
            if !to.contains(&s) {
                to.push(s);
            }
        }
    }
    for s in to {
        let Some(data) = w.sessions.get_mut(s) else {
            continue;
        };
        if !data.extensions.contains(&DAMAGE_DEALT) {
            continue;
        }
        let q = &mut data.damage_feed;
        if q.hits.len() < DamageDealt::MOST {
            q.hits.push(hit);
        } else {
            q.dropped += 1;
        }
    }
}

fn health_is_zero(w: &World, target: u32) -> bool {
    w.objects.get(ObjectGuid::new(target)).is_some_and(|o| {
        o.vitals()
            .get(&PropertyAttribute2nd::MaxHealth)
            .is_some_and(|v| v.current(o) == 0)
    })
}

/// Sends each session its queued hits as one message, once a world tick.
pub fn flush(w: &mut World) {
    let ready: Vec<SessionId> = w
        .sessions
        .iter()
        .filter(|(_, s)| !s.damage_feed.hits.is_empty())
        .map(|(id, _)| id)
        .collect();
    for session in ready {
        let Some(q) = w
            .sessions
            .get_mut(session)
            .map(|s| std::mem::take(&mut s.damage_feed))
        else {
            continue;
        };
        if q.dropped > 0 {
            log::debug!(
                "Left {} hits out of a damage feed past its {} a tick",
                q.dropped,
                DamageDealt::MOST
            );
        }
        crate::py::send(w, session, &DamageDealt { hits: q.hits });
    }
}
