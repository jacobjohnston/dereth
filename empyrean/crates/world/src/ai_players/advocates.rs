//! Advocates: one in every major town of the era at all times, from start-up, standing at a post
//! near the town's middle with an Advocate's shield, as the volunteer Advocates of old did, to
//! answer questions from the briefing it is given. It is the world's top level, cannot be hurt or
//! fought, joins no fellowship, never leaves its post, and greets each player who comes near.
//!
//! Each town's Advocate is its own character, `Advocate <name>`, on the AI Players' account; the
//! ordinary pool never uses one. Its flag and shield are given the first time it logs in and kept;
//! a pool character that played the part before it had its own is given back its weapons.

use std::collections::HashMap;

use empyrean_entity::enums::{EquipMask, PropertyInt, RadarColor, WeenieType};
use empyrean_entity::{ObjectGuid, Position};

use super::journal::{self, Event};
use super::knowledge::{self, dist};
use super::{towns, walk};
use crate::entity::position_extensions;
use crate::world_objects::player_inventory::{self, DequipObjectAction};
use crate::world_objects::{container, creature_equipment};
use crate::World;

/// The Advocate level its shield shows, and the shield's class.
const LEVEL: i32 = 3;
/// Seconds before a town whose Advocate failed to log in is tried again.
const RETRY_AFTER: f64 = 600.0;
const SHIELD: &str = "shieldadvocate3";
/// Metres from its post an Advocate strays before it walks back.
const STRAY: f32 = 6.0;
/// Metres from its post past which an Advocate drops what it is doing to walk back.
const LEASH: f32 = 25.0;
/// Metres off its post past which an Advocate logs out rather than walk back.
const FAR_OFF: f32 = 1000.0;
/// Metres from its post within which an Advocate buffs or heals someone.
pub const SERVES: f32 = 15.0;

/// Whether town `town` has an Advocate: every hub and town, not an outpost.
#[must_use]
pub fn posted(w: &World, town: usize) -> bool {
    towns::get(w, town).size != towns::Size::Outpost
}

/// What every Advocate's name starts with.
pub const PREFIX: &str = "Advocate ";

/// Whether a character's stored name is an Advocate's.
#[must_use]
pub fn named(name: &str) -> bool {
    crate::managers::player_manager::bare_name(name).starts_with(PREFIX)
}

/// Whether `name` is held by a character on another account than the AI Players' (ignoring case
/// and the marker), or the shard won't give it.
#[must_use]
pub fn held_by_another(w: &World, name: &str) -> bool {
    let name = crate::managers::player_manager::bare_name(name);
    let ours = |g: u32| super::is_ai_player(w, g);
    match crate::managers::player_manager::find_by_name(w, name).0 {
        Some(p) => !ours(p.guid().full()),
        None => !w.shard.base_database().is_character_name_available(name),
    }
}

/// Each major town's Advocate name, `Advocate <one word>`: a single-word name from the library
/// picked by a seed from the town's name, the next one when that is taken by another account or
/// another town.
#[must_use]
pub fn names(w: &World) -> Vec<(usize, String)> {
    let words: Vec<&str> = super::names::all()
        .iter()
        .map(|n| n.name)
        .filter(|n| n.chars().all(|c| c.is_ascii_alphabetic()))
        .collect();
    let mut used: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for (i, t) in towns::of(w).into_iter().filter(|(i, _)| posted(w, *i)) {
        // FNV-1a of the town's name.
        let seed = t.name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        let start = usize::try_from(seed % words.len().max(1) as u64).unwrap_or(0);
        let name = (0..words.len())
            .map(|k| format!("{PREFIX}{}", words[(start + k) % words.len()]))
            .find(|n| !used.contains(n) && !held_by_another(w, n));
        if let Some(n) = name {
            used.push(n.clone());
            out.push((i, n));
        }
    }
    out
}

/// Whether Advocates are kept: switched on, and only where AI Players can talk.
#[must_use]
pub fn wanted(w: &World) -> bool {
    w.ai_players
        .advocates_override
        .unwrap_or_else(|| super::settings().advocates)
        && super::chat::available(w)
}

