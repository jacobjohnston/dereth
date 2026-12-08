//! Town buffers: town AI Players who know buffs give real players nearby the ones they lack.
//!
//! A buffer's buffs are its best spell of each kind (stacking category) that it can cast on
//! someone else: beneficial creature and life enchantments, not item ones. Every few seconds an
//! idle buffer holding a caster looks for a real player within 60 m whom no other buffer is buffing and who has
//! not been buffed in the last ten minutes, then walks near and casts up to five buffs the player lacks,
//! has weaker, or has with little time left; a skill's buff only if the player trains the skill. It reads the player's enchantments directly, as a
//! player inspecting them would see them.

use empyrean_entity::enums::{
    CombatMode, EnchantmentTypeFlags, ItemType, MagicSchool, Skill, SkillAdvancementClass,
    SpellType,
};
use empyrean_entity::ObjectGuid;

use super::walk;
use crate::entity::spell::Spell;
use crate::world_objects::managers::enchantment_manager;
use crate::world_objects::{
    creature_combat, creature_equipment, monster_combat, player_combat, player_magic,
};
use crate::World;

/// Metres within which a buffer notices a real player: across a town square.
const NOTICE: f64 = 60.0;
/// Metres within which it casts.
const CAST_RANGE: f32 = 10.0;
/// Seconds between looks for someone to buff.
const LOOK_EVERY: f64 = 5.0;
/// Seconds between casts.
const CAST_EVERY: f64 = 3.0;
/// Seconds before a real player is buffed again.
const AGAIN_AFTER: f64 = 600.0;
/// A buff with less than this many seconds left is cast again.
const RENEW_UNDER: f64 = 300.0;
/// The most buffs a buffer gives a player at once, as a real player would.
const ROUND: usize = 5;
/// Seconds a buffer spends on one player before giving up.
const GIVE_UP_AFTER: f64 = 45.0;

/// A buffer at work.
#[derive(Debug, Clone)]
pub struct Buffing {
    pub target: ObjectGuid,
    /// The buffs still to cast on it.
    pub left: Vec<u32>,
    next_cast: f64,
    started: f64,
    pub cast: u32,
    /// Asked for: cast whether or not the player lacks it (a heal).
    force: bool,
}

/// AI Player `p`'s buffs: its best spell of each stacking category it can cast on someone else.
#[must_use]
pub fn buffs_of(w: &World, p: ObjectGuid) -> Vec<u32> {
    let Some(book) = w
        .objects
        .get(p)
        .and_then(|o| o.biota.properties_spell_book.as_ref())
    else {
        return Vec::new();
    };
    let mut best: std::collections::BTreeMap<u32, (u32, u32)> = std::collections::BTreeMap::new();
    for id in book.keys().filter_map(|k| u32::try_from(*k).ok()) {
        let spell = Spell::new(w, id, false);
        if !spell.is_beneficial()
            || spell.is_self_targeted()
            || spell.is_item_targeted_enchantment()
            || spell.is_fellowship_spell()
            || spell.meta_spell_type() != SpellType::Enchantment
            || !matches!(
                spell.school(),
                MagicSchool::CreatureEnchantment | MagicSchool::LifeMagic
            )
        {
            continue;
        }
        let category = spell.stacking_category().0;
        let power = spell.power();
        if best.get(&category).is_none_or(|(_, bp)| power > *bp) {
            best.insert(category, (id, power));
        }
    }
    best.values().map(|(id, _)| *id).collect()
}

/// Whether `target` lacks `spell`: nothing of its kind, something weaker, or little time left.
#[must_use]
pub fn lacks(w: &World, target: ObjectGuid, spell: u32) -> bool {
    let s = Spell::new(w, spell, false);
    let held = enchantment_manager::get_enchantments_category(w, target, s.stacking_category());
    !held.iter().any(|e| {
        // The registry counts an enchantment's start time down from 0 as it runs.
        let left = if e.duration < 0.0 {
            f64::INFINITY
        } else {
            e.duration + e.start_time
        };
        e.power_level >= s.power() && left > RENEW_UNDER
    })
}

