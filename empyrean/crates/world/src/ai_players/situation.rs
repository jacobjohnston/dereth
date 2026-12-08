//! What an AI Player knows when someone speaks to it, read from the world as it stands, as
//! sections of `key: value`: its own sheet and state, what it can do, the speaker, its fellowship,
//! the monsters round it (each with a handle a command can name) and the people and places near.
//! Numbers are rounded so a section only changes when something worth telling does.

use empyrean_entity::enums::{PropertyInt, PropertyString, Skill, SkillAdvancementClass};
use empyrean_entity::{ObjectGuid, Position};

use super::{buff, dossier, hunt, towns, walk};
use crate::world_objects::entity::creature_attribute::StatCtx;
use crate::world_objects::{monster_combat, player_fellowship};
use crate::World;
use dereth_primitives::num::math as m;

/// Metres round an AI Player within which it reports monsters, people and places.
const AROUND: f32 = 45.0;
/// The most monsters reported.
const MOST_MONSTERS: usize = 12;
/// Buffs the speaker lacks that are named, the ones they want most.
const LACKED_SHOWN: usize = 8;
/// Skills shown on a sheet.
const SKILLS_SHOWN: usize = 6;
/// Monster handles a conversation remembers.
const HANDLES_KEPT: usize = 64;

/// The handles commands name monsters by, `m1`, `m2`...: each given once in a conversation and
/// never given again; `nearest` lists those last reported, nearest first.
#[derive(Debug, Clone, Default)]
pub struct Handles {
    known: Vec<(u32, ObjectGuid)>,
    next: u32,
    pub nearest: Vec<ObjectGuid>,
    /// Item handles: `s1`... its goods, `t1`... the speaker's in a trade window.
    items: Vec<(char, u32, ObjectGuid)>,
    next_item: [u32; 2],
}

impl Handles {
    /// `g`'s handle, given now if it has none.
    pub fn handle(&mut self, g: ObjectGuid) -> String {
        if let Some((n, _)) = self.known.iter().find(|(_, k)| *k == g) {
            return format!("m{n}");
        }
        self.next += 1;
        self.known.push((self.next, g));
        if self.known.len() > HANDLES_KEPT {
            self.known.remove(0);
        }
        format!("m{}", self.next)
    }

    /// Item `g`'s handle with `prefix` (`s` or `t`), given now if it has none.
    pub fn item(&mut self, prefix: char, g: ObjectGuid) -> String {
        if let Some((_, n, _)) = self.items.iter().find(|(c, _, k)| *c == prefix && *k == g) {
            return format!("{prefix}{n}");
        }
        let slot = usize::from(prefix != 's');
        self.next_item[slot] += 1;
        let n = self.next_item[slot];
        self.items.push((prefix, n, g));
        if self.items.len() > HANDLES_KEPT {
            self.items.remove(0);
        }
        format!("{prefix}{n}")
    }

    /// What item handle `h` names.
    #[must_use]
    pub fn find_item(&self, h: &str) -> Option<ObjectGuid> {
        let h = h.trim();
        let prefix = h.chars().next()?;
        let n: u32 = h.get(1..)?.parse().ok()?;
        self.items
            .iter()
            .find(|(c, k, _)| *c == prefix && *k == n)
            .map(|(_, _, g)| *g)
    }

    /// What handle `h` names.
    #[must_use]
    pub fn find(&self, h: &str) -> Option<ObjectGuid> {
        let n: u32 = h.trim().strip_prefix('m')?.parse().ok()?;
        self.known.iter().find(|(k, _)| *k == n).map(|(_, g)| *g)
    }
}

