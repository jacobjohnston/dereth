//! The speaker's dossier: what every AI Player knows of whoever speaks to it, in sections sent
//! when they change (`them`, `them.now`, `them.ties`, `them.gear`, `them.quests`). Values are
//! unbuffed and rounded so a section only changes when something worth telling does.
//!
//! Left out to keep it short: armor, inventory and coin (long, and rarely what is asked);
//! buffs (`can` gives those the AI Player could cast that they lack); untrained skills, titles,
//! augmentations, luminance and vassals; quests past the newest [`QUESTS_SHOWN`].

use empyrean_entity::enums::{
    PropertyAttribute, PropertyInstanceId, PropertyInt, PropertyInt64, Skill, SkillAdvancementClass,
};
use empyrean_entity::{ObjectGuid, Position};

use super::situation::{coords, heritage};
use super::{hunt, towns};
use crate::world_objects::entity::creature_attribute::CreatureAttribute;
use crate::world_objects::world_object_networking::shims;
use crate::World;

/// Quest registry entries named, the newest.
const QUESTS_SHOWN: usize = 20;
/// Fellows named.
const FELLOWS_SHOWN: usize = 6;
/// Metres from a town's centre that count as in it.
const IN_TOWN: f64 = 250.0;

fn name(w: &World, g: ObjectGuid) -> String {
    super::name_of(w, g).unwrap_or_default()
}

/// `them`: name, level, heritage, gender, base attributes and trained and specialized skills.
pub fn sheet(w: &mut World, g: ObjectGuid) -> String {
    let Some(o) = w.objects.get(g) else {
        return "unknown".to_owned();
    };
    let level = o.level().unwrap_or(1);
    let heritage = heritage(o.get_property(PropertyInt::HeritageGroup).unwrap_or(0));
    let gender = if o.get_property(PropertyInt::Gender) == Some(2) {
        "woman"
    } else {
        "man"
    };
    let has = |a| {
        o.biota
            .properties_attribute
            .as_ref()
            .is_some_and(|d| d.contains_key(&a))
    };
    let attributes: Vec<String> = [
        ("str", PropertyAttribute::Strength),
        ("end", PropertyAttribute::Endurance),
        ("crd", PropertyAttribute::Coordination),
        ("qck", PropertyAttribute::Quickness),
        ("foc", PropertyAttribute::Focus),
        ("slf", PropertyAttribute::Self_),
    ]
    .into_iter()
    .filter(|(_, a)| has(*a))
    .map(|(k, attribute)| format!("{k} {}", CreatureAttribute { attribute }.base(o)))
    .collect();
    let mut out = format!(
        "{}, level {level} {heritage} {gender}; {}",
        name(w, g),
        attributes.join(" ")
    );
    let (spec, trained) = skills(w, g);
    if !spec.is_empty() {
        out.push_str(&format!("; spec {}", spec.join(", ")));
    }
    if !trained.is_empty() {
        out.push_str(&format!("; trained {}", trained.join(", ")));
    }
    out
}

/// Specialized and trained skills at their base values, best first.
fn skills(w: &mut World, g: ObjectGuid) -> (Vec<String>, Vec<String>) {
    let known: Vec<(Skill, bool)> = w
        .objects
        .get(g)
        .and_then(|o| o.biota.properties_skill.as_ref())
        .map(|k| {
            k.iter()
                .filter(|(_, s)| {
                    matches!(
                        s.sac,
                        SkillAdvancementClass::Trained | SkillAdvancementClass::Specialized
                    )
                })
                .map(|(skill, s)| (*skill, s.sac == SkillAdvancementClass::Specialized))
                .collect()
        })
        .unwrap_or_default();
    let mut all: Vec<(bool, u32, String)> = known
        .into_iter()
        .filter_map(|(skill, spec)| {
            let s = w.objects.get_mut(g)?.get_creature_skill(skill, false)?;
            let value = s.base(w, w.objects.get(g)?);
            Some((spec, value, format!("{skill} {value}")))
        })
        .collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    let (spec, trained): (Vec<_>, Vec<_>) = all.into_iter().partition(|(s, ..)| *s);
    let names = |v: Vec<(bool, u32, String)>| v.into_iter().map(|(.., n)| n).collect();
    (names(spec), names(trained))
}

/// `them.now`: vitals, where they are from the AI Player (`from`) and on the map, experience.
pub fn now(w: &mut World, g: ObjectGuid, from: &str) -> String {
    let [h, s, m] = super::situation::vitals(w, g);
    let place = w
        .objects
        .get(g)
        .and_then(|o| o.location())
        .map_or_else(|| "unknown".to_owned(), |at| place(w, &at));
    let (total, unspent) = w.objects.get(g).map_or((0, 0), |o| {
        (
            o.get_property(PropertyInt64::TotalExperience).unwrap_or(0),
            o.get_property(PropertyInt64::AvailableExperience)
                .unwrap_or(0),
        )
    });
    format!(
        "hp {h}% st {s}% mn {m}%; {from}; {place}; xp {} total, {} unspent",
        short(total),
        short(unspent)
    )
}