/// Whether `target` wants `spell`: a skill's buff only for a skill it trains; any other buff
/// (attributes, vitals, protections, regeneration) always.
#[must_use]
pub fn wanted(w: &World, target: ObjectGuid, spell: u32) -> bool {
    // The stat a buff raises is in the spell's database row.
    let s = Spell::new(w, spell, true);
    if s.not_found() {
        return true;
    }
    if s.stat_mod_type().0 & EnchantmentTypeFlags::Skill.0 == 0 {
        return true;
    }
    let skill = Skill(i32::try_from(s.stat_mod_key()).unwrap_or(-1));
    w.objects
        .get(target)
        .and_then(|o| o.biota.properties_skill.as_ref())
        .and_then(|k| k.get(&skill))
        .is_some_and(|k| {
            matches!(
                k.sac,
                SkillAdvancementClass::Trained | SkillAdvancementClass::Specialized
            )
        })
}

/// How much `target` would want `spell`: a buff for a skill it specializes most, then a skill it
/// trains, then an attribute, then anything else.
fn worth(w: &World, target: ObjectGuid, spell: u32) -> f32 {
    let s = Spell::new(w, spell, true);
    if s.not_found() {
        return 1.0;
    }
    let flags = s.stat_mod_type().0;
    if flags & EnchantmentTypeFlags::Skill.0 != 0 {
        let skill = Skill(i32::try_from(s.stat_mod_key()).unwrap_or(-1));
        let sac = w
            .objects
            .get(target)
            .and_then(|o| o.biota.properties_skill.as_ref())
            .and_then(|k| k.get(&skill))
            .map(|k| k.sac);
        return if sac == Some(SkillAdvancementClass::Specialized) {
            4.0
        } else {
            3.0
        };
    }
    if flags & EnchantmentTypeFlags::Attribute.0 != 0 {
        return 2.0;
    }
    1.0
}

/// The buffs of `left` a buffer gives `target` this round: the five it wants most, a little at
/// random among equals.
fn round_of(w: &mut World, target: ObjectGuid, left: Vec<u32>) -> Vec<u32> {
    let mut scored: Vec<(f32, u32)> = left
        .into_iter()
        .map(|s| (worth(w, target, s) + w.ai_players.unit() * 0.9, s))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().take(ROUND).map(|(_, s)| s).collect()
}

/// A town AI Player's buffing: carry on with a player, or look for one. Answers whether it is
/// buffing (and so busy).
pub fn live(w: &mut World, id: u32, p: ObjectGuid, now: f64) -> bool {
    let Some(bot) = w.ai_players.bots.get(&id).cloned() else {
        return false;
    };
    if let Some(mut b) = bot.buffing {
        carry_on(w, id, p, &mut b, now);
        return true;
    }
    if now < bot.next_buff_look {
        return false;
    }
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.next_buff_look = now + LOOK_EVERY;
    }
    // Casting needs a wand, staff or orb in hand.
    let buffs = if creature_equipment::get_equipped_wand(w, p).is_some() {
        buffs_of(w, p)
    } else {
        Vec::new()
    };
    if buffs.is_empty() {
        // No buffs to give: look again much later.
        if let Some(b) = w.ai_players.bots.get_mut(&id) {
            b.next_buff_look = now + 60.0;
        }
        return false;
    }
    let Some((target, left)) = someone(w, id, p, &buffs, now) else {
        return false;
    };
    let left = round_of(w, target, left);
    w.ai_players.buffed.insert(target.full(), now + AGAIN_AFTER);
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.sitting = false;
        b.walk = None;
        b.buffing = Some(Buffing {
            target,
            left,
            next_cast: now,
            started: now,
            cast: 0,
            force: false,
        });
    }
    true
}

/// The nearest real player within reach whom no buffer is buffing, not buffed lately, who lacks
/// some of `buffs`; with the ones they lack.
fn someone(
    w: &World,
    id: u32,
    p: ObjectGuid,
    buffs: &[u32],
    now: f64,
) -> Option<(ObjectGuid, Vec<u32>)> {
    let at = super::map_coords(&w.objects.get(p)?.location()?);
    let taken: Vec<ObjectGuid> = w
        .ai_players
        .bots
        .iter()
        .filter(|(other, _)| **other != id)
        .filter_map(|(_, b)| b.buffing.as_ref().map(|x| x.target))
        .collect();
    let mut best: Option<(ObjectGuid, Vec<u32>, f64)> = None;
    for g in super::real_players_online(w) {
        if taken.contains(&g)
            || w.ai_players
                .buffed
                .get(&g.full())
                .is_some_and(|until| *until > now)
        {
            continue;
        }
        let Some(o) = w.objects.get(g) else { continue };
        if monster_combat::is_dead(o) || o.wo.world_object.teleporting {
            continue;
        }
        let Some(pos) = o.location() else { continue };
        if pos.indoors() {
            continue;
        }
        let d = super::distance_m(at, super::map_coords(&pos));
        if d > NOTICE || best.as_ref().is_some_and(|(_, _, bd)| d >= *bd) {
            continue;
        }
        let left: Vec<u32> = buffs
            .iter()
            .copied()
            .filter(|s| wanted(w, g, *s) && lacks(w, g, *s))
            .collect();
        if !left.is_empty() {
            best = Some((g, left, d));
        }
    }
    best.map(|(g, left, _)| (g, left))
}