/// The sections, in order. `world` and `me` are sent once a conversation, the rest when changed;
/// `them.ties`, `them.gear`, `them.quests`, `party`, `foes` and `near` are `none` when empty.
pub fn sections(
    w: &mut World,
    bot: ObjectGuid,
    speaker: ObjectGuid,
    handles: &mut Handles,
    said: &str,
) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let Some(here) = w.objects.get(bot).and_then(|o| o.location()) else {
        return out;
    };
    out.push(("world", era(w).to_owned()));
    out.push(("me", me(w, bot)));
    out.push(("me.now", me_now(w, bot, speaker, &here)));
    out.push(("can", abilities(w, bot, speaker)));
    let mut them = dossier::sheet(w, speaker);
    if crate::world_objects::player_properties::is_plussed(w, speaker) {
        them.push_str("; staff");
    }
    out.push(("them", them));
    let speaker_at = w.objects.get(speaker).and_then(|o| o.location());
    let where_they_are = speaker_at
        .as_ref()
        .and_then(|at| bearing(&here, at))
        .unwrap_or_else(|| "far".to_owned());
    let them_now = dossier::now(w, speaker, &where_they_are);
    out.push((
        "them.now",
        format!("{them_now}{}", fighting_them(w, speaker)),
    ));
    out.push(("them.ties", dossier::ties(w, speaker)));
    out.push(("them.gear", dossier::gear(w, speaker)));
    out.push(("them.quests", dossier::quests(w, speaker)));
    out.push(("party", party(w, bot, &here)));
    let foes = monsters(w, bot, speaker, &here, speaker_at.as_ref());
    handles.nearest = foes.iter().map(|(g, _)| *g).collect();
    let foes: Vec<String> = foes
        .into_iter()
        .map(|(g, line)| format!("{} {line}", handles.handle(g)))
        .collect();
    out.push(("foes", none_or(&foes)));
    out.push(("near", none_or(&around(w, bot, speaker, &here))));
    let trading = super::trade::with(w, bot.full(), speaker);
    if trading || super::trade::speaks_of_trade(said) {
        out.push(("stock", super::trade::stock_line(w, bot, handles)));
    }
    if trading {
        out.push((
            "trade",
            super::trade::trade_line(w, bot.full(), speaker, handles),
        ));
    }
    out
}

fn none_or(list: &[String]) -> String {
    if list.is_empty() {
        "none".to_owned()
    } else {
        list.join("; ")
    }
}

pub(super) fn era(w: &World) -> &'static str {
    match w.era.id {
        dereth_primitives::era::EraId::Launch => "Dereth as it was at launch, November 1999",
        dereth_primitives::era::EraId::Infiltration => {
            "Dereth in February 2005, the Infiltration patch"
        }
        dereth_primitives::era::EraId::Eor => "Dereth at the end of retail, early 2017",
        dereth_primitives::era::EraId::NewDereth => {
            "New Dereth, a new world on the land after the Devastation, from 498 P.Y."
        }
    }
}

fn name(w: &World, g: ObjectGuid) -> String {
    crate::world_objects::player::player_name(w, g)
        .or_else(|| super::name_of(w, g))
        .unwrap_or_default()
        .trim_start_matches(super::MARKER)
        .to_owned()
}

pub(super) fn heritage(h: i32) -> &'static str {
    match h {
        1 => "Aluvian",
        2 => "Gharu'ndim",
        3 => "Sho",
        4 => "Viamontian",
        5 => "Umbraen",
        6 => "Gear Knight",
        7 => "Tumerok",
        8 => "Lugian",
        9 => "Empyrean",
        10 => "Penumbraen",
        11 => "Undead",
        _ => "of unknown heritage",
    }
}

/// Map coordinates as `40.1N 33.2E`.
#[must_use]
pub fn coords(ns: f64, ew: f64) -> String {
    format!(
        "{:.1}{} {:.1}{}",
        ns.abs(),
        if ns < 0.0 { 'S' } else { 'N' },
        ew.abs(),
        if ew < 0.0 { 'W' } else { 'E' }
    )
}

/// Percent rounded to 10.
fn pct10(now: u32, most: u32) -> u32 {
    let p = now.saturating_mul(100).checked_div(most).unwrap_or(0);
    (p + 5) / 10 * 10
}

