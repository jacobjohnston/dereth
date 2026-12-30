//! `aiplayers`: switches the AI Players on and off and says what they are doing, and the builder
//! that makes a new AI Player as a playtest character is made. Not ACE.

use std::collections::BTreeMap;

use dereth_progression::archetypes::{builtin, Archetype, Plan};
use dereth_progression::order::{Gear, Order, ORDER_VERSION};
use dereth_progression::Extras;
use dereth_progression::Tables;
use empyrean_common::random::with_seed;
use empyrean_content::models::world::TreasureDeath;
use empyrean_entity::enums::{
    AccessLevel, ChatMessageType, PropertyBool, PropertyInt, PropertyString,
};
use empyrean_entity::{Appearance, ObjectGuid};
use empyrean_net::SessionId;
use empyrean_tables::enums::{TreasureItemCategory, TreasureItemType};
use empyrean_world::ai_players::{self, BotRequest};
use empyrean_world::factories::world_object_factory::create_new_world_object_by_wcid_in_world;
use empyrean_world::world_objects::world_object::WorldObject;
use empyrean_world::World;

use super::playtest_character::{create, with_tables};
use crate::command_handler_attribute::CommandHandlerAttribute;
use crate::command_handler_flag::CommandHandlerFlag;
use crate::command_handler_info::CommandHandlerInfo;
use crate::handlers::command_handler_helper::write_output_info;

/// The `aiplayers` and `aifellow` rows (new names, added after ACE's rows).
#[must_use]
pub fn command_handlers() -> Vec<CommandHandlerInfo> {
    let (handler, handler_name) = crate::handler!(handle_ai_players);
    let (fellow, fellow_name) = crate::handler!(handle_ai_fellow);
    vec![
        CommandHandlerInfo {
            handler,
            handler_name,
            attribute: CommandHandlerAttribute::with_count(
                "aiplayers",
                AccessLevel::Admin,
                CommandHandlerFlag::None,
                0,
                "Switches the AI Players on or off, says what they are doing, or lists their reports.",
                "[on|off|status|list|reports [all|clear]]",
            ),
        },
        CommandHandlerInfo {
            handler: fellow,
            handler_name: fellow_name,
            attribute: CommandHandlerAttribute::with_count(
                "aifellow",
                AccessLevel::Player,
                CommandHandlerFlag::RequiresWorld,
                0,
                "Lists the AI Players with you and their modes, or sets a mode: aggressive, defensive, assist, heal or passive.",
                "[name|all] [mode]",
            ),
        },
    ]
}

/// `aifellow`: the AI Players in the player's company, and their modes.
pub fn handle_ai_fellow(w: &mut World, session: Option<SessionId>, parameters: &[String]) {
    let Some(player) = session.and_then(|s| w.sessions.player(s)) else {
        return;
    };
    for line in ai_players::extensions::command(w, player, parameters) {
        write_output_info(w, session, &line, ChatMessageType::Broadcast);
    }
}

