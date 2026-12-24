//! What an Advocate knows before it is asked: a briefing on the server and the world, the same
//! for every Advocate, and one on its own town, each built once from the world's data and kept.
//! Both are sent as cached `system` blocks, so they must not change: sorted, with no times or
//! counters.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use dereth_primitives::num::math as m;
use empyrean_entity::enums::{
    DestinationType, EmoteCategory, EmoteType, ItemType, PositionType, PropertyBool, PropertyInt,
    PropertyString, WeenieType,
};
use empyrean_entity::Weenie;

use super::{levels, towns};
use crate::World;

/// How the game works, beyond what the world's data says.
const REFERENCE: &str = include_str!("advocate_reference.md");

/// Metres from its post an Advocate knows its townsfolk, and the land round it.
const TOWN_REACH: f32 = 200.0;
const LAND_REACH: f32 = 3000.0;
/// Metres from a town the world briefing lists dungeons and portals out in the land.
const NEAR_TOWN: f32 = 2000.0;
/// Entries kept per list.
const MOST_TOWNSFOLK: usize = 16;
const MOST_LAND_PORTALS: usize = 14;
const MOST_DUNGEONS_PER_TOWN: usize = 3;
/// Characters of a townsperson's opening words.
const LINE: usize = 150;

/// What Advocates have been told, built once.
#[derive(Debug, Default)]
pub struct Knowledge {
    world: Option<Arc<str>>,
    towns: HashMap<usize, Arc<str>>,
    /// Towns whose block has the wiki's quests and dungeons.
    wiki_towns: std::collections::HashSet<usize>,
    portals: Option<Arc<Vec<Spot>>>,
    dungeons: HashMap<u16, bool>,
}

/// A placed object: where (world metres), whether indoors, and its weenie.
#[derive(Debug, Clone)]
pub struct Spot {
    pub at: [f32; 2],
    pub indoors: bool,
    pub weenie: Arc<Weenie>,
}

/// The extra `system` blocks for AI Player `id`: none unless it is an Advocate.
pub fn blocks(w: &mut World, id: u32) -> Vec<Arc<str>> {
    let Some(town) = w
        .ai_players
        .bots
        .get(&id)
        .filter(|b| b.advocate)
        .map(|b| b.town)
    else {
        return Vec::new();
    };
    vec![world(w), town_block(w, town)]
}

// ---------------------------------------------------------------- reading the data

/// A weenie's name.
#[must_use]
pub fn name(wee: &Weenie) -> String {
    wee.properties_string
        .as_ref()
        .and_then(|s| s.get(&PropertyString::Name).cloned())
        .or_else(|| wee.class_name.clone())
        .unwrap_or_default()
}

fn int(wee: &Weenie, p: PropertyInt) -> Option<i32> {
    wee.properties_int.as_ref().and_then(|i| i.get(&p).copied())
}

/// World metres of cell `cell` at `x`, `y` within its landblock.
#[must_use]
pub fn global_of(cell: u32, x: f32, y: f32) -> [f32; 2] {
    #[allow(clippy::cast_precision_loss)]
    let block = |n: u32| (n & 0xFF) as f32 * 192.0;
    [block(cell >> 24) + x, block(cell >> 16) + y]
}

/// Town `town`'s map coordinate in world metres.
#[must_use]
pub fn centre(w: &World, town: usize) -> [f32; 2] {
    let t = towns::get(w, town);
    #[allow(clippy::cast_possible_truncation)]
    let at = [
        ((t.ew + 101.95) * 240.0) as f32,
        ((t.ns + 101.95) * 240.0) as f32,
    ];
    at
}

/// World metres as map coordinates (north, east).
#[must_use]
pub fn map_of(g: [f32; 2]) -> (f64, f64) {
    (
        f64::from(g[1]) / 240.0 - 101.95,
        f64::from(g[0]) / 240.0 - 101.95,
    )
}

fn coords(g: [f32; 2]) -> String {
    let (ns, ew) = map_of(g);
    super::situation::coords(ns, ew)
}

#[must_use]
pub fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    m::hypotf(a[0] - b[0], a[1] - b[1])
}