/// Health, stamina and mana as percents rounded to 10.
pub(super) fn vitals(w: &mut World, g: ObjectGuid) -> [u32; 3] {
    let Some(o) = w.objects.get(g) else {
        return [0; 3];
    };
    let all = [o.health(), o.stamina(), o.mana()];
    let now = all.map(|v| v.current(o));
    let most = all.map(|v| v.max_value(&mut StatCtx::in_world(w, g)));
    [
        pct10(now[0], most[0]),
        pct10(now[1], most[1]),
        pct10(now[2], most[2]),
    ]
}

fn health(w: &mut World, g: ObjectGuid) -> u32 {
    vitals(w, g)[0]
}

/// The best trained skills with their values, best first.
fn skills(w: &mut World, g: ObjectGuid) -> String {
    let trained: Vec<(Skill, bool)> = w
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
    let mut skills: Vec<(u32, String)> = trained
        .into_iter()
        .filter_map(|(skill, spec)| {
            let value = w
                .objects
                .get_mut(g)
                .and_then(|o| o.get_creature_skill(skill, false))?
                .current(w, g);
            Some((
                value,
                format!("{skill}{} {value}", if spec { " (spec)" } else { "" }),
            ))
        })
        .collect();
    skills.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let skills: Vec<String> = skills
        .into_iter()
        .take(SKILLS_SHOWN)
        .map(|(_, s)| s)
        .collect();
    if skills.is_empty() {
        "none".to_owned()
    } else {
        skills.join(", ")
    }
}

/// The AI Player's own sheet: who it is, its part, its skills and what it wields.
fn me(w: &mut World, bot: ObjectGuid) -> String {
    let Some(o) = w.objects.get(bot) else {
        return String::new();
    };
    let gender = if o.get_property(PropertyInt::Gender) == Some(2) {
        "woman"
    } else {
        "man"
    };
    let level = o.level().unwrap_or(1);
    let heritage = heritage(o.get_property(PropertyInt::HeritageGroup).unwrap_or(0));
    let wields = crate::world_objects::creature_equipment::get_equipped_weapon(w, bot, true)
        .or_else(|| crate::world_objects::creature_equipment::get_equipped_wand(w, bot))
        .or_else(|| crate::world_objects::creature_equipment::get_equipped_missile_weapon(w, bot))
        .and_then(|g| super::name_of(w, g));
    format!(
        "{}, level {level} {heritage} {gender}; {}; skills {}; wields {}",
        name(w, bot),
        role(w, bot, level),
        skills(w, bot),
        wields.unwrap_or_else(|| "nothing".to_owned())
    )
}

/// An Advocate's part, or an ordinary adventurer's experience by level.
fn role(w: &World, bot: ObjectGuid, level: i32) -> String {
    if let Some(b) = w.ai_players.bots.get(&bot.full()).filter(|b| b.advocate) {
        return format!(
            "Advocate of {}, at its post at the town's centre",
            towns::get(w, b.town).name
        );
    }
    let experience = match level {
        ..=10 => "new to Dereth, a few weeks in",
        11..=30 => "a few months of adventuring",
        31..=60 => "a seasoned adventurer",
        61..=100 => "a veteran who has seen a good deal of Dereth",
        _ => "a long-time veteran who has seen most of Dereth",
    };
    format!("ordinary adventurer, {experience}")
}

/// The AI Player's vitals, where it is, what it is doing and its stance.
fn me_now(w: &mut World, bot: ObjectGuid, speaker: ObjectGuid, here: &Position) -> String {
    let [h, s, mn] = vitals(w, bot);
    let mut place = place(w, here);
    if !place.contains(" near ") && !place.starts_with("near ") && !place.contains("dungeon") {
        let (ns, ew) = super::map_coords(here);
        place = format!("{place} at {}", coords(ns, ew));
    }
    if let Some(mark) = landmark(w, bot, here) {
        place = format!("{place}, by {mark}");
    }
    let doing = doing(w, bot, speaker);
    let stance = w
        .ai_players
        .bots
        .get(&bot.full())
        .and_then(|b| b.fellow.as_ref())
        .map_or("none", |f| f.stance.as_str());
    format!("hp {h}% st {s}% mn {mn}%; {place}; {doing}; stance {stance}")
}