/// Map coordinates and the nearest town, or a dungeon.
fn place(w: &mut World, at: &Position) -> String {
    if super::journal::place(w, at) == "in a dungeon" {
        return "in a dungeon".to_owned();
    }
    let (ns, ew) = super::map_coords(at);
    let t = towns::get(w, hunt::nearest_town(w, (ns, ew)));
    let d = super::distance_m((ns, ew), (t.ns, t.ew));
    let rel = if d < IN_TOWN {
        format!("in {}", t.name)
    } else {
        #[allow(clippy::cast_possible_truncation)]
        let angle = dereth_primitives::num::math::atan2f((ew - t.ew) as f32, (ns - t.ns) as f32)
            .to_degrees()
            .rem_euclid(360.0);
        const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let point = POINTS[((angle + 22.5) / 45.0) as usize % 8];
        format!("{:.1} km {point} of {}", d / 1000.0, t.name)
    };
    format!("at {}, {rel}", coords(ns, ew))
}

/// A count to two significant figures: `1.2M`, `34k`, `950`.
fn short(n: i64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let f = n.max(0) as f64;
    let two = |x: f64| {
        if x >= 10.0 {
            format!("{x:.0}")
        } else {
            format!("{x:.1}")
        }
    };
    if f >= 1e9 {
        format!("{}B", two(f / 1e9))
    } else if f >= 1e6 {
        format!("{}M", two(f / 1e6))
    } else if f >= 1e3 {
        format!("{}k", two(f / 1e3))
    } else {
        format!("{n}")
    }
}

/// `them.ties`: patron, monarch and fellowship; `none` without any.
pub fn ties(w: &World, g: ObjectGuid) -> String {
    let Some(o) = w.objects.get(g) else {
        return "none".to_owned();
    };
    let mut out = Vec::new();
    let patron = o.get_property(PropertyInstanceId::Patron);
    let monarch = o.get_property(PropertyInstanceId::Monarch);
    if monarch == Some(g.full()) {
        out.push("monarch of their own allegiance".to_owned());
    } else {
        if let Some(p) = patron {
            out.push(format!("patron {}", name(w, ObjectGuid::new(p))));
        }
        if let Some(m) = monarch.filter(|m| Some(*m) != patron) {
            out.push(format!("monarch {}", name(w, ObjectGuid::new(m))));
        }
    }
    if let Some(fs) = crate::world_objects::player_fellowship::fellowship(w, g) {
        let others: Vec<String> =
            crate::entity::fellowship::get_fellowship_members_read_only(w, &fs)
                .into_iter()
                .filter(|m| *m != g)
                .map(|m| name(w, m))
                .collect();
        let shown = others
            .iter()
            .take(FELLOWS_SHOWN)
            .cloned()
            .collect::<Vec<_>>();
        let more = others.len().saturating_sub(FELLOWS_SHOWN);
        out.push(format!(
            "fellowship \"{}\" with {}{}",
            fs.get(w).fellowship_name,
            if shown.is_empty() {
                "no one else".to_owned()
            } else {
                shown.join(", ")
            },
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        ));
    }
    if out.is_empty() {
        "none".to_owned()
    } else {
        out.join("; ")
    }
}

/// `them.gear`: what they wield: weapon, caster, shield; `none` when empty-handed.
pub fn gear(w: &World, g: ObjectGuid) -> String {
    use crate::world_objects::creature_equipment as eq;
    let mut out: Vec<String> = Vec::new();
    for item in [
        eq::get_equipped_weapon(w, g, false),
        eq::get_equipped_wand(w, g),
        eq::get_equipped_shield(w, g),
    ]
    .into_iter()
    .flatten()
    {
        let n = name(w, item);
        if !n.is_empty() && !out.contains(&n) {
            out.push(n);
        }
    }
    if out.is_empty() {
        "none".to_owned()
    } else {
        out.join(", ")
    }
}

