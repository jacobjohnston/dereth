//! AI Players buff themselves as players of their build do: before setting out and when their
//! buffs run low, each self enchantment their schools give them (attributes, skills, armor,
//! protections, regeneration) and each item enchantment on the weapon, armor and shield they wear
//! (Blood Drinker, Impenetrability, the banes). It takes the time a player takes: a caster in
//! hand (its weapon put away meanwhile), one cast every few seconds.

use std::collections::{BTreeMap, VecDeque};

use empyrean_entity::enums::{
    CombatMode, EquipMask, ItemType, MagicSchool, PropertyInt, SpellCategory, SpellType, WeenieType,
};
use empyrean_entity::ObjectGuid;

use super::{buff, walk};
use crate::entity::spell::Spell;
use crate::world_objects::player_inventory;
use crate::world_objects::{creature_combat, creature_equipment, player_combat, player_magic};
use crate::World;

/// Seconds between casts, and between looks at whether it needs buffing.
const CAST_EVERY: f64 = 3.0;
const LOOK_EVERY: f64 = 60.0;
/// The level from which an AI Player banes its armor, as players took to doing.
const BANES_FROM: i32 = 60;
/// The fewest casts worth a round, and the most in one.
const WORTH_IT: usize = 3;
const MOST: usize = 80;
/// Seconds a round takes at most before it is given up.
const GIVE_UP_AFTER: f64 = 360.0;

/// A round of buffing under way.
#[derive(Debug, Clone)]
pub struct Round {
    /// Each cast still to make: the spell, and on whom or what.
    casts: VecDeque<(u32, ObjectGuid)>,
    next_cast: f64,
    started: f64,
    /// The caster it took up for this, and the weapons it put away to.
    caster: Option<ObjectGuid>,
    stowed: Vec<(ObjectGuid, EquipMask)>,
    pub cast: u32,
}

/// The casts AI Player `p` would make now: its best self spell of each kind it lacks, and its
/// best item spell of each kind on each piece it wears that the spell is for and lacks.
#[must_use]
pub fn plan(w: &World, p: ObjectGuid) -> Vec<(u32, ObjectGuid)> {
    let Some(book) = w
        .objects
        .get(p)
        .and_then(|o| o.biota.properties_spell_book.as_ref())
    else {
        return Vec::new();
    };
    let mut own: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    let mut items: BTreeMap<u32, (u32, u32)> = BTreeMap::new();
    for id in book.keys().filter_map(|k| u32::try_from(*k).ok()) {
        let s = Spell::new(w, id, false);
        if !s.is_beneficial() || s.meta_spell_type() != SpellType::Enchantment || !standard(&s) {
            continue;
        }
        let best = if s.is_self_targeted()
            && matches!(
                s.school(),
                MagicSchool::CreatureEnchantment | MagicSchool::LifeMagic
            ) {
            &mut own
        } else if s.is_item_targeted_enchantment() {
            &mut items
        } else {
            continue;
        };
        let category = s.stacking_category().0;
        if best
            .get(&category)
            .is_none_or(|(_, power)| s.power() > *power)
        {
            best.insert(category, (id, s.power()));
        }
    }
    let worn = creature_equipment::equipped_objects_values(w, p);
    let mut out = Vec::new();
    // A skill's buff only for a skill it trains, as a player buffs.
    for (id, _) in own.values() {
        if buff::wanted(w, p, *id) && buff::lacks(w, p, *id) {
            out.push((*id, p));
        }
    }
    let level = w.objects.get(p).and_then(|o| o.level()).unwrap_or(1);
    for (id, _) in items.values() {
        let s = Spell::new(w, *id, false);
        let mask = s.non_component_target_type();
        // Impenetrability and the banes go on armor; the banes only once it is seasoned.
        let armor = s.is_impen_bane_type();
        if armor && s.category() != SpellCategory::ArmorValueRaising && level < BANES_FROM {
            continue;
        }
        for g in &worn {
            let fits = w.objects.get(*g).is_some_and(|o| {
                o.item_type().0 & mask.0 != 0
                    && mask != ItemType::None
                    && (!armor || o.armor_level().unwrap_or(0) > 0)
            });
            if fits && buff::lacks(w, *g, *id) {
                out.push((*id, *g));
            }
        }
    }
    out.truncate(MOST);
    out
}