/// The nearest named place to the AI Player within 45 m: a lifestone, portal or shop.
fn landmark(w: &World, bot: ObjectGuid, here: &Position) -> Option<String> {
    let lb = w.objects.get(bot)?.current_landblock?;
    let l = w.landblock_manager.landblocks.get(lb)?;
    let mut best: Option<(f64, String)> = None;
    for g in l.get_all_world_objects_for_diagnostics() {
        let Some(o) = w.objects.get(g) else { continue };
        let kind = match o.biota.weenie_type {
            empyrean_entity::enums::WeenieType::Portal => "the portal",
            empyrean_entity::enums::WeenieType::LifeStone => "the lifestone",
            empyrean_entity::enums::WeenieType::Vendor => "the shop of",
            _ => continue,
        };
        let Some(d) = o.location().and_then(|at| super::chat::metres(here, &at)) else {
            continue;
        };
        if d > f64::from(AROUND) || best.as_ref().is_some_and(|(b, _)| *b <= d) {
            continue;
        }
        let title = o.get_property(PropertyString::Name).unwrap_or_default();
        let said = if kind == "the lifestone" {
            kind.to_owned()
        } else {
            format!("{kind} {title}")
        };
        best = Some((d, said));
    }
    best.map(|(_, s)| s)
}

/// Where a position is: the town it is in, map coordinates, or a dungeon.
fn place(w: &mut World, at: &Position) -> String {
    let said = super::journal::place(w, at);
    if at.indoors() && said != "in a dungeon" {
        format!("{said}, inside a building")
    } else {
        said
    }
}

/// What an AI Player is doing, as it would say it.
fn doing(w: &World, bot: ObjectGuid, player: ObjectGuid) -> String {
    let Some(b) = w.ai_players.bots.get(&bot.full()) else {
        return String::new();
    };
    let mut out = if let Some((whom, left)) = super::escort::escorting(w, bot.full()) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let left = left.ceil() as u32;
        format!(
            "escorting {}: heals and buffs only, no fighting, {left} min left, then back to town",
            if whom == player {
                "the speaker".to_owned()
            } else {
                name(w, whom)
            }
        )
    } else if let Some(f) = &b.fellow {
        if f.follow == player {
            "following the speaker".to_owned()
        } else {
            format!("following {}", name(w, f.follow))
        }
    } else if let Some(h) = &b.hunt {
        let (ns, ew) = hunt::map_centre(h.ground);
        if h.target.is_some() {
            format!("fighting on its hunting ground near {}", coords(ns, ew))
        } else {
            format!("hunting near {}", coords(ns, ew))
        }
    } else if b.buffing.is_some() {
        "buffing someone".to_owned()
    } else {
        format!(
            "going about {}: shops, the lifestone, chatting",
            towns::get(w, b.town).name
        )
    };
    if player_fellowship::fellowship(w, bot).is_some() {
        let with_them =
            player_fellowship::fellowship(w, bot) == player_fellowship::fellowship(w, player);
        out.push_str(if with_them {
            ", in a fellowship with the speaker"
        } else {
            ", in a fellowship"
        });
    }
    if b.hold_until > super::now(w) {
        out.push_str(", waiting where it stands as asked");
    }
    out
}