/// `them.quests`: the newest of the quest registry, each named as the knowledge base names it
/// where it can, with how often it was done and how long until it can be done again; `none`
/// when empty.
pub fn quests(w: &World, g: ObjectGuid) -> String {
    let Some(mut rows) = w
        .objects
        .get(g)
        .and_then(shims::player_character)
        .map(empyrean_store::models::shard::Character::get_quests)
    else {
        return "none".to_owned();
    };
    if rows.is_empty() {
        return "none".to_owned();
    }
    rows.sort_by(|a, b| {
        b.last_time_completed
            .cmp(&a.last_time_completed)
            .then(a.quest_name.cmp(&b.quest_name))
    });
    let titles = super::wiki::ready(w).map(|i| {
        let mut t: Vec<(String, String)> = i
            .towns
            .values()
            .flat_map(|t| t.quests.iter())
            .map(|q| (squash(&q.title), q.title.clone()))
            .filter(|(k, _)| k.len() >= 5)
            .collect();
        // The longest first, so the most specific title wins.
        t.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
        t
    });
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let now = w.now.unix_time as u32;
    let rate =
        crate::managers::property_manager::get_double(w, "quest_mindelta_rate", 1.0, true).item;
    let total = rows.len();
    let mut said: Vec<String> = Vec::new();
    for r in rows.iter().take(QUESTS_SHOWN) {
        let key = squash(&r.quest_name);
        let title = titles
            .as_ref()
            .and_then(|t| t.iter().find(|(k, _)| key.starts_with(k.as_str())))
            .map_or_else(|| readable(&r.quest_name), |(_, t)| t.clone());
        let mut line = title;
        if r.num_times_completed > 1 {
            line.push_str(&format!(" x{}", r.num_times_completed));
        }
        if let Some(q) = w.content.get_cached_quest(&r.quest_name) {
            if q.max_solves > -1 && r.num_times_completed >= q.max_solves {
                line.push_str(" (done for good)");
            } else {
                let next = r.last_time_completed.saturating_add(min_delta(&q, rate));
                if next > now {
                    line.push_str(&format!(" (again in {})", wait(next - now)));
                }
            }
        }
        said.push(line);
    }
    let more = if total > QUESTS_SHOWN {
        format!(" and {} older", total - QUESTS_SHOWN)
    } else {
        String::new()
    };
    format!("{total}, newest first: {}{more}", said.join("; "))
}

/// Seconds before quest `q` can be done again, scaled by `quest_mindelta_rate` where it may be.
fn min_delta(q: &empyrean_content::models::world::Quest, rate: f64) -> u32 {
    if crate::managers::quest_manager::can_scale_quest_min_delta(q) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let d = (f64::from(q.min_delta) * rate) as u32;
        d
    } else {
        q.min_delta
    }
}

/// The quest registry entries `g` cannot do now (done for good, or not again yet), squashed.
pub fn not_now(w: &World, g: ObjectGuid) -> Vec<String> {
    let Some(rows) = w
        .objects
        .get(g)
        .and_then(shims::player_character)
        .map(empyrean_store::models::shard::Character::get_quests)
    else {
        return Vec::new();
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let now = w.now.unix_time as u32;
    let rate =
        crate::managers::property_manager::get_double(w, "quest_mindelta_rate", 1.0, true).item;
    rows.iter()
        .filter(|r| match w.content.get_cached_quest(&r.quest_name) {
            Some(q) if q.max_solves > -1 && r.num_times_completed >= q.max_solves => true,
            Some(q) => r.last_time_completed.saturating_add(min_delta(&q, rate)) > now,
            None => r.num_times_completed > 0,
        })
        .map(|r| squash(&r.quest_name))
        .collect()
}

/// Lower-case letters and digits only.
pub(super) fn squash(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// A registry key as words: `ArcanumGemPickup_2` as `Arcanum Gem Pickup 2`.
fn readable(key: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in key.chars() {
        let c = if c == '_' || c == '-' { ' ' } else { c };
        let gap = prev.is_some_and(|p| {
            (p.is_ascii_lowercase() && (c.is_ascii_uppercase() || c.is_ascii_digit()))
                || (p.is_ascii_digit() && c.is_ascii_alphabetic())
        });
        if gap {
            out.push(' ');
        }
        out.push(c);
        prev = Some(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Seconds as a coarse wait: `<1h`, `5h`, `3d`.
fn wait(secs: u32) -> String {
    let h = secs / 3600;
    if h == 0 {
        "<1h".to_owned()
    } else if h < 48 {
        format!("{h}h")
    } else {
        format!("{}d", h / 24)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_keys_read_as_words_and_counts_are_short() {
        assert_eq!(readable("ArcanumGemPickup_2"), "Arcanum Gem Pickup 2");
        assert_eq!(readable("stipend0507"), "stipend 0507");
        assert_eq!(short(1_234_567), "1.2M");
        assert_eq!(short(34_000), "34k");
        assert_eq!(short(950), "950");
        assert_eq!(wait(100), "<1h");
        assert_eq!(wait(5 * 3600 + 10), "5h");
        assert_eq!(wait(72 * 3600), "3d");
    }
}