/// The compass point from `from` to `to`.
#[must_use]
pub fn compass(from: [f32; 2], to: [f32; 2]) -> &'static str {
    const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    let angle = m::atan2f(to[0] - from[0], to[1] - from[1]);
    #[allow(clippy::cast_possible_truncation)]
    let sector = (angle / std::f32::consts::FRAC_PI_4).round() as i32;
    POINTS[usize::try_from(sector.rem_euclid(8)).unwrap_or(0)]
}

/// A distance as said: to 5 m, or in tenths of a kilometre.
#[must_use]
pub fn far(d: f32) -> String {
    if d < 995.0 {
        format!("{} m", (d / 5.0).round() * 5.0)
    } else {
        format!("{:.1} km", d / 1000.0)
    }
}

/// Metres from a statue an indoor spot may be and still be in its base (the town statues' bases
/// hold the Foundry dungeons' portals).
const STATUE_BASE: f32 = 16.0;

/// Where `to` is from `from`: `35 m NE`, and `inside a building` (or a statue's base) when so.
fn bearing(w: &World, from: [f32; 2], to: &Spot) -> String {
    let d = dist(from, to.at);
    let mut s = if d < 8.0 {
        "beside you".to_owned()
    } else {
        format!("{} {}", far(d), compass(from, to.at))
    };
    if to.indoors {
        let statue = spots_near(w, to.at, STATUE_BASE)
            .iter()
            .any(|o| !o.indoors && name(&o.weenie).to_lowercase().contains("statue"));
        s.push_str(if statue {
            ", inside the base of the town statue (walk into the statue's base)"
        } else {
            ", inside a building"
        });
    }
    s
}

/// A portal's level limits as said.
fn limits(wee: &Weenie) -> String {
    let lo = int(wee, PropertyInt::MinLevel).filter(|l| *l > 0);
    let hi = int(wee, PropertyInt::MaxLevel).filter(|l| *l > 0);
    match (lo, hi) {
        (Some(a), Some(b)) => format!("levels {a}-{b}"),
        (Some(a), None) => format!("level {a} and up"),
        (None, Some(b)) => format!("up to level {b}"),
        (None, None) => "any level".to_owned(),
    }
}

/// A portal's level limits after a comma, or nothing when any level may pass.
fn short_limits(wee: &Weenie) -> String {
    match limits(wee).as_str() {
        "any level" => String::new(),
        l => format!(", {l}"),
    }
}

/// Portals nearly every town has, left out of the world briefing's lists.
const COMMON_PORTALS: [&str; 4] = [
    "Meeting Hall Portal",
    "Foundry Portal",
    "Residential Halls Portal",
    "Portal to Town Network",
];