/// Next step with a player: close in, ready magic, cast the next buff, or finish.
fn carry_on(w: &mut World, id: u32, p: ObjectGuid, b: &mut Buffing, now: f64) {
    let target = b.target;
    let apart = super::body_distance(w, p, target);
    let gone = apart.is_none()
        || w.objects
            .get(target)
            .is_none_or(|o| monster_combat::is_dead(o) || o.wo.world_object.teleporting);
    let far = apart.is_some_and(|d| d > NOTICE * 1.5);
    if gone || far || b.left.is_empty() || now - b.started > GIVE_UP_AFTER {
        if b.cast > 0 {
            let whom = super::journal::who(w, target);
            super::journal::note(
                w,
                id,
                super::journal::Event::Cast {
                    whom,
                    count: b.cast,
                    heal: b.force,
                },
            );
        }
        finish(w, id, p);
        return;
    }
    #[allow(clippy::cast_possible_truncation)]
    let d = apart.unwrap_or_default() as f32;
    if d > CAST_RANGE {
        let town = w
            .ai_players
            .bots
            .get(&id)
            .is_some_and(|x| x.hunt.is_none() && x.fellow.is_none());
        if town {
            walk::walk_up_to(w, id, p, target, CAST_RANGE * 0.7, now);
        } else {
            walk::close_in(w, id, p, target, CAST_RANGE * 0.7, now);
        }
        set(w, id, b.clone());
        return;
    }
    walk::halt_here(w, id, p);
    if creature_combat::combat_mode(w, p) != CombatMode::Magic {
        player_combat::handle_action_change_combat_mode(w, p, CombatMode::Magic, false, None);
        b.next_cast = now + 1.5;
        set(w, id, b.clone());
        return;
    }
    if now < b.next_cast || player_magic::is_busy(w, p) {
        set(w, id, b.clone());
        return;
    }
    // The next buff the player still lacks.
    while let Some(spell) = b.left.first().copied() {
        b.left.remove(0);
        if b.force || lacks(w, target, spell) {
            player_magic::handle_action_cast_targeted_spell(w, p, target.full(), spell, None);
            b.cast += 1;
            w.ai_players.buffs_cast += 1;
            b.next_cast = now + CAST_EVERY;
            break;
        }
    }
    set(w, id, b.clone());
}

/// The `n` of `spells` `target` wants most, best first.
#[must_use]
pub fn most_wanted(w: &World, target: ObjectGuid, spells: Vec<u32>, n: usize) -> Vec<u32> {
    let mut scored: Vec<(f32, u32)> = spells
        .into_iter()
        .map(|s| (worth(w, target, s), s))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(n).map(|(_, s)| s).collect()
}

/// An AI Player told to cast `spells` on `target` (a buff round, or `force`d, a heal): it goes
/// about it now, as a buffer does, if it holds a caster.
pub fn order(w: &mut World, id: u32, target: ObjectGuid, spells: Vec<u32>, force: bool, now: f64) {
    let p = ObjectGuid::new(id);
    if creature_equipment::get_equipped_wand(w, p).is_none() || spells.is_empty() {
        return;
    }
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.sitting = false;
        b.hold_until = 0.0;
        b.buffing = Some(Buffing {
            target,
            left: spells,
            next_cast: now,
            started: now,
            cast: 0,
            force,
        });
    }
}