pub fn handle_ai_players(w: &mut World, session: Option<SessionId>, parameters: &[String]) {
    let word = parameters
        .first()
        .map_or("status".to_owned(), |p| p.to_ascii_lowercase());
    let say = |w: &mut World, text: &str| {
        write_output_info(w, session, text, ChatMessageType::Broadcast);
    };
    match word.as_str() {
        "on" => {
            ai_players::set_enabled(w, true);
            say(
                w,
                "AI Players are on. They log in near real players, one every 5 seconds.",
            );
        }
        "off" => {
            ai_players::set_enabled(w, false);
            say(w, "AI Players are off. Every AI Player is logging out.");
        }
        "list" => {
            let lines = ai_players::describe(w);
            if lines.is_empty() {
                say(w, "No AI Players are in the world.");
            }
            for line in lines {
                say(w, &line);
            }
        }
        "status" => {
            let on = if ai_players::enabled(w) { "on" } else { "off" };
            let n = w.ai_players.bots.values().filter(|b| !b.advocate).count();
            let cap = ai_players::cap(w);
            say(
                w,
                &format!("AI Players are {on}, with {n} in the world of at most {cap}."),
            );
            let towns = ai_players::advocates::names(w).len();
            let posted = w
                .ai_players
                .bots
                .values()
                .filter(|b| b.advocate && b.stage == ai_players::Stage::InWorld)
                .count();
            let kept = if ai_players::advocates::wanted(w) {
                ""
            } else if ai_players::chat::available(w) {
                " (advocates = false)"
            } else {
                " (no AI chat)"
            };
            say(w, &format!("Advocates: {posted} of {towns} towns{kept}."));
            let talk = match &w.ai_players.chat {
                Some(c) => format!(
                    "AI Players talk through Claude: {} replies, {} unanswered; {} tokens in, {} out, {}% of input from the cache.",
                    c.replies,
                    c.failures,
                    c.usage.input + c.usage.cache_read + c.usage.cache_write,
                    c.usage.output,
                    c.cached_share()
                ),
                None if ai_players::chat::available(w) => {
                    "AI Players talk through Claude; no one has spoken to one yet.".to_owned()
                }
                None => "AI Players don't talk: [ai_chat] is off or has no key.".to_owned(),
            };
            say(w, &talk);
            let unread = w.ai_players.reports.unread();
            say(
                w,
                &format!("{unread} AI Player reports unread (aiplayers reports)."),
            );
        }
        "reports" => {
            let how = parameters
                .get(1)
                .map(|p| p.to_ascii_lowercase())
                .unwrap_or_default();
            if how == "clear" {
                w.ai_players.reports.clear();
                say(w, "AI Player reports cleared.");
                return;
            }
            let all = how == "all";
            let shown = w.ai_players.reports.take(all);
            if shown.is_empty() {
                say(
                    w,
                    if all {
                        "No AI Player reports."
                    } else {
                        "No unread AI Player reports."
                    },
                );
            }
            for r in &shown {
                say(w, &ai_players::reports::line(r));
            }
        }
        _ => say(
            w,
            "Use: aiplayers on, off, status, list or reports [all|clear].",
        ),
    }
}

/// The archetypes a world offers, in a stable order, each as its era can have it.
pub(super) fn offered(w: &World) -> Vec<Archetype> {
    let allowed = w.era.creation_skills;
    with_tables(w, |t| {
        builtin()
            .into_iter()
            .filter_map(|mut a| {
                a.plan = for_era(&t, allowed, &a.plan)?;
                a.offered(&t).then_some(a)
            })
            .collect()
    })
}

/// `plan` with only the skills era `allowed` lets a new character take: each keeps the
/// alternatives (`A|B`) it allows, and one with none left is dropped. `None` when its main skill
/// is dropped.
fn for_era(t: &Tables<'_>, allowed: Option<&[u32]>, plan: &Plan) -> Option<Plan> {
    let Some(allowed) = allowed else {
        return Some(plan.clone());
    };
    // An attribute or a vital stays as it is.
    let keep = |token: &str| -> Option<String> {
        if t.resolve_skill(token).is_none() {
            return Some(token.to_owned());
        }
        let left: Vec<&str> = token
            .split('|')
            .filter(|n| t.skill_named(n).is_some_and(|id| allowed.contains(&id)))
            .collect();
        (!left.is_empty()).then(|| left.join("|"))
    };
    let main = keep(plan.specialized.first()?)?;
    let mut out = plan.clone();
    out.specialized = std::iter::once(main)
        .chain(plan.specialized.iter().skip(1).filter_map(|s| keep(s)))
        .collect();
    out.trained = plan.trained.iter().filter_map(|s| keep(s)).collect();
    out.weights = plan
        .weights
        .iter()
        .filter_map(|(k, v)| Some((keep(k)?, *v)))
        .collect();
    Some(out)
}

