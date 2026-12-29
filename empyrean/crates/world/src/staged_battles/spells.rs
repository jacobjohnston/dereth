//! What a battle's faux players cast: every element and shape of war and void magic they can
//! manage, one after another, with buffs, heals and debuffs between.

use std::collections::BTreeMap;
use std::sync::Arc;

use empyrean_entity::enums::{MagicSchool, SkillAdvancementClass, SpellType};
use empyrean_entity::ObjectGuid;

use super::Draw;
use crate::entity::spell::Spell;
use crate::entity::spell_projectile_type::ProjectileSpellType;
use crate::world_objects::player_allowed_spell_id::PLAYER_SPELL_TABLE;
use crate::world_objects::skill_check::get_magic_skill_chance;
use crate::world_objects::spell_projectile::get_projectile_spell_type;
use crate::World;

/// The longest reach, in meters, of a spell meant for a fight: fireworks reach farther.
const FARTHEST: f32 = 40.0;
/// How often a faux player must manage a spell to cast it.
const CASTS: f64 = 0.55;
/// The hardest a spell may be to cast.
const HARDEST: u32 = 400;

/// What a spell is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Use {
    Attack(Shape),
    Debuff,
    BuffSelf,
    BuffOther,
    Heal,
}

/// How an attack flies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shape {
    Bolt,
    Arc,
    Streak,
    Volley,
    Blast,
    Wall,
    Ring,
    Strike,
}

impl Shape {
    fn of(kind: ProjectileSpellType) -> Option<Self> {
        Some(match kind {
            ProjectileSpellType::Bolt => Self::Bolt,
            ProjectileSpellType::Arc => Self::Arc,
            ProjectileSpellType::Streak => Self::Streak,
            ProjectileSpellType::Volley => Self::Volley,
            ProjectileSpellType::Blast => Self::Blast,
            ProjectileSpellType::Wall => Self::Wall,
            ProjectileSpellType::Ring => Self::Ring,
            ProjectileSpellType::Strike => Self::Strike,
            _ => return None,
        })
    }
}

impl Use {
    /// What the status calls it.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Attack(Shape::Bolt) => "bolts",
            Self::Attack(Shape::Arc) => "arcs",
            Self::Attack(Shape::Streak) => "streaks",
            Self::Attack(Shape::Volley) => "volleys",
            Self::Attack(Shape::Blast) => "blasts",
            Self::Attack(Shape::Wall) => "walls",
            Self::Attack(Shape::Ring) => "rings",
            Self::Attack(Shape::Strike) => "strikes",
            Self::Debuff => "debuffs",
            Self::BuffSelf | Self::BuffOther => "buffs",
            Self::Heal => "heals",
        }
    }
}

/// A spell a faux player may cast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub id: u32,
    pub used: Use,
    /// Whether it is cast at no target.
    pub untargeted: bool,
    school: MagicSchool,
    power: u32,
    /// What it does: the element of an attack, else its category. Of two alike the better is cast.
    does: u32,
}

/// Every spell of the world's a faux player could cast in a battle.
#[must_use]
pub fn pool(w: &World) -> Arc<Vec<Known>> {
    let known = PLAYER_SPELL_TABLE.iter().filter_map(|&id| read(w, id));
    Arc::new(known.collect())
}

fn read(w: &World, id: u32) -> Option<Known> {
    let spell = Spell::new(w, id, true);
    if spell.not_found() || spell.power() > HARDEST || spell.is_fellowship_spell() {
        return None;
    }
    let school = spell.school();
    let aimed = spell.is_self_targeted();
    let (used, does) = if spell.is_projectile() {
        if ![MagicSchool::WarMagic, MagicSchool::VoidMagic].contains(&school)
            || spell.base_range_constant() > FARTHEST
        {
            return None;
        }
        let shape = Shape::of(get_projectile_spell_type(w, id))?;
        (
            Use::Attack(shape),
            u32::try_from(spell.damage_type().0).unwrap_or(0),
        )
    } else {
        if ![MagicSchool::LifeMagic, MagicSchool::CreatureEnchantment].contains(&school) {
            return None;
        }
        let used = match spell.meta_spell_type() {
            SpellType::Enchantment if spell.is_harmful() => Use::Debuff,
            SpellType::Enchantment if aimed => Use::BuffSelf,
            SpellType::Enchantment => Use::BuffOther,
            SpellType::Boost if spell.is_beneficial() && !aimed => Use::Heal,
            _ => return None,
        };
        (used, spell.category().0)
    };
    Some(Known {
        id,
        used,
        untargeted: aimed || used == Use::Attack(Shape::Ring),
        school,
        power: spell.power(),
        does,
    })
}

/// What faux player `p` casts of `pool`: the best of each kind in the schools it trains that it
/// casts more often than not.
pub fn arsenal(w: &mut World, p: ObjectGuid, pool: &[Known]) -> Arc<Vec<Known>> {
    let schools = [
        MagicSchool::WarMagic,
        MagicSchool::VoidMagic,
        MagicSchool::LifeMagic,
        MagicSchool::CreatureEnchantment,
    ];
    let skills = schools.map(|school| {
        let skill = w
            .objects
            .get_mut(p)
            .and_then(|o| o.get_creature_skill_school(school));
        let trained = skill
            .zip(w.objects.get(p))
            .is_some_and(|(s, o)| s.advancement_class(o) >= SkillAdvancementClass::Trained);
        match skill {
            Some(s) if trained => i32::try_from(s.current(w, p)).unwrap_or(i32::MAX),
            _ => 0,
        }
    });
    let mut best: BTreeMap<(Use, i32, u32), Known> = BTreeMap::new();
    for k in pool {
        let Some(i) = schools.iter().position(|s| *s == k.school) else {
            continue;
        };
        let power = i32::try_from(k.power).unwrap_or(i32::MAX);
        if skills[i] < power - 50 || get_magic_skill_chance(skills[i], power) < CASTS {
            continue;
        }
        let held = best.entry((k.used, k.school.0, k.does)).or_insert(*k);
        if k.power > held.power {
            *held = *k;
        }
    }
    log::debug!(
        "Staged battles: skills {skills:?} cast {} spells",
        best.len()
    );
    Arc::new(best.into_values().collect())
}

