//! A fellow's way to its player when following on foot won't do: back from its lifestone after it
//! dies, after its player through a portal, or when it has lost them. It walks, uses portals as a
//! client's Use does (so their level limits and other asks apply), and casts the recalls it knows
//! through the normal cast path; the server never moves it. The way is the shared journey
//! planner's ([`super::routes::way_for`]).

use std::collections::VecDeque;

use dereth_navigation::{Journey, Leg, Recall, Refusal};
use empyrean_entity::enums::{CombatMode, WeenieType};
use empyrean_entity::{LandblockId, ObjectGuid, Position};

use super::{doors, routes, walk};
use crate::world_objects::{creature_combat, player_combat, player_magic};
use crate::World;

/// Metres from a walk's end that count as there, and from where a portal was planned that it
/// may stand.
const NEAR: f32 = 3.0;
const PORTAL_NEAR: f32 = 8.0;
/// Seconds a portal's use, and a recall's cast, may take to send it on.
const TRIP: f64 = 10.0;
const CAST: f64 = 15.0;
/// Seconds it takes to ready its magic before a cast.
const READY: f64 = 1.5;
/// Metres it must be sent to count as sent on.
const SENT: f32 = 30.0;
/// Walks that end short of where they went before it counts as stuck.
const WALKS: u32 = 3;

/// A portal a player used: the portal, where it stands, its name, and when.
#[derive(Debug, Clone)]
pub struct Taken {
    pub portal: ObjectGuid,
    pub at: Position,
    pub name: String,
    pub when: f64,
}

/// `player` used `portal`, through the server's portal use: noted for the fellows following them.
pub fn portal_used(w: &mut World, portal: ObjectGuid, player: ObjectGuid) {
    if !super::enabled(w) {
        return;
    }
    let Some(at) = w.objects.get(portal).and_then(|o| o.location()) else {
        return;
    };
    let name = super::journal::who(w, portal);
    let when = super::now(w);
    w.ai_players.portals_taken.insert(
        player.full(),
        Taken {
            portal,
            at,
            name,
            when,
        },
    );
}

/// One hop of a journey.
#[derive(Debug, Clone)]
pub enum Hop {
    /// Walk to here.
    Walk(Position),
    /// Use the portal standing here: this one, when known, else the nearest of its class.
    Portal {
        at: Position,
        guid: Option<ObjectGuid>,
        wcid: Option<u32>,
        name: String,
    },
    /// Cast this recall.
    Recall { spell: u32, name: String },
}

/// A journey under way.
#[derive(Debug, Clone)]
pub struct Travel {
    pub hops: VecDeque<Hop>,
    /// Where its player stood when it was planned, and when.
    pub toward: Position,
    pub planned_at: f64,
    /// After its player through the portal they just used.
    pub through: bool,
    /// Since when, and from where, it has been taking the first hop's portal or recall.
    taking: Option<(f64, Position)>,
    tries: u32,
    /// When its magic is ready for a recall's cast.
    ready_at: f64,
    walks: u32,
    /// Portals and recalls it has taken on the way.
    pub taken: u32,
}

/// How a step of a journey went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Going,
    Arrived,
    /// It can't go on, and says so in these words.
    Stuck(String),
    /// A recall that did not send it: plan again without it.
    NoRecall(u32),
}

impl Travel {
    /// Whether it is taking a portal or a recall now, waiting to be sent on.
    #[must_use]
    pub const fn taking(&self) -> bool {
        self.taking.is_some()
    }

    /// Whether any portal or recall is left to take.
    #[must_use]
    pub fn far(&self) -> bool {
        self.hops.iter().any(|h| !matches!(h, Hop::Walk(_)))
    }
}

/// A journey through the portal its player used.
#[must_use]
pub fn through(t: &Taken, toward: Position, now: f64) -> Travel {
    let hop = Hop::Portal {
        at: t.at,
        guid: Some(t.portal),
        wcid: None,
        name: t.name.clone(),
    };
    Travel {
        hops: VecDeque::from([hop]),
        toward,
        planned_at: now,
        through: true,
        taking: None,
        tries: 0,
        ready_at: 0.0,
        walks: 0,
        taken: 0,
    }
}

/// Why no journey was found: only portals that turn it away (in its own words), or none at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoWay {
    Refused(String),
    None,
}

/// AI Player `p`'s journey to `to`, leaving out the recalls `skip`.
pub fn plan(
    w: &mut World,
    p: ObjectGuid,
    to: &Position,
    skip: &[u32],
    now: f64,
) -> Result<Travel, NoWay> {
    match routes::way_for(w, p, to, skip) {
        routes::Way::Journey(j) => hops(&j)
            .map(|hops| Travel {
                hops,
                toward: *to,
                planned_at: now,
                through: false,
                taking: None,
                tries: 0,
                ready_at: 0.0,
                walks: 0,
                taken: 0,
            })
            .ok_or(NoWay::None),
        routes::Way::Refused(why) => Err(NoWay::Refused(
            why.iter()
                .map(|(n, r)| routes::refusal_mine(n, r))
                .collect::<Vec<_>>()
                .join(" "),
        )),
        routes::Way::None => Err(NoWay::None),
    }
}