/// The buffs AI Player `id` would give `target` when asked: `""` the five they want most, `all`
/// every one they lack, else those whose names hold the asked words.
#[must_use]
pub fn chosen(w: &mut World, id: u32, target: ObjectGuid, asked: &str) -> Vec<u32> {
    let p = ObjectGuid::new(id);
    let left: Vec<u32> = buffs_of(w, p)
        .into_iter()
        .filter(|s| wanted(w, target, *s) && lacks(w, target, *s))
        .collect();
    let asked = asked.to_lowercase();
    if asked.is_empty() {
        return round_of(w, target, left);
    }
    if asked == "all" {
        return left;
    }
    let words: Vec<&str> = asked
        .split(|c: char| !c.is_alphanumeric())
        .filter(|x| x.len() > 2)
        .collect();
    left.into_iter()
        .filter(|s| {
            let name = Spell::new(w, *s, false).name().to_lowercase();
            words.iter().any(|word| name.contains(word))
        })
        .collect()
}

/// An AI Player's buffing carries on, if it is buffing: answers whether it is.
pub fn tend(w: &mut World, id: u32, p: ObjectGuid, now: f64) -> bool {
    let Some(mut b) = w.ai_players.bots.get(&id).and_then(|x| x.buffing.clone()) else {
        return false;
    };
    carry_on(w, id, p, &mut b, now);
    true
}

fn set(w: &mut World, id: u32, b: Buffing) {
    if let Some(bot) = w.ai_players.bots.get_mut(&id) {
        bot.buffing = Some(b);
    }
}

/// Done with a player: back to peace.
fn finish(w: &mut World, id: u32, p: ObjectGuid) {
    if let Some(bot) = w.ai_players.bots.get_mut(&id) {
        bot.buffing = None;
    }
    walk::halt_here(w, id, p);
    if creature_combat::combat_mode(w, p) != CombatMode::NonCombat {
        player_combat::handle_action_change_combat_mode(w, p, CombatMode::NonCombat, false, None);
    }
}

// ---------------------------------------------------------------- Advocates

/// Metres from an Advocate within which it buffs a player and the fellows standing round them.
pub const ADVOCATE_REACH: f64 = 20.0;
/// Town levels under which an Advocate gives level 5, then level 6 buffs; level 7 from there.
const STARTER_UNDER: u32 = 15;
const ADVANCED_UNDER: u32 = 40;
/// Seconds an Advocate's buff lasts at least.
const LASTS_AT_LEAST: f64 = 1800.0;

/// The spell level Advocate `id` buffs with: 5 in a starter town, 6 in others, 7 in the hardest,
/// held to `advocate_max_buff_level` and to the levels this world's spells have; 0 for none.
pub fn advocate_level(w: &mut World, id: u32) -> u32 {
    let most = super::max_buff_level(w);
    let Some(town) = w
        .ai_players
        .bots
        .get(&id)
        .filter(|b| b.advocate)
        .map(|b| b.town)
    else {
        return 0;
    };
    if most == 0 {
        return 0;
    }
    let level = tier(super::levels::town_level(w, town));
    (1..=level.min(most))
        .rev()
        .find(|l| !advocate_buffs(w, *l).is_empty())
        .unwrap_or(0)
}

/// The spell level an Advocate in a town of level `town_level` buffs with.
#[must_use]
pub const fn tier(town_level: u32) -> u32 {
    if town_level < STARTER_UNDER {
        5
    } else if town_level < ADVANCED_UNDER {
        6
    } else {
        7
    }
}

/// Where an Advocate's buff goes: on the player, on them for what they wield (a later era's
/// weapon aura), on their weapon or caster, or on their shield.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Onto {
    Body,
    Wielder,
    Weapon,
    Shield,
}

/// Where lasting buff `spell` goes, if it is one an Advocate gives.
fn onto(spell: &Spell) -> Option<Onto> {
    // Not a short special one either (Virindi Whisper's minute).
    if !spell.is_beneficial()
        || spell.is_fellowship_spell()
        || spell.meta_spell_type() != SpellType::Enchantment
        || spell.duration() < LASTS_AT_LEAST
    {
        return None;
    }
    let wielded = ItemType::MeleeWeapon.0 | ItemType::MissileWeapon.0 | ItemType::Caster.0;
    match spell.school() {
        MagicSchool::CreatureEnchantment | MagicSchool::LifeMagic
            if !spell.is_self_targeted() && !spell.is_item_targeted_enchantment() =>
        {
            Some(Onto::Body)
        }
        MagicSchool::ItemEnchantment if spell.is_impen_bane_type() => Some(Onto::Shield),
        MagicSchool::ItemEnchantment
            if spell.non_component_target_type() == ItemType::Creature
                && !spell.is_self_targeted() =>
        {
            Some(Onto::Wielder)
        }
        MagicSchool::ItemEnchantment if spell.non_component_target_type().0 & wielded != 0 => {
            Some(Onto::Weapon)
        }
        _ => None,
    }
}