/// What an AI Player can do for others: heal, buff (and which of its buffs the speaker lacks),
/// and how it fights.
fn abilities(w: &mut World, bot: ObjectGuid, speaker: ObjectGuid) -> String {
    if super::advocates::is(w, bot) {
        return advocate_abilities(w, bot, speaker);
    }
    let caster = crate::world_objects::creature_equipment::get_equipped_wand(w, bot).is_some();
    let mut out = Vec::new();
    if caster {
        let heals: Vec<&str> = ["health", "stamina", "mana"]
            .into_iter()
            .filter(|k| super::commands::boost_spell(w, bot, k).is_some())
            .collect();
        out.push(if heals.is_empty() {
            "heal none".to_owned()
        } else {
            format!("restore others' {}", heals.join(", "))
        });
        let buffs = buff::buffs_of(w, bot);
        let lacked: Vec<u32> = buffs
            .iter()
            .copied()
            .filter(|s| buff::wanted(w, speaker, *s) && buff::lacks(w, speaker, *s))
            .collect();
        let n = lacked.len();
        let names: Vec<String> = buff::most_wanted(w, speaker, lacked, LACKED_SHOWN)
            .into_iter()
            .map(|s| {
                crate::entity::spell::Spell::new(w, s, false)
                    .name()
                    .to_string()
            })
            .collect();
        out.push(if n == 0 {
            format!("{} buffs, speaker has them all", buffs.len())
        } else {
            format!(
                "{} buffs, speaker lacks {n}, wants most {}",
                buffs.len(),
                names.join(", ")
            )
        });
    } else {
        out.push("no caster held, so no heals or buffs".to_owned());
    }
    if let Some(line) = super::escort::can_line(w, bot.full(), speaker) {
        out.push(line);
    }
    out.push(
        match hunt::style(w, bot) {
            hunt::Style::Melee => "fights in melee",
            hunt::Style::Missile => "fights with a bow",
            hunt::Style::Magic(_) => "fights with war magic",
        }
        .to_owned(),
    );
    out.join("; ")
}

/// An Advocate's `can` line: its buffs, which go on at once on the speaker and their fellows
/// within reach.
fn advocate_abilities(w: &mut World, bot: ObjectGuid, speaker: ObjectGuid) -> String {
    let level = buff::advocate_level(w, bot.full());
    if level == 0 {
        return "no buffs or heals on this server".to_owned();
    }
    let all = buff::advocate_buffs(w, level).len();
    let lacked: Vec<u32> = buff::advocate_offer(w, bot.full(), speaker, "")
        .into_iter()
        .map(|(s, _)| s)
        .collect();
    let n = lacked.len();
    let names: Vec<String> = buff::most_wanted(w, speaker, lacked, LACKED_SHOWN)
        .into_iter()
        .map(|s| {
            crate::entity::spell::Spell::new(w, s, false)
                .name()
                .to_string()
        })
        .collect();
    let mut out = format!(
        "{all} level {level} buffs for the body, weapon and shield, put on at once with `buff`, \
         no heals"
    );
    if n == 0 {
        out.push_str("; speaker has them all");
    } else {
        out.push_str(&format!(
            "; speaker lacks {n}, wants most {}",
            names.join(", ")
        ));
    }
    let reach = buff::ADVOCATE_REACH;
    let close = super::body_distance(w, bot, speaker).is_some_and(|d| d <= reach);
    out.push_str(&if close {
        "; speaker is close enough to buff".to_owned()
    } else {
        format!("; speaker is too far to buff: ask them to come within {reach:.0} m")
    });
    // Their fellows within reach get the same buffs from the same `buff`.
    let (near, far) = buff::advocate_group(w, bot.full(), speaker);
    let near: Vec<String> = near
        .into_iter()
        .filter(|g| *g != speaker)
        .map(|g| {
            let lacks = buff::advocate_offer(w, bot.full(), g, "").len();
            if lacks == 0 {
                format!("{} (has them all)", name(w, g))
            } else {
                format!("{} (lacks {lacks})", name(w, g))
            }
        })
        .collect();
    let far: Vec<String> = far
        .into_iter()
        .filter(|g| *g != speaker)
        .map(|g| name(w, g))
        .collect();
    if !near.is_empty() {
        out.push_str(&format!(
            "; `buff` also covers their fellows within {reach:.0} m: {}",
            near.join(", ")
        ));
    }
    if !far.is_empty() {
        out.push_str(&format!("; fellows too far to buff: {}", far.join(", ")));
    }
    out
}