/// Keeps one Advocate in every major town, logging in any missing, all at once; with Advocates
/// off or no AI chat, logs them out.
pub fn keep(w: &mut World, now: f64) {
    if !wanted(w) {
        let ids: Vec<u32> = w
            .ai_players
            .bots
            .iter()
            .filter(|(_, b)| b.advocate && b.stage != super::Stage::LoggingOut)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            super::log_out(w, id);
        }
        return;
    }
    for (town, name) in names(w) {
        // One logging out (off its post) is waited for: the same character logs in again.
        let there = w
            .ai_players
            .bots
            .values()
            .any(|b| b.advocate && b.town == town);
        if there
            || w.ai_players
                .advocate_retry
                .get(&town)
                .is_some_and(|at| now < *at)
        {
            continue;
        }
        if let Err(e) = super::log_in_advocate(w, town, &name, now) {
            log::warn!(
                "AI Players: no Advocate for {}: {e}",
                towns::get(w, town).name
            );
            *w.ai_players.failures.entry(e).or_default() += 1;
            w.ai_players.advocate_retry.insert(town, now + RETRY_AFTER);
        }
    }
}

/// The level an Advocate is made at: the world's top level.
#[must_use]
pub fn levels(w: &World) -> (u32, u32) {
    let max = crate::world_objects::player_xp::get_max_level(w);
    (max, max)
}

/// Whether `guid` is an AI Player playing an Advocate: no trades, gifts or fellowships with it.
#[must_use]
pub fn is(w: &World, guid: ObjectGuid) -> bool {
    w.ai_players
        .bots
        .get(&guid.full())
        .is_some_and(|b| b.advocate)
}

/// Whether `p` is an Advocate standing still: it doesn't keep its landblock awake, only loaded.
#[must_use]
pub fn resting(w: &World, p: ObjectGuid) -> bool {
    w.ai_players.bots.get(&p.full()).is_some_and(|b| {
        b.advocate
            && b.gait == walk::Gait::Still
            && b.walk.as_ref().is_none_or(|wk| wk.outcome.is_some())
    })
}

/// Whether Advocate `p` rests stocked at its post in a dormant landblock: no one is near, so it
/// skips its turn. Tells still reach it and are answered.
#[must_use]
pub fn asleep(w: &World, p: ObjectGuid) -> bool {
    let Some(post) = w
        .ai_players
        .bots
        .get(&p.full())
        .filter(|b| b.stocked)
        .and_then(|b| b.errand_at)
    else {
        return false;
    };
    let Some(o) = w.objects.get(p) else {
        return false;
    };
    let at_post = o.location().is_some_and(|at| {
        let g = walk::global(&at);
        !at.indoors() && dereth_primitives::num::math::hypotf(g[0] - post[0], g[1] - post[1]) <= STRAY
    });
    resting(w, p)
        && at_post
        && o.current_landblock
            .and_then(|id| w.landblock_manager.landblocks.get(id))
            .is_some_and(|l| l.is_dormant)
}

/// Shows `p` to clients as a bestowed Advocate wearing its shield shows (`AdvocateItem.OnWield`):
/// the Advocate radar blip, sent to everyone near when it changes, and its Advocate state.
fn show(w: &mut World, p: ObjectGuid, on: bool) {
    let Some(o) = w.objects.get_mut(p) else {
        return;
    };
    let colour = on.then_some(RadarColor::Advocate);
    o.set_advocate_state(on);
    if o.radar_color() == colour {
        return;
    }
    o.set_radar_color(colour);
    let msg = crate::network::game_messages::messages::game_message_public_update_property_int::game_message_public_update_property_int(
        o,
        PropertyInt::RadarBlipColor,
        colour.map_or(0, |c| i32::from(c.0)),
    );
    crate::world_objects::world_object_networking::enqueue_broadcast(w, p, true, &[msg]);
}