/// The buffs of spell level `level` an Advocate gives: one of each kind the ordinary level 5
/// buffs have (`Strength Other V`, `Blood Drinker V`), the plainest of that kind at that level;
/// none past 7.
pub fn advocate_buffs(w: &mut World, level: u32) -> Vec<u32> {
    if let Some(known) = w.ai_players.advocate_buffs.get(&level) {
        return known.clone();
    }
    if level == 0 || level > 7 {
        return Vec::new();
    }
    let table = crate::entity::spell_formula::spell_table(w);
    let known: Vec<(u32, bool)> = crate::world_objects::player_allowed_spell_id::PLAYER_SPELL_TABLE
        .into_iter()
        .filter_map(|id| Some((id, table.spells.get(&id)?.name.ends_with(" V"))))
        .collect();
    let spells: Vec<(u32, bool, Spell)> = known
        .into_iter()
        .map(|(id, plain)| (id, plain, Spell::new(w, id, false)))
        .filter(|(_, _, s)| onto(s).is_some())
        .collect();
    let kinds: std::collections::BTreeSet<u32> = spells
        .iter()
        .filter(|(_, plain, s)| *plain && s.level() == 5)
        .map(|(_, _, s)| s.stacking_category().0)
        .collect();
    // The weakest of a kind at a level is its ordinary spell; quest ones (an Aegis) run stronger.
    let mut best: std::collections::BTreeMap<u32, (u32, u32)> = std::collections::BTreeMap::new();
    for (id, _, spell) in spells.iter().filter(|(_, _, s)| s.level() == level) {
        let kind = spell.stacking_category().0;
        if kinds.contains(&kind) && best.get(&kind).is_none_or(|(_, bp)| spell.power() < *bp) {
            best.insert(kind, (*id, spell.power()));
        }
    }
    let out: Vec<u32> = best.values().map(|(id, _)| *id).collect();
    w.ai_players.advocate_buffs.insert(level, out.clone());
    out
}

/// The Advocate buffs `target` would get, each with what it goes on: those for skills it trains
/// and buffs for the weapon or caster and shield it holds, that it lacks; all of them for `""`
/// or `all`, else those whose names hold the asked words.
pub fn advocate_offer(
    w: &mut World,
    id: u32,
    target: ObjectGuid,
    asked: &str,
) -> Vec<(u32, ObjectGuid)> {
    let level = advocate_level(w, id);
    let weapon = creature_equipment::get_equipped_main_hand(w, target);
    let shield = creature_equipment::get_equipped_shield(w, target);
    let fits = |w: &World, item: ObjectGuid, s: &Spell| {
        w.objects.get(item).is_some_and(|o| {
            o.item_type().0 & s.non_component_target_type().0 != 0
                && crate::world_objects::world_object_weapon::is_enchantable(o)
        })
    };
    let mut out = Vec::new();
    let all = advocate_buffs(w, level);
    for spell in named_in(w, all, asked) {
        let s = Spell::new(w, spell, false);
        let on = match onto(&s) {
            Some(Onto::Body) => wanted(w, target, spell).then_some(target),
            Some(Onto::Wielder) => weapon.map(|_| target),
            Some(Onto::Weapon) => weapon.filter(|i| fits(w, *i, &s)),
            Some(Onto::Shield) => shield.filter(|i| fits(w, *i, &s)),
            None => None,
        };
        if let Some(on) = on.filter(|on| lacks(w, *on, spell)) {
            out.push((spell, on));
        }
    }
    out
}

/// Those of `spells` whose names hold the words of `asked`; all of them for `""` or `all`.
pub fn named_in(w: &World, spells: Vec<u32>, asked: &str) -> Vec<u32> {
    let asked = asked.to_lowercase();
    let words: Vec<&str> = asked
        .split(|c: char| !c.is_alphanumeric())
        .filter(|x| x.len() > 2 && !matches!(*x, "all" | "buff" | "buffs" | "please"))
        .collect();
    if words.is_empty() {
        return spells;
    }
    spells
        .into_iter()
        .filter(|s| {
            let name = Spell::new(w, *s, false).name().to_lowercase();
            words.iter().any(|word| name.contains(word))
        })
        .collect()
}