/// Puts `spells` in faux player `p`'s spell book.
pub fn learn(w: &mut World, p: ObjectGuid, spells: &[Known]) {
    let Some(o) = w.objects.get_mut(p) else {
        return;
    };
    // No faux player is short of components.
    o.set_property(
        empyrean_entity::enums::PropertyBool::SpellComponentsRequired,
        false,
    );
    o.set_safe_spell_components(true);
    let book = o
        .biota
        .properties_spell_book
        .get_or_insert_with(Default::default);
    for k in spells {
        if let Ok(id) = i32::try_from(k.id) {
            book.insert(id, 2.0);
        }
    }
}

/// The order one faux player casts in: each deck is gone through, shuffled, before any of it
/// comes again.
#[derive(Debug, Clone, Default)]
pub struct Rotation {
    decks: BTreeMap<u8, Vec<Known>>,
}

/// What there is to cast at.
#[derive(Debug, Clone, Copy)]
pub struct Chance {
    /// Meters to the monster it fights.
    pub reach: f32,
    /// Whether a friend is badly hurt.
    pub hurt: bool,
}

/// Meters within which a ring reaches its monster.
const RING: f32 = 7.0;
/// Of a hundred casts, how many are buffs, how many debuffs, and how many heals while a friend is
/// badly hurt; the rest are attacks.
const BUFFS: usize = 12;
const DEBUFFS: usize = 14;
const HEALS: usize = 14;

impl Rotation {
    /// The next spell of `arsenal` to cast. A ring waits for a monster close by.
    pub fn next(&mut self, arsenal: &[Known], chance: Chance, draw: &mut Draw) -> Option<Known> {
        let roll = draw.below(100);
        let deck = if roll < BUFFS {
            1
        } else if roll < BUFFS + DEBUFFS {
            2
        } else if chance.hurt && roll < BUFFS + DEBUFFS + HEALS {
            0
        } else {
            3
        };
        self.draw_from(deck, arsenal, chance, draw)
            .or_else(|| self.draw_from(3, arsenal, chance, draw))
    }

    fn draw_from(
        &mut self,
        deck: u8,
        arsenal: &[Known],
        chance: Chance,
        draw: &mut Draw,
    ) -> Option<Known> {
        let of = |k: &Known| match k.used {
            Use::Heal => 0,
            Use::BuffSelf | Use::BuffOther => 1,
            Use::Debuff => 2,
            Use::Attack(_) => 3,
        };
        let held = self.decks.entry(deck).or_default();
        let fits = |k: &Known| k.used != Use::Attack(Shape::Ring) || chance.reach <= RING;
        if !held.iter().any(fits) {
            // Gone through but for the rings still waiting.
            let mut fresh: Vec<Known> = arsenal
                .iter()
                .filter(|k| of(k) == deck && !held.contains(k))
                .copied()
                .collect();
            draw.shuffle(&mut fresh);
            held.splice(0..0, fresh);
        }
        let i = held.iter().rposition(fits)?;
        Some(held.remove(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(id: u32, used: Use) -> Known {
        Known {
            id,
            used,
            untargeted: false,
            school: MagicSchool::WarMagic,
            power: 1,
            does: id,
        }
    }

    #[test]
    fn every_attack_is_cast_before_any_comes_again_and_rings_wait_for_someone_near() {
        let mut arsenal: Vec<Known> = (0..20)
            .map(|i| known(i, Use::Attack(Shape::Bolt)))
            .collect();
        arsenal.push(known(99, Use::Attack(Shape::Ring)));
        let mut draw = Draw::new(5);
        let mut rotation = Rotation::default();
        let far = Chance {
            reach: 25.0,
            hurt: false,
        };
        for _ in 0..3 {
            let mut cast: Vec<u32> = (0..20)
                .map(|_| rotation.next(&arsenal, far, &mut draw).unwrap().id)
                .collect();
            cast.sort_unstable();
            assert_eq!(cast, (0..20).collect::<Vec<_>>());
        }
        let near = Chance { reach: 3.0, ..far };
        assert_eq!(rotation.next(&arsenal, near, &mut draw).unwrap().id, 99);
    }

    #[test]
    fn the_same_seed_casts_the_same_spells() {
        let arsenal: Vec<Known> = (0..30)
            .map(|i| {
                known(
                    i,
                    match i % 4 {
                        0 => Use::BuffOther,
                        1 => Use::Debuff,
                        2 => Use::Heal,
                        _ => Use::Attack(Shape::Arc),
                    },
                )
            })
            .collect();
        let cast = |seed: u64| -> Vec<u32> {
            let (mut draw, mut rotation) = (Draw::new(seed), Rotation::default());
            let chance = Chance {
                reach: 20.0,
                hurt: true,
            };
            (0..60)
                .map(|_| rotation.next(&arsenal, chance, &mut draw).unwrap().id)
                .collect()
        };
        assert_eq!(cast(7), cast(7));
        assert_ne!(cast(7), cast(8));
    }
}
