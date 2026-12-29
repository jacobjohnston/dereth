//! `battle`: stages a battle for a load test, says how it goes and clears it away, and the maker
//! of its faux players, built as playtest characters are and saved nowhere. Not ACE
//! (V-faux-player-battles).

use std::collections::BTreeMap;

use dereth_progression::order::{Gear, Order, ORDER_VERSION};
use dereth_progression::Extras;
use empyrean_common::random::with_seed;
use empyrean_entity::enums::{AccessLevel, ChatMessageType};
use empyrean_entity::Position;
use empyrean_net::SessionId;
use empyrean_world::ai_players::names;
use empyrean_world::staged_battles::{self, fighters, Draw};
use empyrean_world::World;

use super::ai_players::{offered, random_look};
use super::playtest_character;
use crate::command_handler_attribute::CommandHandlerAttribute;
use crate::command_handler_flag::CommandHandlerFlag;
use crate::command_handler_info::CommandHandlerInfo;
use crate::command_parameter_helpers::try_parse_position;
use crate::handlers::command_handler_helper::write_output_info;

/// The `battle` row (a new name, added after ACE's rows).
#[must_use]
pub fn command_handlers() -> Vec<CommandHandlerInfo> {
    let (handler, handler_name) = crate::handler!(handle);
    vec![CommandHandlerInfo {
        handler,
        handler_name,
        attribute: CommandHandlerAttribute::with_count(
            "battle",
            AccessLevel::Admin,
            CommandHandlerFlag::None,
            0,
            "Stages a battle of monsters against creatures and faux players, says how it goes, or clears it away. Nothing in it is saved. Safe on keeps you out of the fight.",
            "[start <name> [minutes] [at <coordinates>]|stop|status|list|preview <name> [at <coordinates>]|safe [on|off]]",
        ),
    }]
}

/// The place after `at`, as `42.1N 33.6E`, taken off the end of `words`.
fn place(w: &mut World, words: &mut Vec<String>) -> Result<Option<Position>, String> {
    let Some(i) = words.iter().position(|p| p.eq_ignore_ascii_case("at")) else {
        return Ok(None);
    };
    let at = words.split_off(i).split_off(1).join(" ");
    let at: Vec<String> = at
        .split([',', ' '])
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if at.len() != 2 {
        return Err("Give the place as 42.1N 33.6E.".into());
    }
    try_parse_position(w, &at, 0).map(Some)
}

pub fn handle(w: &mut World, session: Option<SessionId>, parameters: &[String]) {
    for line in answer(w, session, parameters) {
        write_output_info(w, session, &line, ChatMessageType::Broadcast);
    }
}

fn answer(w: &mut World, session: Option<SessionId>, parameters: &[String]) -> Vec<String> {
    let me = session.and_then(|s| w.sessions.player(s));
    let word = parameters
        .first()
        .map_or("status".to_owned(), |p| p.to_ascii_lowercase());
    let mut rest: Vec<String> = parameters.iter().skip(1).cloned().collect();
    let at = match place(w, &mut rest) {
        Ok(at) => at,
        Err(e) => return vec![e],
    };
    let name = rest.first().cloned().unwrap_or_default();
    match word.as_str() {
        "start" | "preview" if name.is_empty() => {
            vec![format!(
                "Say which: @battle {word} <name>. @battle list names them."
            )]
        }
        "start" => {
            let minutes = match rest.get(1).map(|m| m.parse::<u32>()) {
                None => None,
                Some(Ok(m)) => Some(m),
                Some(Err(_)) => return vec!["The minutes are not a number.".into()],
            };
            match staged_battles::start(w, &name, me, at, minutes) {
                Ok(text) => {
                    let safe = me.map(|p| safety(staged_battles::is_safe(w, p)).to_owned());
                    std::iter::once(text).chain(safe).collect()
                }
                Err(e) => vec![e],
            }
        }
        "preview" => match staged_battles::preview(w, &name, me, at) {
            Ok(lines) => lines,
            Err(e) => vec![e],
        },
        "stop" => {
            vec![staged_battles::stop(w, "it was stopped")
                .unwrap_or_else(|| "No battle is on.".into())]
        }
        "status" => staged_battles::status(w),
        "list" => match staged_battles::presets() {
            Ok(all) => all
                .iter()
                .map(|p| format!("{}: {}", p.name, p.about))
                .collect(),
            Err(e) => vec![e],
        },
        "safe" => {
            let Some(me) = me else {
                return vec!["Only someone in the world can be kept out of a battle.".into()];
            };
            match name.to_ascii_lowercase().as_str() {
                "" => {}
                "on" => staged_battles::set_safe(w, me, true),
                "off" => staged_battles::set_safe(w, me, false),
                _ => return vec!["Say @battle safe on or @battle safe off.".into()],
            }
            vec![safety(staged_battles::is_safe(w, me)).into()]
        }
        _ => vec!["Usage: @battle start, stop, status, list, preview or safe.".into()],
    }
}

fn safety(on: bool) -> &'static str {
    if on {
        "You are kept out of battles: no monster in one can target or hurt you."
    } else {
        "You are not kept out of battles: their monsters can attack you. @battle safe on changes that."
    }
}

/// The kinds of player this world has, as its archetypes.
fn kinds(w: &World) -> Vec<String> {
    offered(w).into_iter().map(|a| a.id).collect()
}

/// Makes a faux player to copy: the playtest character `asked` describes, of a heritage, gender
/// and look its seed draws, with gear of its level.
fn make(w: &mut World, asked: &fighters::Order) -> Result<fighters::Template, String> {
    let archetype = offered(w)
        .into_iter()
        .find(|a| a.id == asked.kind)
        .ok_or("the world has none")?;
    let mut mix = asked.seed ^ u64::from(asked.outfit).rotate_left(32) ^ u64::from(asked.level);
    for b in asked.kind.bytes() {
        mix = mix.wrapping_mul(31).wrapping_add(u64::from(b));
    }
    let mut draw = Draw::new(mix);
    let all = names::all();
    let who = all[draw.below(all.len())];
    let seed = draw.seed();
    let order = Order {
        version: ORDER_VERSION,
        hash: format!("staged battle {}", archetype.id),
        level: asked.level,
        plan: archetype.plan,
        heritage: Some(who.heritage),
        gender: Some(who.gender),
        gear: Gear::Level,
        seed,
        items: Vec::new(),
        kit: Vec::new(),
        place_tier: None,
        slots: BTreeMap::new(),
        extras: Extras::default(),
    };
    let look = random_look(w, who.heritage, who.gender, seed);
    let body = (who.heritage, who.gender);
    let (player, items, record) = with_seed(seed, || {
        playtest_character::unsaved(w, who.name, &order, body, look)
    })?;
    Ok(fighters::Template {
        player,
        items,
        record,
        heritage: who.heritage,
        gender: who.gender,
    })
}

/// Sets how a battle's faux players are made.
pub fn install() {
    fighters::set_maker(fighters::Maker {
        kinds,
        ready: playtest_character::gear::prepare,
        make,
    });
}