/// Distance rounded to 5 m and compass point from `from` to `to`, when near enough to tell.
fn bearing(from: &Position, to: &Position) -> Option<String> {
    if from.indoors() != to.indoors() && from.landblock() != to.landblock() {
        return None;
    }
    let (a, b) = (walk::global(from), walk::global(to));
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let d = m::hypotf(dx, dy);
    if d > 500.0 {
        return None;
    }
    if d < 3.0 {
        return Some("beside you".to_owned());
    }
    let angle = m::atan2f(dx, dy).to_degrees().rem_euclid(360.0);
    const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let point = POINTS[((angle + 22.5) / 45.0) as usize % 8];
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let five = (((d / 5.0) + 0.5) as u32).max(1) * 5;
    Some(format!("{five} m {point}"))
}

/// What is fighting `g`, if anything.
fn fighting_them(w: &World, g: ObjectGuid) -> String {
    let Some(at) = w.objects.get(g).and_then(|o| o.location()) else {
        return String::new();
    };
    let Some(h) = w.objects.get(g).and_then(|o| o.phys) else {
        return String::new();
    };
    let attackers: Vec<String> =
        crate::physics::object_maint::get_visible_objects_values_of_type_creature(w, h)
            .into_iter()
            .filter(|c| {
                w.objects
                    .get(*c)
                    .is_some_and(|o| !o.is_player() && !monster_combat::is_dead(o))
                    && monster_combat::attack_target(w, *c) == Some(g)
            })
            .filter(|c| {
                w.objects
                    .get(*c)
                    .and_then(|o| o.location())
                    .and_then(|l| bearing(&at, &l))
                    .is_some()
            })
            .map(|c| name(w, c))
            .collect();
    if attackers.is_empty() {
        String::new()
    } else {
        format!("; attacked by {}", attackers.join(", "))
    }
}

/// The AI Player's fellows: name, level, health and where.
fn party(w: &mut World, bot: ObjectGuid, here: &Position) -> String {
    let Some(fs) = player_fellowship::fellowship(w, bot) else {
        return "none".to_owned();
    };
    let members = crate::entity::fellowship::get_fellowship_members_read_only(w, &fs);
    let mut lines = Vec::new();
    for g in members.into_iter().filter(|g| *g != bot) {
        let Some((level, at)) = w
            .objects
            .get(g)
            .and_then(|o| Some((o.level().unwrap_or(1), o.location()?)))
        else {
            continue;
        };
        let hp = health(w, g);
        lines.push(format!(
            "{} L{level} hp {hp}% {}",
            name(w, g),
            bearing(here, &at).unwrap_or_else(|| "far".to_owned())
        ));
    }
    none_or(&lines)
}

