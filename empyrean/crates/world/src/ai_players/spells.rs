//! The spells players can learn in this world, from its own spell table, found for an Advocate's
//! question so it names only spells that exist: each family (Heal Other I to VII and its
//! Incantation) once, with its school, levels and what it does.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::World;

/// The most families a question is given.
const MOST: usize = 8;
/// Words that make a question about spells but name none.
const GENERIC: [&str; 6] = ["spell", "spells", "cast", "casting", "magic", "enchantment"];
/// Words that make a question one about spells.
const SPELL_WORDS: [&str; 14] = [
    "spell",
    "spells",
    "cast",
    "casting",
    "buff",
    "buffs",
    "heal",
    "magic",
    "enchantment",
    "cantrip",
    "fellowship",
    "bolt",
    "ward",
    "boost",
];

/// One spell family: its name, school, levels and what its first level does.
#[derive(Debug, Clone)]
pub struct Family {
    pub name: String,
    pub school: &'static str,
    pub levels: Vec<String>,
    pub about: String,
    words: Vec<String>,
}

fn school(n: u32) -> &'static str {
    match n {
        1 => "War Magic",
        2 => "Life Magic",
        3 => "Item Enchantment",
        4 => "Creature Enchantment",
        5 => "Void Magic",
        _ => "magic",
    }
}

/// A spell's family and level: `Heal Other VII` is `Heal Other`, `VII`; `Incantation of Heal
/// Other` is `Heal Other`, `Incantation`.
fn family_of(name: &str) -> (String, String) {
    const LEVELS: [&str; 7] = ["I", "II", "III", "IV", "V", "VI", "VII"];
    if let Some(rest) = name.strip_prefix("Incantation of ") {
        return (rest.to_owned(), "Incantation".to_owned());
    }
    if let Some((head, last)) = name.rsplit_once(' ') {
        if LEVELS.contains(&last) {
            return (head.to_owned(), last.to_owned());
        }
    }
    (name.to_owned(), String::new())
}

/// The world's player spells by family, built once.
fn index(w: &mut World) -> Arc<Vec<Family>> {
    if let Some(known) = &w.ai_players.spell_families {
        return Arc::clone(known);
    }
    let table = crate::entity::spell_formula::spell_table(w);
    let mut families: BTreeMap<String, Family> = BTreeMap::new();
    for id in crate::world_objects::player_allowed_spell_id::PLAYER_SPELL_TABLE {
        let Some(s) = table.spells.get(&id) else {
            continue;
        };
        let (name, level) = family_of(&s.name);
        let f = families.entry(name.clone()).or_insert_with(|| Family {
            words: super::wiki::tokens(&name),
            name,
            school: school(s.school),
            levels: Vec::new(),
            about: s.description.clone(),
        });
        if !level.is_empty() && !f.levels.contains(&level) {
            f.levels.push(level);
        }
    }
    let out = Arc::new(families.into_values().collect::<Vec<_>>());
    w.ai_players.spell_families = Some(Arc::clone(&out));
    out
}

/// The `spells` section for question `said`: the families whose names best match its words, or
/// `None` when it isn't about spells.
pub fn section(w: &mut World, said: &str) -> Option<String> {
    let asked = super::wiki::tokens(said);
    if !asked.iter().any(|t| SPELL_WORDS.contains(&t.as_str())) {
        return None;
    }
    // Words every spell question has say nothing of which spell.
    let asked: Vec<String> = asked
        .into_iter()
        .filter(|t| !GENERIC.contains(&t.as_str()))
        .collect();
    let index = index(w);
    let mut scored: Vec<(usize, &Family)> = index
        .iter()
        .map(|f| (f.words.iter().filter(|x| asked.contains(x)).count(), f))
        .filter(|(n, _)| *n > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.name.cmp(&b.1.name)));
    let best = scored.first()?.0;
    let lines: Vec<String> = scored
        .into_iter()
        .take_while(|(n, _)| *n + 1 >= best)
        .take(MOST)
        .map(|(_, f)| {
            let levels = if f.levels.is_empty() {
                String::new()
            } else {
                format!(", {}", f.levels.join("/"))
            };
            let about: String = f.about.chars().take(120).collect();
            format!("{} ({}{levels}): {about}", f.name, f.school)
        })
        .collect();
    Some(format!(
        "these are the game's real spells nearest the question, and the only ones to name: {}",
        lines.join(" | ")
    ))
}