/// Makes a new AI Player: the playtest character an order of its level makes, as one of the
/// world's archetypes whose skills its era has, wearing gear of its level.
///
/// # Errors
/// When no archetype can be made.
pub fn build(w: &mut World, account: &str, request: &BotRequest) -> Result<u32, String> {
    let archetypes = offered(w);
    if archetypes.is_empty() {
        return Err("the world offers no archetype".into());
    }
    let start = usize::try_from(request.seed % archetypes.len() as u64).unwrap_or(0);
    let mut last = String::new();
    for i in 0..archetypes.len() {
        let archetype = &archetypes[(start + i) % archetypes.len()];
        let order = Order {
            version: ORDER_VERSION,
            hash: format!("ai-player {}", archetype.id),
            level: request.level,
            plan: archetype.plan.clone(),
            heritage: Some(request.heritage),
            gender: Some(request.gender),
            gear: Gear::Level,
            seed: request.seed,
            items: Vec::new(),
            kit: Vec::new(),
            place_tier: None,
            slots: BTreeMap::new(),
            extras: Extras::default(),
        };
        let look = random_look(w, request.heritage, request.gender, request.seed);
        match create::create_from_order(w, account, &request.name, &order, look) {
            Ok(made) => {
                supplied(w, made.id);
                return Ok(made.id);
            }
            // Refused before anything is saved (an era without its skills): the next one.
            Err(e) => last = e,
        }
        if empyrean_world::managers::player_manager::find_by_name(w, &request.name)
            .0
            .is_some()
        {
            // Saved, then refused: keep it rather than make a second of the same name.
            break;
        }
    }
    Err(last)
}

/// A look of `heritage` and `gender` drawn from the creation table with `seed`: face, hair and
/// skin, and the clothes it wears under its armour.
pub(super) fn random_look(w: &World, heritage: u32, gender: u32, seed: u64) -> Option<Appearance> {
    let cg = w.dats.portal_dat().char_gen();
    let sex = cg.heritage_groups.get(&heritage)?.sexes.get(&gender)?;
    let mut state = seed | 1;
    let mut next = |n: usize| -> u32 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        u32::try_from(state % (n.max(1) as u64)).unwrap_or(0)
    };
    Some(Appearance {
        eyes: next(sex.eye_strips.len()),
        nose: next(sex.nose_strips.len()),
        mouth: next(sex.mouth_strips.len()),
        hair_color: next(sex.hair_colors.len()),
        eye_color: next(sex.eye_colors.len()),
        hair_style: next(sex.hair_styles.len()),
        headgear_style: u32::MAX,
        headgear_color: 0,
        shirt_style: next(sex.shirts.len()),
        shirt_color: next(sex.clothing_colors.len()),
        pants_style: next(sex.pants.len()),
        pants_color: next(sex.clothing_colors.len()),
        footwear_style: next(sex.footwear.len()),
        footwear_color: next(sex.clothing_colors.len()),
        skin_hue: f64::from(next(1000)) / 1000.0,
        hair_hue: f64::from(next(1000)) / 1000.0,
        headgear_hue: 0.0,
        shirt_hue: f64::from(next(1000)) / 1000.0,
        pants_hue: f64::from(next(1000)) / 1000.0,
        footwear_hue: f64::from(next(1000)) / 1000.0,
    })
}

/// An AI Player never runs out of spell components.
fn supplied(w: &mut World, id: u32) {
    if let Some(p) = w.player_manager.offline_players.get_mut(&id) {
        p.set_property(PropertyBool::SpellComponentsRequired, false);
        p.set_property(PropertyBool::SafeSpellComponents, true);
        p.changes_detected = true;
    }
}

/// Pyreal coins' class.
const PYREAL: u32 = 273;
/// The share of its burden capacity a pack fills, so an AI Player never slows.
const BURDEN_SHARE: f64 = 0.85;
/// Tries at each item before it is given up.
const TRIES: u32 = 4;

/// How one kind of loot is rolled: its category and type, drawn.
type Kind = Box<dyn Fn(&mut Draw) -> (TreasureItemCategory, TreasureItemType)>;

/// A seeded draw: the same character always draws the same.
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number from `low` to `high`, both included.
    fn within(&mut self, (low, high): (u64, u64)) -> u64 {
        low + self.next() % (high - low + 1)
    }
}

/// The highest tier the world's loot rolls, if it rolls loot at all.
fn top_tier(w: &World) -> Option<u32> {
    if w.era.loot_rules == empyrean_common::era::LootRules::Ac1999 {
        return None;
    }
    w.content
        .get_all_treasure_death()
        .values()
        .filter_map(|d| u32::try_from(d.tier).ok())
        .max()
}

/// One item of `kind` rolled at `tier`, or nothing.
fn roll(
    w: &mut World,
    tier: u32,
    category: TreasureItemCategory,
    kind: TreasureItemType,
) -> Option<WorldObject> {
    let death = TreasureDeath {
        tier: i32::try_from(tier).unwrap_or(1),
        loot_quality_mod: 0.0,
        ..Default::default()
    };
    (0..TRIES).find_map(|_| {
        empyrean_world::factories::loot_generation_factory::create_random_loot_objects_of_category(
            w, &death, category, kind,
        )
    })
}