/// AI Player `p` takes up the part: the Advocate flag, its weapons put away, its shield worn.
pub fn make(w: &mut World, id: u32, p: ObjectGuid) {
    // Starts loading the wiki knowledge base, if any.
    let _ = super::wiki::get(w);
    if let Some(o) = w.objects.get_mut(p) {
        o.set_is_advocate(true);
        o.set_advocate_level(Some(LEVEL));
        // Monsters neither target nor hurt it.
        o.set_invincible(true);
        o.set_attackable(false);
    }
    let mut stowed = Vec::new();
    // Whatever it holds in its hands, two-handed weapons too.
    let hands = EquipMask::Selectable.0;
    let weapons: Vec<Option<ObjectGuid>> = creature_equipment::equipped_objects_values(w, p)
        .into_iter()
        .filter(|g| {
            w.objects
                .get(*g)
                .and_then(crate::world_objects::world_object::WorldObject::current_wielded_location)
                .is_some_and(|at| at.0 & hands != 0)
        })
        .map(Some)
        .collect();
    for g in weapons.into_iter().flatten() {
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
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.stowed = stowed;
    }
    let shield = container::get_inventory_items_of_weenie_class(w, p, SHIELD)
        .first()
        .copied()
        .or_else(|| {
            let class = crate::entity::advocate::advocate_items()
                .get(&SHIELD)
                .copied()?;
            let item =
                crate::factories::world_object_factory::create_new_world_object_by_wcid_in_world(
                    w, class,
                )?;
            let g = item.guid;
            w.objects.insert(item).ok()?;
            player_inventory::try_create_in_inventory_with_networking(w, p, g)?;
            Some(g)
        });
    if let Some(s) = shield {
        player_inventory::handle_action_get_and_wield_item(w, p, s.full(), EquipMask::Shield);
    }
    show(w, p, true);
}

/// AI Player `p` leaves the part: no flag, no shield, its weapons wielded again.
pub fn unmake(w: &mut World, id: u32, p: ObjectGuid) {
    if let Some(o) = w.objects.get_mut(p) {
        o.set_is_advocate(false);
        o.set_advocate_level(None);
        o.set_invincible(false);
        o.set_attackable(true);
    }
    if let Some(s) = creature_equipment::get_equipped_shield(w, p).filter(|s| is_shield(w, *s)) {
        player_inventory::try_dequip_object_with_networking(
            w,
            p,
            s,
            DequipObjectAction::ConsumeItem,
        );
    }
    for s in container::get_inventory_items_of_weenie_class(w, p, SHIELD) {
        player_inventory::try_consume_from_inventory_with_networking(w, p, s, i32::MAX);
    }
    let stowed = w
        .ai_players
        .bots
        .get_mut(&id)
        .map(|b| std::mem::take(&mut b.stowed))
        .unwrap_or_default();
    for (g, at) in stowed {
        player_inventory::handle_action_get_and_wield_item(w, p, g.full(), at);
    }
    show(w, p, false);
}

fn is_shield(w: &World, g: ObjectGuid) -> bool {
    let class = crate::entity::advocate::advocate_items()
        .get(&SHIELD)
        .copied();
    w.objects
        .get(g)
        .is_some_and(|o| Some(o.biota.weenie_class_id) == class)
}

/// Whether AI Player `p` is flagged an Advocate.
#[must_use]
pub fn flagged(w: &World, p: ObjectGuid) -> bool {
    w.objects.get(p).is_some_and(|o| o.is_advocate())
}

/// An Advocate's day: at its post at the town's centre, seeing to anything it was asked for.
pub fn live(w: &mut World, id: u32, p: ObjectGuid, now: f64) {
    if super::buff::tend(w, id, p, now) {
        return;
    }
    let Some(post) = w.ai_players.bots.get(&id).and_then(|b| b.errand_at) else {
        return;
    };
    let Some(at) = w.objects.get(p).and_then(|o| o.location()) else {
        return;
    };
    let g = walk::global(&at);
    let off = dereth_primitives::num::math::hypotf(g[0] - post[0], g[1] - post[1]);
    let walking = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.walk.as_ref())
        .is_some_and(|wk| wk.outcome.is_none());
    if walking {
        wake(w, p);
        walk::step(w, id, p, now);
    } else if off > STRAY {
        walk::go(w, id, post, 1.0);
    }
}

/// Wakes Advocate `p`'s own landblock if it is dormant, so a walk there moves it.
fn wake(w: &mut World, p: ObjectGuid) {
    let Some(id) = w.objects.get(p).and_then(|o| o.current_landblock) else {
        return;
    };
    if w.landblock_manager.landblocks.get(id).is_some_and(|l| l.is_dormant) {
        crate::entity::landblock::set_active(w, id, true);
    }
}