/// Journey `j` as hops; `None` when it asks what an AI Player does not do (a hand-back, a drop
/// off a ledge, a recall by item or command).
fn hops(j: &Journey) -> Option<VecDeque<Hop>> {
    let mut out = VecDeque::new();
    for leg in &j.legs {
        out.push_back(match leg {
            Leg::Walk { to } => Hop::Walk(position(to)),
            Leg::Portal { edge } => Hop::Portal {
                at: position(&edge.from),
                guid: None,
                wcid: edge.wcid,
                name: edge.name.clone(),
            },
            Leg::Teleport { teleport } => match (teleport.recall, teleport.item) {
                (Recall::Spell(spell), None) => Hop::Recall {
                    spell,
                    name: teleport.name.clone(),
                },
                _ => return None,
            },
            Leg::HandBack { .. } | Leg::Drop { .. } => return None,
        });
    }
    Some(out)
}

/// A planner position as the world's.
fn position(p: &dereth_primitives::Position) -> Position {
    let mut out = Position::new();
    out.set_landblock_id(LandblockId::new(p.cell.0));
    out.position_x = p.frame.origin.x;
    out.position_y = p.frame.origin.y;
    out.position_z = p.frame.origin.z;
    out
}

fn apart(a: &Position, b: &Position) -> f32 {
    let (a, b) = (walk::global(a), walk::global(b));
    dereth_primitives::num::math::hypotf(
        dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1]),
        a[2] - b[2],
    )
}

/// One step of AI Player `id`'s journey `t`.
pub fn step(w: &mut World, id: u32, p: ObjectGuid, t: &mut Travel, now: f64) -> Step {
    let Some(me) = w.objects.get(p).and_then(|o| o.location()) else {
        return Step::Going;
    };
    if let Some((since, from)) = t.taking {
        if apart(&from, &me) > SENT || from.landblock() != me.landblock() {
            t.taking = None;
            t.tries = 0;
            t.walks = 0;
            t.taken += 1;
            t.hops.pop_front();
            return Step::Going;
        }
        let recall = matches!(t.hops.front(), Some(Hop::Recall { .. }));
        if now - since < if recall { CAST } else { TRIP } {
            return Step::Going;
        }
        t.taking = None;
        t.tries += 1;
        if t.tries < 2 {
            return Step::Going;
        }
        return match t.hops.front().cloned() {
            Some(Hop::Recall { spell, .. }) => Step::NoRecall(spell),
            Some(Hop::Portal { guid, name, .. }) => {
                let why = guid.map_or_else(
                    || format!("The {name} turned me away."),
                    |g| why_not(w, g, p, &name),
                );
                Step::Stuck(refused(t.through, &name, &why))
            }
            _ => Step::Going,
        };
    }
    match t.hops.front().cloned() {
        None => Step::Arrived,
        Some(Hop::Walk(to)) => walk_on(w, id, p, &me, &to, t, now),
        Some(Hop::Portal { at, guid, wcid, .. }) => {
            let portal = guid
                .filter(|g| w.objects.contains(*g))
                .or_else(|| portal_at(w, &at, wcid));
            let Some(g) = portal else {
                if apart(&me, &at) > PORTAL_NEAR {
                    return walk_on(w, id, p, &me, &at, t, now).not_arrived();
                }
                return Step::Stuck(stuck(w, &me));
            };
            if doors::in_reach(w, p, g) {
                walk::halt_here(w, id, p);
                doors::use_it(w, id, g);
                t.taking = Some((now, me));
                return Step::Going;
            }
            let there = w.objects.get(g).and_then(|o| o.location()).unwrap_or(at);
            if apart(&me, &there) > PORTAL_NEAR {
                return walk_on(w, id, p, &me, &there, t, now).not_arrived();
            }
            walk::close_in(w, id, p, g, 0.3, now);
            if walk::indoor_failures(w, id) >= 2 {
                walk::forget_indoor(w, id);
                return Step::Stuck(stuck(w, &me));
            }
            Step::Going
        }
        Some(Hop::Recall { spell, .. }) => {
            if player_magic::is_busy(w, p) || now < t.ready_at {
                return Step::Going;
            }
            walk::halt_here(w, id, p);
            if creature_combat::combat_mode(w, p) != CombatMode::Magic {
                player_combat::handle_action_change_combat_mode(
                    w,
                    p,
                    CombatMode::Magic,
                    false,
                    None,
                );
                t.ready_at = now + READY;
                return Step::Going;
            }
            player_magic::handle_action_magic_cast_un_targeted_spell(w, p, spell);
            t.taking = Some((now, me));
            Step::Going
        }
    }
}