/// Fills AI Player `p`'s pack from its level's bucket ([`ai_players::packs::BUCKETS`]): pyreals and
/// trade notes topped up to the bucket's draw, then jewelry, gems, scrolls, consumables, weapons
/// and armor rolled at its tier. A kind stops at the first item that would pass most of its burden.
pub fn stock(w: &mut World, p: ObjectGuid) {
    let seed = u64::from(p.full()).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    with_seed(seed, || stock_seeded(w, p));
}

fn stock_seeded(w: &mut World, p: ObjectGuid) {
    let Some(level) = w
        .objects
        .get(p)
        .and_then(empyrean_world::world_objects::world_object::WorldObject::level)
        .and_then(|l| u32::try_from(l).ok())
    else {
        return;
    };
    let bucket = *ai_players::packs::bucket(level);
    let seed = u64::from(p.full()).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from(level);
    let mut draw = Draw(seed | 1);
    let capacity = w.objects.get(p).map_or(0, |o| {
        empyrean_world::world_objects::player_inventory::get_encumbrance_capacity(w, o)
    });
    #[allow(clippy::cast_possible_truncation)]
    let most = (f64::from(capacity) * BURDEN_SHARE) as i32;

    // Coin, topped up to the draw: never past what it holds already.
    let (have_coin, have_notes) = ai_players::trade::coin_held(w, p);
    let pyreals = draw.within(bucket.pyreals).saturating_sub(have_coin);
    let worth = draw.within(bucket.notes).saturating_sub(have_notes);
    let mut kinds: Vec<Vec<WorldObject>> = vec![
        coins(w, PYREAL, u32::try_from(pyreals).unwrap_or(u32::MAX)),
        notes(w, worth),
        goods(w, bucket.goods, &mut draw),
    ];
    if let Some(tier) = top_tier(w).map(|top| bucket.tier.min(top).max(1)) {
        let magic = TreasureItemCategory::MagicItem;
        let plain = TreasureItemCategory::Item;
        let mundane = TreasureItemCategory::MundaneItem;
        const SPENT: [TreasureItemType; 5] = [
            TreasureItemType::HealKit,
            TreasureItemType::Consumable,
            TreasureItemType::ManaStone,
            TreasureItemType::Lockpick,
            TreasureItemType::SpellComponent,
        ];
        let plan: Vec<(u32, Kind)> = vec![
            (
                bucket.jewelry,
                Box::new(move |_| (magic, TreasureItemType::Jewelry)),
            ),
            (
                bucket.gems,
                Box::new(move |_| (plain, TreasureItemType::Gem)),
            ),
            (
                bucket.scrolls,
                Box::new(move |_| (plain, TreasureItemType::Scroll)),
            ),
            (
                bucket.consumables,
                Box::new(move |d: &mut Draw| {
                    (mundane, SPENT[usize::try_from(d.next() % 5).unwrap_or(0)])
                }),
            ),
            (
                bucket.weapons,
                Box::new(move |d: &mut Draw| {
                    let caster = d.next().is_multiple_of(4);
                    (
                        magic,
                        if caster {
                            TreasureItemType::Caster
                        } else {
                            TreasureItemType::Weapon
                        },
                    )
                }),
            ),
            (
                bucket.armor,
                Box::new(move |_| (magic, TreasureItemType::Armor)),
            ),
        ];
        for (n, what) in plan {
            let rolled = with_seed(draw.next(), || {
                let mut out = Vec::new();
                for _ in 0..n {
                    let (category, kind) = what(&mut draw);
                    out.extend(roll(w, tier, category, kind));
                }
                out
            });
            kinds.push(rolled);
        }
    }

    let mut packed = 0;
    for kind in kinds {
        for item in kind {
            let burden = item.encumbrance_val().unwrap_or(0);
            let now = w
                .objects
                .get(p)
                .and_then(|o| o.encumbrance_val())
                .unwrap_or(0);
            if now + burden > most {
                // The rest of this kind stays out.
                break;
            }
            let g = item.guid;
            if w.objects.insert(item).is_err() {
                continue;
            }
            if empyrean_world::world_objects::player_inventory::try_create_in_inventory_with_networking(
                w, p, g,
            )
            .is_some()
            {
                packed += 1;
            } else {
                w.objects.remove(g);
            }
        }
    }
    log::debug!(
        "AI Players: packed {packed} items for {p} (level {level}, tier {})",
        bucket.tier
    );
}