/// The monsters round the AI Player, nearest first: each one's name, level, health, where it is,
/// whom it fights, and `theirs` when someone outside the AI Player's company has hurt it.
fn monsters(
    w: &mut World,
    bot: ObjectGuid,
    speaker: ObjectGuid,
    here: &Position,
    speaker_at: Option<&Position>,
) -> Vec<(ObjectGuid, String)> {
    let mut company = company(w, bot);
    if !company.contains(&speaker) {
        company.push(speaker);
    }
    // What the AI Player sees, and what the speaker sees.
    let mut seen: Vec<ObjectGuid> = Vec::new();
    for g in [bot, speaker] {
        if let Some(h) = w.objects.get(g).and_then(|o| o.phys) {
            for c in crate::physics::object_maint::get_visible_objects_values_of_type_creature(w, h)
            {
                if !seen.contains(&c) {
                    seen.push(c);
                }
            }
        }
    }
    let close = |at: &Position| {
        let near = |from: &Position| {
            let (a, b) = (walk::global(from), walk::global(at));
            (from.indoors() == at.indoors() || from.landblock() == at.landblock())
                .then(|| m::hypotf(a[0] - b[0], a[1] - b[1]))
        };
        [Some(here), speaker_at]
            .into_iter()
            .flatten()
            .filter_map(near)
            .fold(f32::INFINITY, f32::min)
    };
    let mut found: Vec<(f32, ObjectGuid)> = seen
        .into_iter()
        .filter_map(|c| {
            let o = w.objects.get(c)?;
            if o.is_player() || !o.attackable() || monster_combat::is_dead(o) {
                return None;
            }
            if o.get_property(empyrean_entity::enums::PropertyBool::NpcLooksLikeObject)
                .unwrap_or(false)
            {
                return None;
            }
            let at = o.location()?;
            let d = close(&at);
            (d <= AROUND).then_some((d, c))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.truncate(MOST_MONSTERS);
    let mut out = Vec::new();
    for (_, c) in found {
        let hp = health(w, c);
        let Some(o) = w.objects.get(c) else { continue };
        let Some(at) = o.location() else { continue };
        let level = o.get_property(PropertyInt::Level).unwrap_or(0);
        let whom = match monster_combat::attack_target(w, c) {
            Some(t) if t == bot => " fights you".to_owned(),
            Some(t) if w.objects.get(t).is_some_and(|o| o.is_player()) => {
                format!(" fights {}", name(w, t))
            }
            _ => String::new(),
        };
        let others = crate::entity::damage_history::of(w, c)
            .damagers()
            .iter()
            .any(|d| {
                !company.contains(&d.guid) && w.objects.get(d.guid).is_some_and(|o| o.is_player())
            })
            || hunt::claimed_by_real_outside(w, c, &company);
        out.push((
            c,
            format!(
                "{} L{level} hp {hp}% {}{whom}{}",
                name(w, c),
                bearing(here, &at).unwrap_or_else(|| "far".to_owned()),
                if others { " theirs" } else { "" }
            ),
        ));
    }
    out
}

/// The AI Player and those it is with: its fellowship, or whom it follows.
pub fn company(w: &World, bot: ObjectGuid) -> Vec<ObjectGuid> {
    if let Some(fs) = player_fellowship::fellowship(w, bot) {
        return crate::entity::fellowship::get_fellowship_members_read_only(w, &fs);
    }
    let mut out = vec![bot];
    if let Some(f) = w
        .ai_players
        .bots
        .get(&bot.full())
        .and_then(|b| b.fellow.as_ref())
    {
        out.push(f.follow);
    }
    out
}

/// Other real players, and portals, lifestones and shops, round the AI Player.
fn around(w: &World, bot: ObjectGuid, speaker: ObjectGuid, here: &Position) -> Vec<String> {
    let company = company(w, bot);
    let near = |at: &Position| {
        let (a, b) = (walk::global(here), walk::global(at));
        m::hypotf(a[0] - b[0], a[1] - b[1]) <= AROUND
            && (here.indoors() == at.indoors() || here.landblock() == at.landblock())
    };
    let mut out: Vec<String> = super::real_players_online(w)
        .into_iter()
        .filter(|p| *p != speaker && !company.contains(p))
        .filter_map(|p| {
            let at = w.objects.get(p)?.location()?;
            near(&at).then(|| {
                format!(
                    "player {} {}",
                    name(w, p),
                    bearing(here, &at).unwrap_or_default()
                )
            })
        })
        .collect();
    let mut places = Vec::new();
    if let Some(lb) = w.objects.get(bot).and_then(|o| o.current_landblock) {
        if let Some(l) = w.landblock_manager.landblocks.get(lb) {
            for g in l.get_all_world_objects_for_diagnostics() {
                let Some(o) = w.objects.get(g) else { continue };
                let kind = match o.biota.weenie_type {
                    empyrean_entity::enums::WeenieType::Portal => "portal",
                    empyrean_entity::enums::WeenieType::LifeStone => "lifestone",
                    empyrean_entity::enums::WeenieType::Vendor => "shop",
                    _ => continue,
                };
                let Some(at) = o.location() else { continue };
                if !near(&at) {
                    continue;
                }
                let title = o.get_property(PropertyString::Name).unwrap_or_default();
                places.push(format!(
                    "{kind} \"{title}\" {}",
                    bearing(here, &at).unwrap_or_default()
                ));
            }
        }
    }
    places.sort();
    places.truncate(10);
    out.extend(places);
    out
}