/// Whether `s` is one of the standard spells players buff with: a level's numbered spell (I to
/// VII) or an Incantation, not a quest's or a set's special one.
fn standard(s: &Spell) -> bool {
    const LEVELS: [&str; 7] = [" I", " II", " III", " IV", " V", " VI", " VII"];
    let name = s.name();
    name.starts_with("Incantation of ") || LEVELS.iter().any(|l| name.ends_with(l))
}

/// Whether AI Player `id` should buff itself now: it is time to look, and enough is missing.
pub fn due(w: &mut World, id: u32, p: ObjectGuid, now: f64) -> bool {
    let Some(b) = w.ai_players.bots.get_mut(&id) else {
        return false;
    };
    if b.selfbuff.is_some() || now < b.next_selfbuff {
        return false;
    }
    b.next_selfbuff = now + LOOK_EVERY;
    plan(w, p).len() >= WORTH_IT
}

/// AI Player `id` starts a round of buffing itself.
pub fn start(w: &mut World, id: u32, p: ObjectGuid, now: f64) {
    let casts: VecDeque<(u32, ObjectGuid)> = plan(w, p).into_iter().collect();
    if casts.is_empty() {
        return;
    }
    walk::halt_here(w, id, p);
    let (caster, stowed) = take_up_caster(w, p);
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.sitting = false;
        b.selfbuff = Some(Round {
            casts,
            next_cast: now + 1.5,
            started: now,
            caster,
            stowed,
            cast: 0,
        });
    }
}

/// A caster in hand: the one it wields, or one from its pack, or a plain one made for it (its
/// weapons put away meanwhile). Answers the caster it took up and what it put away.
fn take_up_caster(
    w: &mut World,
    p: ObjectGuid,
) -> (Option<ObjectGuid>, Vec<(ObjectGuid, EquipMask)>) {
    if creature_equipment::get_equipped_wand(w, p).is_some() {
        return (None, Vec::new());
    }
    let caster = super::carried(w, p)
        .into_iter()
        .find(|g| {
            w.objects
                .get(*g)
                .is_some_and(|o| o.biota.weenie_type == WeenieType::Caster)
        })
        .or_else(|| {
            let class = plain_caster(w)?;
            let o =
                crate::factories::world_object_factory::create_new_world_object_by_wcid_in_world(
                    w, class,
                )?;
            let g = o.guid;
            w.objects.insert(o).ok()?;
            if player_inventory::try_create_in_inventory_with_networking(w, p, g).is_none() {
                w.objects.remove(g);
                return None;
            }
            Some(g)
        });
    let Some(caster) = caster else {
        return (None, Vec::new());
    };
    let mut stowed = Vec::new();
    // Both hands: a dual wielder's off-hand weapon too.
    let held = [
        creature_equipment::get_equipped_main_hand(w, p),
        creature_equipment::get_equipped_off_hand(w, p),
    ];
    for g in held.into_iter().flatten() {
        let at = w
            .objects
            .get(g)
            .and_then(crate::world_objects::world_object::WorldObject::current_wielded_location);
        if super::stow(w, p, g) {
            if let Some(at) = at {
                stowed.push((g, at));
            }
        }
    }
    player_inventory::handle_action_get_and_wield_item(w, p, caster.full(), EquipMask::Held);
    (Some(caster), stowed)
}