/// An Advocate off its post (past 25 m) walks back to it; indoors or far off it logs out, and
/// [`keep`] logs one in at its post again. Answers whether it logged out.
pub fn leash(w: &mut World, id: u32, p: ObjectGuid) -> bool {
    let Some(post) = w.ai_players.bots.get(&id).and_then(|b| b.errand_at) else {
        return false;
    };
    let Some(at) = w.objects.get(p).and_then(|o| o.location()) else {
        return false;
    };
    let g = walk::global(&at);
    let off = dereth_primitives::num::math::hypotf(g[0] - post[0], g[1] - post[1]);
    if !at.indoors() && off <= LEASH {
        return false;
    }
    let walking = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.walk.as_ref())
        .is_some_and(|wk| wk.outcome.is_none());
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.fellow = None;
        b.hold_until = 0.0;
    }
    if !at.indoors() && off <= FAR_OFF {
        if !walking {
            journal::note(w, id, Event::BackToPost);
        }
        return false;
    }
    super::log_out(w, id);
    true
}

/// Metres from Advocate `id`'s post to `whom`, if both are outdoors.
#[must_use]
pub fn from_post(w: &World, id: u32, whom: ObjectGuid) -> Option<f32> {
    let post = w.ai_players.bots.get(&id).and_then(|b| b.errand_at)?;
    let at = w.objects.get(whom)?.location().filter(|a| !a.indoors())?;
    let g = walk::global(&at);
    Some(dereth_primitives::num::math::hypotf(
        g[0] - post[0],
        g[1] - post[1],
    ))
}

// ---------------------------------------------------------------- the post

/// Where a town's Advocate stands (world metres), how the spot was chosen, and the landmark it
/// stands by.
#[derive(Debug, Clone)]
pub struct Post {
    pub at: [f32; 2],
    pub rule: &'static str,
    pub landmark: Option<String>,
}

/// Metres a post keeps from any portal, and from the landmark it stands by.
const FROM_PORTAL: f32 = 12.0;
const FROM_LANDMARK: f32 = 5.0;
/// Metres from a town's coordinate its landmark may stand.
const LANDMARK_REACH: f32 = 150.0;
/// Words naming a landmark worth standing by.
const LANDMARKS: [&str; 12] = [
    "statue", "monument", "fountain", "well", "obelisk", "shrine", "memorial", "pillar", "totem",
    "plaque", "stele", "column",
];

/// `Holtburg=42.1N 33.6E, Shoushi=33.5S 72.8E` as names (lower case) and map coordinates.
#[must_use]
pub fn parse_posts(text: &str) -> HashMap<String, (f64, f64)> {
    text.split(',')
        .filter_map(|pair| {
            let (name, at) = pair.split_once('=')?;
            let mut ns = None;
            let mut ew = None;
            for word in at.split_whitespace() {
                let (num, side) = word.split_at(word.len().checked_sub(1)?);
                let v: f64 = num.parse().ok()?;
                match side.to_ascii_uppercase().as_str() {
                    "N" => ns = Some(v),
                    "S" => ns = Some(-v),
                    "E" => ew = Some(v),
                    "W" => ew = Some(-v),
                    _ => return None,
                }
            }
            Some((name.trim().to_lowercase(), (ns?, ew?)))
        })
        .collect()
}

fn metres_of(ns: f64, ew: f64) -> [f32; 2] {
    #[allow(clippy::cast_possible_truncation)]
    let at = [
        ((ew + 101.95) * 240.0) as f32,
        ((ns + 101.95) * 240.0) as f32,
    ];
    at
}

/// Whether a landmark word names `name`, as a whole word.
fn is_landmark(name: &str) -> bool {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| LANDMARKS.contains(&word))
}

/// Town `town`'s landmark: the nearest to its coordinate, outdoors, within 150 m.
#[must_use]
pub fn landmark(w: &World, town: usize) -> Option<([f32; 2], String)> {
    knowledge::spots_near(w, knowledge::centre(w, town), LANDMARK_REACH)
        .into_iter()
        .filter(|s| !s.indoors)
        .filter(|s| {
            !matches!(
                s.weenie.weenie_type,
                WeenieType::Creature | WeenieType::Vendor | WeenieType::Portal
            )
        })
        .map(|s| (s.at, knowledge::name(&s.weenie)))
        .find(|(_, n)| is_landmark(n))
}