impl Step {
    /// A walk toward a portal that ended is not the journey's end.
    fn not_arrived(self) -> Self {
        if self == Self::Arrived {
            Self::Going
        } else {
            self
        }
    }
}

/// A walk on to `to`: outdoors by the land's routes, indoors (or into or out of a building) by a
/// route through the cells.
fn walk_on(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    me: &Position,
    to: &Position,
    t: &mut Travel,
    now: f64,
) -> Step {
    if apart(me, to) <= NEAR && me.indoors() == to.indoors() {
        walk::halt_here(w, id, p);
        if matches!(t.hops.front(), Some(Hop::Walk(_))) {
            t.hops.pop_front();
            t.walks = 0;
        }
        return if t.hops.is_empty() {
            Step::Arrived
        } else {
            Step::Going
        };
    }
    if !me.indoors() && !to.indoors() {
        let g = walk::global(to);
        let outcome = w
            .ai_players
            .bots
            .get(&id)
            .and_then(|b| b.walk.as_ref().map(|wk| wk.outcome));
        match outcome {
            Some(None) => walk::step(w, id, p, now),
            Some(Some(_)) | None => {
                if outcome.is_some() {
                    t.walks += 1;
                }
                if t.walks > WALKS {
                    return Step::Stuck(stuck(w, me));
                }
                walk::go(w, id, [g[0], g[1]], 1.0);
            }
        }
        return Step::Going;
    }
    if walk::walk_through(w, id, p, to, 1.0, now) {
        return Step::Going;
    }
    if walk::indoor_failures(w, id) >= 2 {
        walk::forget_indoor(w, id);
        return Step::Stuck(stuck(w, me));
    }
    Step::Going
}

/// The portal of class `wcid` (any, when not known) standing nearest `at`, within a few metres.
fn portal_at(w: &World, at: &Position, wcid: Option<u32>) -> Option<ObjectGuid> {
    let lb = w
        .landblock_manager
        .landblocks
        .get(LandblockId::new(at.landblock_id().raw() | 0xFFFF))?;
    lb.get_all_world_objects_for_diagnostics()
        .into_iter()
        .filter_map(|g| {
            let o = w.objects.get(g)?;
            (o.biota.weenie_type == WeenieType::Portal
                && wcid.is_none_or(|c| o.biota.weenie_class_id == c))
            .then(|| Some((g, apart(&o.location()?, at))))
            .flatten()
        })
        .filter(|(_, d)| *d <= PORTAL_NEAR)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(g, _)| g)
}

/// Why `portal` turns AI Player `p` away, in its own words.
fn why_not(w: &World, portal: ObjectGuid, p: ObjectGuid, name: &str) -> String {
    let level = w.objects.get(p).and_then(|o| o.level());
    let Some(o) = w.objects.get(portal) else {
        return format!("The {name} turned me away.");
    };
    let why = match (level, o.min_level(), o.max_level()) {
        (Some(l), Some(min), _) if l < min => Some(Refusal::BelowLevel(min)),
        (Some(l), _, Some(max)) if max != 0 && l > max => Some(Refusal::AboveLevel(max)),
        _ => None,
    };
    why.map_or_else(
        || format!("The {name} turned me away."),
        |r| routes::refusal_mine(name, &r),
    )
}

/// What a fellow says when a portal turns it away.
#[must_use]
pub fn refused(through: bool, name: &str, why: &str) -> String {
    if through {
        format!("I can't follow you through the {name}. {why} Come and get me, or let me go.")
    } else {
        format!(
            "I can't get through the {name} on my way to you. {why} Come and get me, or let me go."
        )
    }
}

/// What a fellow says when it is stuck on its way, at `at`.
fn stuck(w: &mut World, at: &Position) -> String {
    format!(
        "I'm stuck on my way to you, here {}. Come and get me, or let me go.",
        super::journal::place(w, at)
    )
}

/// Where AI Player `p` stands at `at`, as it says it: by its lifestone, or here in a town, near
/// map coordinates or in a dungeon.
#[must_use]
pub fn here(w: &mut World, p: ObjectGuid, at: &Position) -> String {
    let place = super::journal::place(w, at);
    let by_stone = w
        .objects
        .get(p)
        .and_then(|o| o.sanctuary())
        .is_some_and(|s| s.landblock() == at.landblock() && apart(&s, at) < 25.0);
    if by_stone {
        return place
            .strip_prefix("in ")
            .filter(|t| *t != "a dungeon")
            .map_or_else(
                || "my lifestone".to_owned(),
                |t| format!("the {t} lifestone"),
            );
    }
    format!("here {place}")
}