/// The plainest caster the world has (the cheapest), looked up once.
fn plain_caster(w: &mut World) -> Option<u32> {
    if let Some(known) = w.ai_players.plain_caster {
        return known;
    }
    // Read past the weenie cache, which a whole read fills with every weenie.
    let mut best: Option<(i32, u32)> = None;
    w.content.for_each_weenie(&mut |g| {
        let ints = &g.weenie_properties_int;
        // Wieldable by anyone: no skill or level asked of it, and not attuned.
        if g.r#type != WeenieType::Caster.0.cast_signed()
            || ints.iter().any(|i| {
                (i.r#type == PropertyInt::WieldRequirements.0 || i.r#type == PropertyInt::Attuned.0)
                    && i.value != 0
            })
        {
            return;
        }
        let value = ints
            .iter()
            .find(|i| i.r#type == PropertyInt::Value.0)
            .map_or(i32::MAX, |i| i.value);
        // Worth nothing is a staff-only or quest one (the admins' hidden Orb).
        if value > 0 {
            best = Some(best.map_or((value, g.class_id), |b| b.min((value, g.class_id))));
        }
    });
    let found = best.map(|(_, class)| class);
    w.ai_players.plain_caster = Some(found);
    found
}

/// AI Player `id`'s round goes on, if it is buffing itself: answers whether it is.
pub fn tend(w: &mut World, id: u32, p: ObjectGuid, now: f64) -> bool {
    let Some(mut r) = w.ai_players.bots.get(&id).and_then(|b| b.selfbuff.clone()) else {
        return false;
    };
    // Set upon, left behind by its player, or too long at it: done for now.
    let attacked = attacked(w, p);
    if attacked || left_behind(w, id, p) || now - r.started > GIVE_UP_AFTER || r.casts.is_empty() {
        finish(w, id, p, r);
        return !attacked;
    }
    if now < r.next_cast || player_magic::is_busy(w, p) {
        set(w, id, r);
        return true;
    }
    if creature_combat::combat_mode(w, p) != CombatMode::Magic {
        player_combat::handle_action_change_combat_mode(w, p, CombatMode::Magic, false, None);
        r.next_cast = now + 1.5;
        set(w, id, r);
        return true;
    }
    while let Some((spell, target)) = r.casts.pop_front() {
        // Still worth it (a fellow may have buffed it meanwhile), and still there.
        if w.objects.get(target).is_none() || !buff::lacks(w, target, spell) {
            continue;
        }
        if target == p {
            player_magic::handle_action_magic_cast_un_targeted_spell(w, p, spell);
        } else {
            player_magic::handle_action_cast_targeted_spell(w, p, target.full(), spell, None);
        }
        r.cast += 1;
        r.next_cast = now + CAST_EVERY;
        break;
    }
    set(w, id, r);
    true
}

/// Metres a fellow's player goes before it breaks off buffing to follow.
const LEFT_BEHIND: f64 = 20.0;

/// Whether fellow `p`'s player has moved off and left it buffing, or it has set off on a journey
/// to them (not while it waits with no way to them).
fn left_behind(w: &World, id: u32, p: ObjectGuid) -> bool {
    let Some(f) = w.ai_players.bots.get(&id).and_then(|b| b.fellow.as_ref()) else {
        return false;
    };
    // On its way to them it stops; waiting for them, it carries on.
    if f.travel.is_some() || f.stranded.is_some() {
        return f.travel.is_some();
    }
    match (
        w.objects.get(p).and_then(|o| o.location()),
        w.objects.get(f.follow).and_then(|o| o.location()),
    ) {
        (Some(a), Some(b)) => super::chat::metres(&a, &b).is_none_or(|d| d > LEFT_BEHIND),
        _ => false,
    }
}

/// Whether something is fighting AI Player `p`.
fn attacked(w: &World, p: ObjectGuid) -> bool {
    let Some(h) = w.objects.get(p).and_then(|o| o.phys) else {
        return false;
    };
    crate::physics::object_maint::get_visible_objects_values_of_type_creature(w, h)
        .into_iter()
        .any(|c| {
            crate::world_objects::monster_awareness::is_awake(w, c)
                && crate::world_objects::monster_combat::attack_target(w, c) == Some(p)
        })
}

fn set(w: &mut World, id: u32, r: Round) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.selfbuff = Some(r);
    }
}

/// Done: back to peace, the caster put away and its weapons wielded again.
fn finish(w: &mut World, id: u32, p: ObjectGuid, r: Round) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.selfbuff = None;
    }
    if creature_combat::combat_mode(w, p) == CombatMode::Magic {
        player_combat::handle_action_change_combat_mode(w, p, CombatMode::NonCombat, false, None);
    }
    if let Some(caster) = r.caster {
        super::stow(w, p, caster);
    }
    for (g, at) in r.stowed {
        player_inventory::handle_action_get_and_wield_item(w, p, g.full(), at);
    }
}