/// The middle of town `town`'s shops' doors (the door nearest each vendor, else the vendor) and
/// its lifestone, within 150 m of its coordinate.
fn shops_middle(w: &World, town: usize) -> Option<[f32; 2]> {
    let near = knowledge::spots_near(w, knowledge::centre(w, town), LANDMARK_REACH);
    let doors: Vec<[f32; 2]> = near
        .iter()
        .filter(|s| s.weenie.weenie_type == WeenieType::Door)
        .map(|s| s.at)
        .collect();
    let mut points: Vec<[f32; 2]> = Vec::new();
    for s in &near {
        match s.weenie.weenie_type {
            WeenieType::Vendor => {
                let door = doors
                    .iter()
                    .copied()
                    .filter(|d| dist(*d, s.at) <= 20.0)
                    .min_by(|a, b| dist(*a, s.at).total_cmp(&dist(*b, s.at)));
                points.push(door.unwrap_or(s.at));
            }
            WeenieType::LifeStone if !s.indoors => points.push(s.at),
            _ => {}
        }
    }
    if points.is_empty() {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    let n = points.len() as f32;
    Some([
        points.iter().map(|p| p[0]).sum::<f32>() / n,
        points.iter().map(|p| p[1]).sum::<f32>() / n,
    ])
}

/// Whether an Advocate may stand at `at`: outdoors, on walkable ground, clear of every portal.
fn fit(w: &mut World, at: [f32; 2], portals: &[[f32; 2]]) -> bool {
    if portals.iter().any(|p| dist(*p, at) < FROM_PORTAL) {
        return false;
    }
    let (ns, ew) = knowledge::map_of(at);
    #[allow(clippy::cast_possible_truncation)]
    let mut pos =
        Position::from_map_coordinates(empyrean_entity::Vector2::new(ew as f32, ns as f32));
    position_extensions::adjust_map_coords(w, &mut pos).is_ok()
        && !pos.indoors()
        && position_extensions::is_walkable(w, &pos)
}

/// The first spot round `anchor`, from `clear` metres out, an Advocate may stand on.
fn clear_spot(w: &mut World, anchor: [f32; 2], clear: f32, portals: &[[f32; 2]]) -> [f32; 2] {
    if clear <= 0.0 && fit(w, anchor, portals) {
        return anchor;
    }
    for step in 0..16_u8 {
        let r = clear.max(2.0) + f32::from(step) * 2.0;
        for k in 0..16_u8 {
            let angle = f32::from(k) * std::f32::consts::TAU / 16.0;
            let at = [
                anchor[0] + dereth_primitives::num::math::sinf(angle) * r,
                anchor[1] + dereth_primitives::num::math::cosf(angle) * r,
            ];
            if fit(w, at, portals) {
                return at;
            }
        }
    }
    anchor
}

/// Town `town`'s Advocate's post, worked out once: the operator's (`[ai_players]
/// advocate_posts`), else the one set in `towns.rs`, else beside a landmark within 150 m of the
/// town's coordinate, else the middle of its shops' doors and lifestone, else its coordinate;
/// always outdoors on walkable ground and at least 12 m from any portal.
pub fn post(w: &mut World, town: usize) -> Post {
    if let Some(p) = w.ai_players.posts.get(&town) {
        return p.clone();
    }
    let t = towns::get(w, town);
    let set = empyrean_common::config_manager::ConfigManager::try_config()
        .map(|c| c.ai_players.advocate_posts.clone())
        .unwrap_or_default();
    let (anchor, rule, mark, clear) =
        if let Some(&(ns, ew)) = parse_posts(&set).get(&t.name.to_lowercase()) {
            (metres_of(ns, ew), "advocate_posts", None, 0.0)
        } else if let Some((ns, ew)) = t.post {
            (metres_of(ns, ew), "towns.rs", None, 0.0)
        } else if let Some((at, name)) = landmark(w, town) {
            (at, "landmark", Some(name), FROM_LANDMARK)
        } else if let Some(mid) = shops_middle(w, town) {
            (mid, "shops and lifestone", None, 0.0)
        } else {
            (knowledge::centre(w, town), "town coordinate", None, 0.0)
        };
    let portals: Vec<[f32; 2]> = knowledge::spots_near(w, anchor, 60.0)
        .into_iter()
        .filter(|s| s.weenie.weenie_type == WeenieType::Portal)
        .map(|s| s.at)
        .collect();
    let at = clear_spot(w, anchor, clear, &portals);
    let p = Post {
        at,
        rule,
        landmark: mark,
    };
    w.ai_players.posts.insert(town, p.clone());
    p
}

// ---------------------------------------------------------------- the greeting

/// Metres within which an Advocate greets a real player.
const GREETS: f64 = 15.0;
/// What an Advocate says to greet someone: `{name}` its name, `{town}` its town.
const GREETINGS: &str = include_str!("advocate_greetings.txt");

/// The greeting lines.
#[must_use]
pub fn greetings() -> Vec<&'static str> {
    GREETINGS
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect()
}