/// The classes of the trade goods the buckets name, in this world (read once per era); a name the
/// world lacks is left out.
pub fn goods_classes(w: &World) -> BTreeMap<&'static str, u32> {
    static KNOWN: std::sync::Mutex<
        BTreeMap<empyrean_common::era::EraId, BTreeMap<&'static str, u32>>,
    > = std::sync::Mutex::new(BTreeMap::new());
    let mut known = KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    known
        .entry(w.era.id)
        .or_insert_with(|| {
            let names: Vec<&'static str> = ai_players::packs::BUCKETS
                .iter()
                .flat_map(|b| b.goods.iter().map(|(n, _, _)| *n))
                .collect();
            let mut out = BTreeMap::new();
            // Read past the weenie cache, which a whole read fills with every weenie.
            w.content.for_each_weenie(&mut |weenie| {
                let Some(name) = weenie
                    .weenie_properties_string
                    .iter()
                    .find(|p| p.r#type == PropertyString::Name.0)
                    .map(|p| p.value.clone())
                else {
                    return;
                };
                if let Some(n) = names.iter().find(|n| **n == name) {
                    let class = out.entry(*n).or_insert(weenie.class_id);
                    *class = (*class).min(weenie.class_id);
                }
            });
            out
        })
        .clone()
}

/// The bucket's trade goods, each a seeded count within its range, in stacks.
fn goods(w: &mut World, list: &[(&'static str, u32, u32)], draw: &mut Draw) -> Vec<WorldObject> {
    let classes = goods_classes(w);
    let mut out = Vec::new();
    for (name, low, high) in list {
        let n = u32::try_from(draw.within((u64::from(*low), u64::from(*high)))).unwrap_or(0);
        let Some(&class) = classes.get(name) else {
            continue;
        };
        let stacked = coins(w, class, n);
        if stacked.is_empty() {
            // Not stackable: one each.
            for _ in 0..n {
                out.extend(create_new_world_object_by_wcid_in_world(w, class));
            }
        } else {
            out.extend(stacked);
        }
    }
    out
}

/// `amount` of coin class `class`, in full stacks and one part stack.
fn coins(w: &mut World, class: u32, amount: u32) -> Vec<WorldObject> {
    let Some(max) = w
        .content
        .get_cached_weenie(class)
        .and_then(|g| g.get_property(PropertyInt::MaxStackSize))
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut left = amount;
    while left > 0 {
        let Some(mut o) = create_new_world_object_by_wcid_in_world(w, class) else {
            break;
        };
        let n = left.min(max);
        o.set_stack_size(Some(i32::try_from(n).unwrap_or(i32::MAX)));
        out.push(o);
        left -= n;
    }
    out
}

/// Trade notes worth about `worth` pyreals, largest first.
fn notes(w: &mut World, worth: u64) -> Vec<WorldObject> {
    let mut kinds: Vec<(u64, u32)> = w
        .content
        .get_all_weenie_class_names()
        .iter()
        .filter(|(_, name)| name.starts_with("tradenote"))
        .filter_map(|(class, _)| {
            let value = w
                .content
                .get_cached_weenie(*class)?
                .get_property(PropertyInt::Value)
                .and_then(|v| u64::try_from(v).ok())
                .filter(|v| *v > 0)?;
            Some((value, *class))
        })
        .collect();
    kinds.sort_unstable_by(|a, b| b.cmp(a));
    let mut out = Vec::new();
    let mut left = worth;
    for (value, class) in kinds {
        let n = left / value;
        if n == 0 {
            continue;
        }
        out.extend(coins(w, class, u32::try_from(n.min(50)).unwrap_or(50)));
        left -= value * n.min(50);
    }
    out
}

/// Sets the builder the world makes new AI Players with, and how it fills their packs.
pub fn install() {
    ai_players::set_builder(build);
    ai_players::set_stocker(stock);
}