/// The objects placed within `reach` of `at`, nearest first.
pub fn spots_near(w: &World, at: [f32; 2], reach: f32) -> Vec<Spot> {
    #[allow(clippy::cast_possible_truncation)]
    let block = |v: f32| ((v / 192.0).floor() as i32).clamp(0, 0xFF);
    let mut out: Vec<(f32, u32, Spot)> = Vec::new();
    for x in block(at[0] - reach)..=block(at[0] + reach) {
        for y in block(at[1] - reach)..=block(at[1] + reach) {
            let b = u16::try_from((x << 8) | y).unwrap_or(0);
            for i in w.content.get_cached_instances_by_landblock(b).iter() {
                let g = global_of(i.obj_cell_id, i.origin_x, i.origin_y);
                let d = dist(at, g);
                if d > reach {
                    continue;
                }
                let Some(weenie) = w.content.get_cached_weenie(i.weenie_class_id) else {
                    continue;
                };
                out.push((
                    d,
                    i.guid,
                    Spot {
                        at: g,
                        indoors: i.obj_cell_id & 0xFFFF >= 0x100,
                        weenie,
                    },
                ));
            }
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    out.into_iter().map(|(_, _, s)| s).collect()
}

/// Every portal placed in the world, read once.
pub fn portals(w: &mut World) -> Arc<Vec<Spot>> {
    if let Some(p) = &w.ai_players.knowledge.portals {
        return Arc::clone(p);
    }
    let out: Vec<Spot> = w
        .content
        .get_landblock_instances_of_type(WeenieType::Portal)
        .into_iter()
        .filter_map(|(i, _)| {
            Some(Spot {
                at: global_of(i.obj_cell_id, i.origin_x, i.origin_y),
                indoors: i.obj_cell_id & 0xFFFF >= 0x100,
                weenie: w.content.get_cached_weenie(i.weenie_class_id)?,
            })
        })
        .collect();
    let out = Arc::new(out);
    w.ai_players.knowledge.portals = Some(Arc::clone(&out));
    out
}

/// Whether landblock `lb` is a dungeon: flat at zero, with cells and no buildings.
pub(super) fn is_dungeon(w: &mut World, lb: u16) -> bool {
    if let Some(&known) = w.ai_players.knowledge.dungeons.get(&lb) {
        return known;
    }
    let id = u32::from(lb) << 16;
    let flat = w
        .dats
        .cell_dat()
        .read_from_dat::<empyrean_dat::file_types::CellLandblock>(id | 0xFFFF)
        .is_none_or(|c| c.height.iter().all(|h| *h == 0));
    let cells = w
        .dats
        .cell_dat()
        .read_from_dat::<empyrean_dat::file_types::LandblockInfo>(id | 0xFFFE)
        .is_some_and(|i| i.num_cells > 0 && i.buildings.is_empty());
    let v = flat && cells;
    w.ai_players.knowledge.dungeons.insert(lb, v);
    v
}

/// The town of the era nearest `g` within `within` metres.
fn town_near(w: &World, g: [f32; 2], within: f32) -> Option<usize> {
    towns::of(w)
        .into_iter()
        .map(|(i, _)| (i, dist(centre(w, i), g)))
        .filter(|(_, d)| *d <= within)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Where portal `wee` leads, and the town it leads to, if any.
fn destination(w: &mut World, wee: &Weenie) -> (String, Option<usize>) {
    let Some(d) = wee
        .properties_position
        .as_ref()
        .and_then(|p| p.get(&PositionType::Destination))
        .filter(|d| d.obj_cell_id != 0)
    else {
        return ("no fixed destination".to_owned(), None);
    };
    let g = global_of(d.obj_cell_id, d.position_x, d.position_y);
    let indoors = d.obj_cell_id & 0xFFFF >= 0x100;
    let lb = u16::try_from(d.obj_cell_id >> 16).unwrap_or(0);
    if indoors && is_dungeon(w, lb) {
        return ("a dungeon".to_owned(), None);
    }
    match town_near(w, g, 500.0) {
        Some(t) if indoors => (format!("a building in {}", towns::get(w, t).name), Some(t)),
        Some(t) => (towns::get(w, t).name, Some(t)),
        None if indoors => (format!("a building at {}", coords(g)), None),
        None => (format!("the land at {}", coords(g)), None),
    }
}

/// What kind of thing an item type is, as a shopper says it.
fn kind(t: u32) -> Option<&'static str> {
    let k = |x: ItemType| t & x.0 != 0;
    Some(if k(ItemType::MeleeWeapon) {
        "melee weapons"
    } else if k(ItemType::MissileWeapon) {
        "bows and missile weapons"
    } else if k(ItemType::Caster) {
        "wands, staves and orbs"
    } else if k(ItemType::Armor) {
        "armor"
    } else if k(ItemType::Clothing) {
        "clothing"
    } else if k(ItemType::Jewelry) {
        "jewelry"
    } else if k(ItemType::Food) {
        "food and drink"
    } else if k(ItemType::SpellComponents) {
        "spell components"
    } else if k(ItemType::Writable) {
        "scrolls and books"
    } else if k(ItemType::Gem) {
        "gems"
    } else if k(ItemType::ManaStone) {
        "mana stones"
    } else if k(ItemType::Container) {
        "packs"
    } else if k(ItemType::Key) {
        "keys"
    } else if k(ItemType::PromissoryNote) {
        "trade notes"
    } else if k(ItemType::TinkeringTool) || k(ItemType::TinkeringMaterial) {
        "tinkering supplies"
    } else if k(ItemType::CraftCookingBase) {
        "cooking supplies"
    } else if k(ItemType::CraftAlchemyBase) || k(ItemType::CraftAlchemyIntermediate) {
        "alchemy supplies"
    } else if k(ItemType::CraftFletchingBase) || k(ItemType::CraftFletchingIntermediate) {
        "fletching supplies"
    } else if k(ItemType::Misc) || k(ItemType::Useless) {
        "sundries"
    } else {
        return None;
    })
}

/// What vendor `wee` sells: its stock's kinds, most first, with a few names; else the kinds it
/// deals in.
fn wares(w: &World, wee: &Weenie) -> String {
    let mut kinds: Vec<(&'static str, usize)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for c in wee.properties_create_list.iter().flat_map(|l| l.iter()) {
        if c.destination_type.0 & DestinationType::Shop.0 == 0 {
            continue;
        }
        let Some(item) = w.content.get_cached_weenie(c.weenie_class_id) else {
            continue;
        };
        let t = int(&item, PropertyInt::ItemType).map_or(0, i32::cast_unsigned);
        if let Some(k) = kind(t) {
            match kinds.iter_mut().find(|(x, _)| *x == k) {
                Some(e) => e.1 += 1,
                None => kinds.push((k, 1)),
            }
        }
        let n = name(&item);
        if !n.is_empty() && names.len() < 4 && !names.contains(&n) {
            names.push(n);
        }
    }
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    if kinds.is_empty() {
        let t = int(wee, PropertyInt::MerchandiseItemTypes).map_or(0, i32::cast_unsigned);
        let mut deals: Vec<&str> = (0..32).filter_map(|bit| kind(t & (1u32 << bit))).collect();
        deals.dedup();
        return if deals.is_empty() {
            "wares unknown".to_owned()
        } else {
            format!("deals in {}", deals.join(", "))
        };
    }
    let kinds: Vec<&str> = kinds.iter().take(4).map(|(k, _)| *k).collect();
    format!("{} (such as {})", kinds.join(", "), names.join(", "))
}

/// Townsperson `wee`'s opening words when used, trimmed, and the most experience its emotes award.
fn opening(wee: &Weenie) -> (Option<String>, i64) {
    let mut award = 0_i64;
    let mut line: Option<String> = None;
    let who = name(wee);
    for e in wee.properties_emote.iter().flat_map(|l| l.iter()) {
        for a in &e.properties_emote_action {
            let t = i32::try_from(a.r#type).unwrap_or(-1);
            if t == EmoteType::AwardXP.0 || t == EmoteType::AwardNoShareXP.0 {
                award = award.max(a.amount_64.unwrap_or(0));
            } else if t == EmoteType::AwardLevelProportionalXP.0 {
                award = award.max(a.max_64.unwrap_or(0));
            }
        }
        let first = e.category == EmoteCategory::Use;
        if !first || line.is_some() {
            continue;
        }
        let said: Vec<String> = e
            .properties_emote_action
            .iter()
            .filter(|a| {
                let t = i32::try_from(a.r#type).unwrap_or(-1);
                t == EmoteType::Tell.0 || t == EmoteType::Say.0
            })
            .filter_map(|a| a.message.clone())
            .take(2)
            .collect();
        if !said.is_empty() {
            line = Some(trim(&tidy(&said.join(" "), &who), LINE));
        }
    }
    (line, award)
}

/// An emote's text with its stand-ins filled: `%s` the listener, `%n` the speaker.
fn tidy(text: &str, who: &str) -> String {
    let text = text
        .replace("%tn", "you")
        .replace("%s", "you")
        .replace("%n", who);
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' && chars.peek().is_some_and(char::is_ascii_alphabetic) {
            while chars.peek().is_some_and(char::is_ascii_alphanumeric) {
                chars.next();
            }
            out.push_str("...");
        } else if c.is_control() {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` cut at a word to at most `most` characters, with `...` when cut.
fn trim(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let mut out = String::new();
    for word in text.split_whitespace() {
        if out.chars().count() + word.chars().count() + 1 > most {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.push_str("...");
    out
}

/// Thousands with commas.
fn grouped(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The levels from the 10th to the 90th percentile of `levels`, as `3-12`.
fn band(levels: &[(u32, f32)]) -> Option<String> {
    let lo = levels::percentile(levels, 0.1)?;
    let hi = levels::percentile(levels, 0.9)?;
    Some(if lo == hi {
        format!("{lo}")
    } else {
        format!("{lo}-{hi}")
    })
}

// ---------------------------------------------------------------- the server and the world

/// The briefing every Advocate shares, built once.
pub fn world(w: &mut World) -> Arc<str> {
    if let Some(k) = &w.ai_players.knowledge.world {
        return Arc::clone(k);
    }
    let text: Arc<str> = Arc::from(world_text(w));
    w.ai_players.knowledge.world = Some(Arc::clone(&text));
    text
}

fn world_text(w: &mut World) -> String {
    let mut s = String::from("# Your briefing: this server and its world\n\n");
    let max = crate::world_objects::player_xp::get_max_level(w);
    let rates = super::trade::rates();
    let _ = writeln!(s, "- The world: {}.", super::situation::era(w));
    let _ = writeln!(
        s,
        "- The highest level a character can reach here is {max}. Staff characters can show any \
         level, such as 999; that is not a real level, so never call it the cap."
    );
    s.push_str(
        "- Name marks: `+` before a name marks staff, a character of the server's administrators \
         with administrator powers. `~` marks an AI Player, a character the server itself plays; \
         every Advocate is one, shown as `~Advocate <name>`, one standing in every hub and town. \
         A name with neither mark is an ordinary player.\n",
    );
    let _ = writeln!(
        s,
        "- What AI Players (the `~` folk) can do for a player: follow them and fight beside \
         them, in their fellowship too; one more than {} levels above them escorts instead, \
         healing and buffing without fighting, for {} minutes, and won't escort the same player \
         again for a while. They heal and buff players close by. A player may have at most {} \
         with them. {}They never give items away, swear allegiance or teach. Advocates never \
         leave their posts, fight, join fellowships or trade.",
        super::escort::GAP,
        super::escort::minutes(w),
        super::max_companions(w),
        if super::trade::enabled(w) {
            format!(
                "They trade through the secure trade window: they count coin and trade notes at \
                 face value, goods at {}% of their worth ({}% for an upgrade to their own gear), \
                 and ask {}% for their own goods; they also answer adverts in the Trade room. ",
                rates.buy, rates.upgrade, rates.sell
            )
        } else {
            "They don't trade on this server. ".to_owned()
        }
    );
    s.push_str(
        "- When a player reports a bug, an error, something broken or abuse to you, your report \
         reaches the administrators: those online see it at once, the rest later.\n",
    );
    let _ = match super::max_grant_level(w) {
        0 => writeln!(
            s,
            "- Raising a player's level on request (`raise_level`) is not offered on this server."
        ),
        most => writeln!(
            s,
            "- On request, you raise a player to the level they ask for (`raise_level`), up to \
             level {most}. Never offer or mention it unasked."
        ),
    };

    let _ = match super::max_buff_level(w) {
        0 => writeln!(s, "- Advocates don't buff players on this server."),
        _ => writeln!(
            s,
            "- On request, an Advocate buffs a player standing within {:.0} m (`buff`), and with \
             them every fellow of theirs within that reach: level 5 spells in starter towns, 6 \
             in others, 7 in the hardest where this world has them.",
            super::buff::ADVOCATE_REACH
        ),
    };

    // The towns.
    s.push_str("\n## Towns (map coordinates, size, the level it suits, what hunts near it)\n");
    let all: Vec<usize> = towns::of(w).into_iter().map(|(i, _)| i).collect();
    for &i in &all {
        let t = towns::get(w, i);
        let level = levels::town_level(w, i);
        let land = levels::around(w, levels::block_at(t.ns, t.ew), 4);
        let size = match t.size {
            towns::Size::Hub => "hub",
            towns::Size::Town => "town",
            towns::Size::Outpost => "outpost",
        };
        let hunting = band(&land).map_or_else(String::new, |b| format!("; hunting {b}"));
        let _ = writeln!(
            s,
            "- {} {}, {size}, about level {level}{hunting}",
            t.name,
            super::situation::coords(t.ns, t.ew)
        );
    }

    // Their portals.
    let portals = portals(w);
    s.push_str(
        "\n## Portals in the hubs and towns\nNearly every hub and town has a Portal to Town \
         Network (the hall of portals linking the towns), a Meeting Hall portal, and portals to a \
         Foundry and to apartment halls (Residential Halls). The others, and where they lead:\n",
    );
    let posted: Vec<usize> = all
        .iter()
        .copied()
        .filter(|i| super::advocates::posted(w, *i))
        .collect();
    for i in posted {
        let c = centre(w, i);
        let mut here: Vec<String> = Vec::new();
        for p in portals.iter().filter(|p| dist(c, p.at) <= TOWN_REACH) {
            let n = name(&p.weenie);
            if COMMON_PORTALS.iter().any(|x| n.contains(x)) {
                continue;
            }
            let (to, _) = destination(w, &p.weenie);
            let line = format!("{n} (to {to}{})", short_limits(&p.weenie));
            if !here.contains(&line) {
                here.push(line);
            }
        }
        here.sort();
        if !here.is_empty() {
            let _ = writeln!(s, "- {}: {}", towns::get(w, i).name, here.join("; "));
        }
    }

    // Dungeons out in the land.
    let _ = writeln!(
        s,
        "\n## Dungeons whose portals stand out in the land within {} km of a town (the nearest {} \
         to each)",
        NEAR_TOWN / 1000.0,
        MOST_DUNGEONS_PER_TOWN
    );
    let mut by_town: HashMap<usize, Vec<(f32, String)>> = HashMap::new();
    for p in portals.iter().filter(|p| !p.indoors) {
        let Some(t) = town_near(w, p.at, NEAR_TOWN) else {
            continue;
        };
        let d = dist(centre(w, t), p.at);
        if d <= TOWN_REACH || destination(w, &p.weenie).0 != "a dungeon" {
            continue;
        }
        let line = format!(
            "{} {} {}{}",
            name(&p.weenie),
            far(d),
            compass(centre(w, t), p.at),
            short_limits(&p.weenie)
        );
        by_town.entry(t).or_default().push((d, line));
    }
    for &i in &all {
        let Some(list) = by_town.get_mut(&i) else {
            continue;
        };
        list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        list.dedup_by(|a, b| a.1 == b.1);
        let said: Vec<&str> = list
            .iter()
            .take(MOST_DUNGEONS_PER_TOWN)
            .map(|(_, l)| l.as_str())
            .collect();
        let _ = writeln!(s, "- {}: {}", towns::get(w, i).name, said.join("; "));
    }

    s.push('\n');
    s.push_str(
        REFERENCE
            .split_once("-->")
            .map_or(REFERENCE, |x| x.1)
            .trim(),
    );
    s.push('\n');
    let notes = empyrean_common::config_manager::ConfigManager::try_config()
        .map(|c| c.ai_chat.advocate_notes_file.clone())
        .unwrap_or_default();
    if !notes.is_empty() {
        match std::fs::read_to_string(&notes) {
            Ok(text) => {
                s.push_str("\n## The administrators' notes\n");
                s.push_str(text.trim());
                s.push('\n');
            }
            Err(e) => log::warn!("AI chat: Advocate notes file {notes}: {e}"),
        }
    }
    s
}

// ---------------------------------------------------------------- one town

/// Town `town`'s briefing for its Advocate, built once; the wiki's quests and dungeons are
/// added once it has loaded.
pub fn town_block(w: &mut World, town: usize) -> Arc<str> {
    let wiki = super::wiki::get(w);
    let name = towns::get(w, town).name;
    let k = &mut w.ai_players.knowledge;
    if let Some(text) = k.towns.get(&town) {
        let Some(index) = wiki.filter(|_| !k.wiki_towns.contains(&town)) else {
            return Arc::clone(text);
        };
        let text: Arc<str> = Arc::from(format!("{text}{}", super::wiki::town_text(&index, &name)));
        k.wiki_towns.insert(town);
        k.towns.insert(town, Arc::clone(&text));
        return text;
    }
    let mut text = town_text(w, town);
    if let Some(index) = &wiki {
        text.push_str(&super::wiki::town_text(index, &name));
        w.ai_players.knowledge.wiki_towns.insert(town);
    }
    let text: Arc<str> = Arc::from(text);
    w.ai_players.knowledge.towns.insert(town, Arc::clone(&text));
    text
}

#[allow(clippy::too_many_lines)]
fn town_text(w: &mut World, town: usize) -> String {
    let t = towns::get(w, town);
    let posted = super::advocates::post(w, town);
    let post = posted.at;
    let level = levels::town_level(w, town);
    let by = posted
        .landmark
        .map_or_else(String::new, |l| format!(" beside the {l}"));
    let mut s = format!(
        "# Your town: {}\n\nYou stand at your post at {}{by}, near the middle of {}, a town for \
         about level {level}. Distances and directions below are from your post.\n",
        t.name,
        coords(post),
        t.name
    );
    let near = spots_near(w, post, TOWN_REACH);

    // Shops.
    s.push_str("\n## Shops (what each sells, where)\n");
    let mut any = false;
    for v in near
        .iter()
        .filter(|v| v.weenie.weenie_type == WeenieType::Vendor)
    {
        any = true;
        let _ = writeln!(
            s,
            "- {}: {}; {}",
            name(&v.weenie),
            wares(w, &v.weenie),
            bearing(w, post, v)
        );
    }
    if !any {
        s.push_str("- none within 200 m\n");
    }

    // The lifestone.
    if let Some(l) = near
        .iter()
        .find(|v| v.weenie.weenie_type == WeenieType::LifeStone)
    {
        let _ = writeln!(s, "\n## Lifestone: {}", bearing(w, post, l));
    } else {
        s.push_str("\n## Lifestone: none within 200 m\n");
    }

    // Portals in town.
    s.push_str("\n## Portals in town\n");
    let portals = portals(w);
    let mut here_to: Vec<usize> = Vec::new();
    let mut lines = Vec::new();
    for p in portals.iter().filter(|p| dist(post, p.at) <= TOWN_REACH) {
        let (to, goes) = destination(w, &p.weenie);
        here_to.extend(goes);
        lines.push(format!(
            "- {}: {}; to {to}; {}",
            name(&p.weenie),
            bearing(w, post, p),
            limits(&p.weenie)
        ));
    }
    lines.dedup();
    if lines.is_empty() {
        s.push_str("- none\n");
    }
    for l in lines {
        let _ = writeln!(s, "{l}");
    }

    // Townsfolk.
    s.push_str(
        "\n## Townsfolk within 200 m (what they offer in their own words, not walkthroughs; the \
         experience is the most any of their tasks awards, so the largest is the biggest task)\n",
    );
    let mut folk: Vec<(i64, f32, String)> = Vec::new();
    for v in &near {
        let wee = &v.weenie;
        if wee.weenie_type == WeenieType::Vendor
            || wee.weenie_type == WeenieType::Portal
            || wee.properties_emote.is_none()
        {
            continue;
        }
        let creature = wee.weenie_type == WeenieType::Creature;
        let attackable = wee
            .properties_bool
            .as_ref()
            .and_then(|b| b.get(&PropertyBool::Attackable).copied())
            .unwrap_or(true);
        if creature && attackable {
            continue;
        }
        let (line, award) = opening(wee);
        let Some(line) = line else { continue };
        let n = name(wee);
        if n.is_empty() || folk.iter().any(|f| f.2.starts_with(&format!("- {n}:"))) {
            continue;
        }
        let xp = if award > 0 {
            format!("; awards up to {} experience", grouped(award))
        } else {
            String::new()
        };
        folk.push((
            award,
            dist(post, v.at),
            format!("- {n}: {}; \"{line}\"{xp}", bearing(w, post, v)),
        ));
    }
    folk.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    if folk.is_empty() {
        s.push_str("- none with anything to say\n");
    }
    for (_, _, l) in folk.iter().take(MOST_TOWNSFOLK) {
        let _ = writeln!(s, "{l}");
    }

    // Portals and dungeons round the town.
    let _ = writeln!(
        s,
        "\n## Portals out in the land within {} km (dungeons and other places)",
        LAND_REACH / 1000.0
    );
    let mut out: Vec<(f32, String)> = Vec::new();
    for p in portals.iter().filter(|p| !p.indoors) {
        let d = dist(post, p.at);
        if d <= TOWN_REACH || d > LAND_REACH {
            continue;
        }
        let (to, _) = destination(w, &p.weenie);
        out.push((
            d,
            format!(
                "- {}: {} {} at {}; {}; to {to}",
                name(&p.weenie),
                far(d),
                compass(post, p.at),
                coords(p.at),
                limits(&p.weenie)
            ),
        ));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    out.dedup_by(|a, b| a.1 == b.1);
    if out.is_empty() {
        s.push_str("- none\n");
    }
    for (_, l) in out.iter().take(MOST_LAND_PORTALS) {
        let _ = writeln!(s, "{l}");
    }

    // Hunting by direction.
    s.push_str(
        "\n## What hunts round town (creature levels, most of them, by direction: within 1 km, \
         1-2 km, 2-3 km)\n",
    );
    let mut rings: [[Vec<(u32, f32)>; 3]; 8] = Default::default();
    #[allow(clippy::cast_possible_truncation)]
    let block = |v: f32| ((v / 192.0).floor() as i32).clamp(0, 0xFF);
    for x in block(post[0] - LAND_REACH)..=block(post[0] + LAND_REACH) {
        for y in block(post[1] - LAND_REACH)..=block(post[1] + LAND_REACH) {
            #[allow(clippy::cast_precision_loss)]
            let mid = [x as f32 * 192.0 + 96.0, y as f32 * 192.0 + 96.0];
            let d = dist(post, mid);
            if d > LAND_REACH {
                continue;
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let ring = ((d / 1000.0) as usize).min(2);
            let point = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"]
                .iter()
                .position(|p| *p == compass(post, mid))
                .unwrap_or(0);
            let b = u16::try_from((x << 8) | y).unwrap_or(0);
            rings[point][ring].extend(levels::of_block(w, b).iter().copied());
        }
    }
    for (point, name) in ["N", "NE", "E", "SE", "S", "SW", "W", "NW"]
        .iter()
        .enumerate()
    {
        let said: Vec<String> = rings[point]
            .iter()
            .map(|r| band(r).unwrap_or_else(|| "none".to_owned()))
            .collect();
        let _ = writeln!(s, "- {name}: {}", said.join(", "));
    }

    // The nearest towns.
    s.push_str("\n## Nearest towns\n");
    let mut others: Vec<(f32, usize)> = towns::of(w)
        .into_iter()
        .filter(|(i, _)| *i != town)
        .map(|(i, _)| (dist(post, centre(w, i)), i))
        .collect();
    others.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for (d, i) in others.into_iter().take(5) {
        let _ = writeln!(
            s,
            "- {}: {} {}{}",
            towns::get(w, i).name,
            far(d),
            compass(post, centre(w, i)),
            if here_to.contains(&i) {
                "; a portal here goes there"
            } else {
                ""
            }
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compass_points_and_distances_read_as_said() {
        assert_eq!(compass([0.0, 0.0], [0.0, 10.0]), "N");
        assert_eq!(compass([0.0, 0.0], [10.0, 10.0]), "NE");
        assert_eq!(compass([0.0, 0.0], [-10.0, 0.0]), "W");
        assert_eq!(compass([0.0, 0.0], [0.0, -10.0]), "S");
        assert_eq!(far(33.0), "35 m");
        assert_eq!(far(1234.0), "1.2 km");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(trim("one two three four", 9), "one two...");
        assert_eq!(
            tidy("Hello %s, I am %n. %tqt left", "Bob"),
            "Hello you, I am Bob. ... left"
        );
    }
}