/// Greeting `line` with `name` and `town` filled in.
#[must_use]
pub fn fill(line: &str, name: &str, town: &str) -> String {
    line.replace("{name}", name).replace("{town}", town)
}

fn greeting_on(w: &World) -> bool {
    w.ai_players
        .advocate_greeting_override
        .unwrap_or_else(|| super::settings().advocate_greeting)
}

/// Advocate `id` greets, once a server run, each real player who comes within 15 m: it faces
/// them, waves and sends a tell. None who is dead or in portal space. `real` is the real players
/// online.
pub fn greet(w: &mut World, id: u32, p: ObjectGuid, real: &[ObjectGuid]) {
    if real.is_empty() || !greeting_on(w) {
        return;
    }
    let Some(here) = w.objects.get(p).and_then(|o| o.location()) else {
        return;
    };
    let who = real.iter().copied().find(|g| {
        !w.ai_players.greeted.contains(&(id, g.full()))
            && w.objects.get(*g).is_some_and(|o| {
                !o.wo.world_object.teleporting
                    && !crate::world_objects::monster_combat::is_dead(o)
                    && o.location()
                        .and_then(|at| super::chat::metres(&here, &at))
                        .is_some_and(|d| d <= GREETS)
            })
    });
    let Some(g) = who else {
        return;
    };
    w.ai_players.greeted.insert((id, g.full()));
    walk::turn_to(w, id, p, g);
    super::commands::emote(w, p, "wave");
    let lines = greetings();
    if lines.is_empty() {
        return;
    }
    let last = w.ai_players.greeting_last.get(&id).copied();
    let mut i = w.ai_players.below(lines.len());
    if Some(i) == last {
        i = (i + 1 + w.ai_players.below(lines.len() - 1)) % lines.len();
    }
    w.ai_players.greeting_last.insert(id, i);
    let me = crate::world_objects::player::player_name(w, p).unwrap_or_default();
    let me = me.trim_start_matches(super::MARKER);
    let town = w
        .ai_players
        .bots
        .get(&id)
        .map_or_else(String::new, |b| towns::get(w, b.town).name);
    let text = fill(lines[i], me, &town);
    super::chat::speak(w, id, g, super::chat::Channel::Tell, &text);
    let whom = crate::world_objects::player::player_name(w, g).unwrap_or_default();
    journal::note(w, id, Event::Greeted { whom });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_greeting_is_short_and_fills_cleanly() {
        let lines = greetings();
        assert_eq!(lines.len(), 100);
        for l in lines {
            let filled = fill(l, "Advocate Tharn", "MacNiall's Freehold");
            assert!(filled.chars().count() < 200, "{filled}");
            assert!(!filled.starts_with('@') && !filled.starts_with('/'), "{l}");
            assert!(!filled.contains('{') && !filled.contains('}'), "{l}");
        }
    }

    #[test]
    fn posts_are_names_and_map_coordinates() {
        let p = parse_posts("Holtburg=42.1N 33.6E, Yaraq = 21.5S 1.5W, bad, Arwic=1N");
        assert_eq!(p.get("holtburg"), Some(&(42.1, 33.6)));
        assert_eq!(p.get("yaraq"), Some(&(-21.5, -1.5)));
        assert_eq!(p.len(), 2);
        assert!(is_landmark("Statue of Asheron") && is_landmark("Town Well"));
        assert!(!is_landmark("Wellington"));
    }
}