/// Whom Advocate `id` buffs for `target`: them and every fellow of theirs, AI Players too, those
/// within reach first, then those too far. None unless a real player is among them.
#[must_use]
pub fn advocate_group(
    w: &World,
    id: u32,
    target: ObjectGuid,
) -> (Vec<ObjectGuid>, Vec<ObjectGuid>) {
    let p = ObjectGuid::new(id);
    let mut all = vec![target];
    if let Some(fs) = crate::world_objects::player_fellowship::fellowship(w, target) {
        for g in crate::entity::fellowship::get_fellowship_members_read_only(w, &fs) {
            if g != p && !all.contains(&g) {
                all.push(g);
            }
        }
    }
    let online =
        |g: ObjectGuid| crate::managers::player_manager::get_online_player(w, g.full()).is_some();
    if !all
        .iter()
        .any(|g| online(*g) && !super::is_ai_player(w, g.full()))
    {
        return (Vec::new(), Vec::new());
    }
    let (mut near, mut far) = (Vec::new(), Vec::new());
    for g in all {
        let here = online(g)
            && w.objects
                .get(g)
                .is_some_and(|o| !monster_combat::is_dead(o) && !o.wo.world_object.teleporting);
        if !here {
            continue;
        }
        if super::body_distance(w, p, g).is_some_and(|d| d <= ADVOCATE_REACH) {
            near.push(g);
        } else {
            far.push(g);
        }
    }
    (near, far)
}

/// What an Advocate's `buff` did: the buffs given, those who got any, how many were within reach,
/// and those too far.
#[derive(Debug, Default)]
pub struct Given {
    pub count: usize,
    pub whom: Vec<ObjectGuid>,
    pub near: usize,
    pub far: Vec<ObjectGuid>,
}

/// Advocate `id` buffs `target` and every fellow of theirs within reach of it, and the weapon and
/// shield each holds, as the server's buff command does: each spell goes on at once, without a
/// cast, on everyone who lacks it.
pub fn from_advocate(w: &mut World, id: u32, target: ObjectGuid, asked: &str) -> Given {
    let p = ObjectGuid::new(id);
    let (near, far) = advocate_group(w, id, target);
    let within = near.len();
    let offers: Vec<(ObjectGuid, Vec<(u32, ObjectGuid)>)> = near
        .into_iter()
        .map(|g| (g, advocate_offer(w, id, g, asked)))
        .collect();
    let mut spells: Vec<u32> = offers
        .iter()
        .flat_map(|(_, o)| o.iter().map(|(s, _)| *s))
        .collect();
    spells.sort_unstable();
    spells.dedup();
    let mut got: Vec<(ObjectGuid, u32, Vec<_>)> = Vec::new();
    for one in spells {
        let spell = Spell::new(w, one, true);
        if spell.not_found() {
            continue;
        }
        for (g, offer) in &offers {
            for &(_, on) in offer.iter().filter(|(s, _)| *s == one) {
                crate::world_objects::player_spells::create_enchantment_silent(w, p, &spell, on);
                let i = got.iter().position(|(x, ..)| x == g).unwrap_or_else(|| {
                    got.push((*g, 0, Vec::new()));
                    got.len() - 1
                });
                got[i].1 += 1;
                if !got[i].2.contains(&spell.target_effect()) {
                    got[i].2.push(spell.target_effect());
                }
            }
        }
    }
    let mut out = Given {
        near: within,
        far,
        ..Given::default()
    };
    for (g, count, effects) in got {
        let shown: Vec<_> = effects
            .into_iter()
            .map(|e| {
                crate::network::game_messages::messages::game_message_script::game_message_script(
                    g, e, 1.0,
                )
            })
            .collect();
        let _ =
            crate::world_objects::world_object_networking::enqueue_broadcast(w, g, true, &shown);
        w.ai_players.buffs_cast += u64::from(count);
        let whom = super::journal::who(w, g);
        super::journal::note(
            w,
            id,
            super::journal::Event::Cast {
                whom,
                count,
                heal: false,
            },
        );
        out.count += usize::try_from(count).unwrap_or(0);
        out.whom.push(g);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::tier;

    #[test]
    fn advocate_buffs_are_level_5_in_starter_towns_6_in_others_7_in_the_hardest() {
        assert_eq!(tier(1), 5);
        assert_eq!(tier(14), 5);
        assert_eq!(tier(15), 6);
        assert_eq!(tier(39), 6);
        assert_eq!(tier(40), 7);
        assert_eq!(tier(70), 7);
    }
}
