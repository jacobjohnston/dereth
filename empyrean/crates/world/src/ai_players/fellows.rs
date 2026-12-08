//! Fellows: AI Players a real player recruits into a fellowship, or asks to follow them.
//!
//! A fellow follows its player along the player's own path, indoors and into dungeons too,
//! working the doors in its way, and after them through the portals they use. Lost, or back at
//! its lifestone after dying, it travels to them as a player would ([`super::travel`]); with no
//! way, or stuck, it says so once and waits. It fights what fights them (or the fellowship) near
//! its player. In a fellowship it leaves what it kills for its fellows to loot, and logs out when
//! its player leaves the fellowship or logs out; asked to follow outside one, it goes back to what
//! it was doing when told to or when its player logs out.

use std::collections::VecDeque;

use empyrean_entity::{ObjectGuid, Position};

use super::travel::{self, Travel};
use super::{doors, hunt, walk};
use crate::world_objects::{monster_awareness, monster_combat, player_fellowship};
use crate::World;

/// Metres from its player a fellow stops.
const GAP: f32 = 4.0;
/// Metres between the points of a player's path.
const CRUMB: f32 = 1.0;
/// The most points of a player's path kept.
const TRAIL: usize = 400;
/// Metres from its player a monster may be for a fellow to fight it.
const ASSIST: f32 = 35.0;
/// Metres from its player a fellow breaks off a fight to follow.
const LEASH: f32 = 45.0;
/// Metres apart beyond which a fellow has lost its player.
const LOST: f32 = 60.0;
/// Seconds a fellow is lost before it sets off to find its player.
const LOST_FOR: f64 = 8.0;
/// Seconds between plans of a journey as its player moves on, and metres they move to need one.
const REPLAN_EVERY: f64 = 20.0;
const MOVED_ON: f32 = 30.0;
/// Seconds between a waiting fellow's looks for a way to its player.
const RETRY_EVERY: f64 = 30.0;
/// Seconds a journey through its player's portal goes on though they still seem near.
const THROUGH_FOR: f64 = 10.0;
/// Seconds a note of a door shutting its way stands.
const SHUT_FRESH: f64 = 1.5;
/// Metres from where it said it was stuck that count as having got on.
const UNSTUCK: f32 = 8.0;
/// Seconds a fellow lingers after its player has gone.
const LINGER: f64 = 5.0;
/// Metres within which a healer tends its company, and seconds between its rounds of their buffs.
const CARE_RANGE: f32 = 30.0;
const REBUFF_EVERY: f64 = 120.0;
/// Seconds a fellow leaves be a monster it found no way to.
const UNREACHABLE_FOR: f64 = 60.0;
/// Seconds between a fellow's looks for a fight, and between its steps.
const LOOK_EVERY: f64 = 1.0;
const STEP: f64 = 0.5;
/// Seconds a follower outside a fellowship stays with a player who neither moves nor talks to it.
const IDLE_FOR: f64 = 900.0;
/// Metres a player moves to count as moving.
const MOVED: f32 = 5.0;
/// Seconds without a metre gained along its player's path that count as stuck, and seconds a
/// fellow with no way to a player close by waits before it tries again.
const STUCK_AFTER: f64 = 3.0;
const BLOCKED_FOR: f64 = 10.0;

/// How a fellow fights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stance {
    /// Any monster near its player that no one else is fighting.
    Aggressive,
    /// What fights, or was hurt by, its company: the usual.
    Defensive,
    /// Nothing, unless told.
    Passive,
    /// Only what its player aims at or fights, while they are in combat mode, as a pet assists its
    /// owner.
    Assist,
    /// Keeps its company's health, stamina and mana up and their buffs on; fights only what
    /// attacks it.
    Heal,
}

impl Stance {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Aggressive => "aggressive",
            Self::Defensive => "defensive",
            Self::Passive => "passive",
            Self::Assist => "assist",
            Self::Heal => "heal",
        }
    }

    /// The stance a word names.
    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        match word.trim().to_lowercase().as_str() {
            "aggressive" => Some(Self::Aggressive),
            "defensive" | "defend" => Some(Self::Defensive),
            "passive" => Some(Self::Passive),
            "assist" => Some(Self::Assist),
            "heal" | "healer" | "heals" => Some(Self::Heal),
            _ => None,
        }
    }
}

/// A fellow's state.
#[derive(Debug, Clone)]
pub struct Fellow {
    /// The real player it follows, and whether it is in a fellowship with them.
    pub follow: ObjectGuid,
    pub in_fellowship: bool,
    /// The player's path, oldest first.
    trail: VecDeque<Position>,
    /// Where the player stood at its last look.
    seen: Option<Position>,
    /// Its fight, as a hunter's.
    pub fight: hunt::Hunt,
    next_look: f64,
    next_step: f64,
    leaving_at: Option<f64>,
    /// Monsters it found no way to, and until when it leaves them be.
    unreachable: Vec<(ObjectGuid, f64)>,
    /// How it fights.
    pub stance: Stance,
    /// Since when its player has stood still.
    pub still_since: f64,
    /// A healer's next look at its company's vitals, and next round of their buffs.
    next_care: f64,
    next_rebuff: f64,
    /// Asked to come to its player: once there it waits, and stops following.
    pub arrive_then_wait: bool,
    /// When its player last moved 5 m or spoke to it, and where they stood then.
    pub active_at: Option<f64>,
    moved_from: Option<Position>,
    /// Escorting its player: heals and buffs, no fighting.
    pub escort: Option<super::escort::Escort>,
    /// Since when, and from where, it has looked for progress along its player's path; until when
    /// it finds its own way instead, stuck on the path; and until when it waits, finding no way.
    progress: Option<(f64, Position)>,
    off_path_until: f64,
    blocked_until: f64,
    /// Woke at its lifestone after dying.
    pub revived: bool,
    /// Its journey to its player when following on foot won't do, and recalls that failed it.
    pub travel: Option<Travel>,
    skip: Vec<u32>,
    /// Waiting where it is with no way to its player.
    pub stranded: Option<Stranded>,
    /// Since when it has been too far from its player.
    lost_since: Option<f64>,
    /// The time of its player's last portal use it has seen to, from when it began following.
    portal_seen: Option<f64>,
    /// Where it said it was stuck, or had no way, if it has not got on since.
    pub complained: Option<Position>,
    /// The door it pulls a lever for, and the lever.
    lever: Option<(ObjectGuid, ObjectGuid)>,
    /// Portals and recalls it has taken on its journeys.
    pub took: u32,
}

/// A fellow waiting with no way to its player: where they stood at its last look for one, and
/// when it looks again.
#[derive(Debug, Clone)]
pub struct Stranded {
    pub toward: Position,
    next_try: f64,
}

impl Fellow {
    /// Whether recall `spell` failed it on a journey, and is left out of its plans.
    #[must_use]
    pub fn skipped(&self, spell: u32) -> bool {
        self.skip.contains(&spell)
    }

    #[must_use]
    pub fn new(follow: ObjectGuid, in_fellowship: bool) -> Self {
        Self {
            follow,
            in_fellowship,
            trail: VecDeque::new(),
            seen: None,
            fight: hunt::Hunt::new(0),
            next_look: 0.0,
            next_step: 0.0,
            leaving_at: None,
            unreachable: Vec::new(),
            stance: Stance::Defensive,
            still_since: f64::INFINITY,
            next_care: 0.0,
            next_rebuff: 0.0,
            arrive_then_wait: false,
            active_at: None,
            moved_from: None,
            escort: None,
            progress: None,
            off_path_until: 0.0,
            blocked_until: 0.0,
            revived: false,
            travel: None,
            skip: Vec::new(),
            stranded: None,
            lost_since: None,
            portal_seen: None,
            complained: None,
            lever: None,
            took: 0,
        }
    }
}

/// Whether AI Player `bot` joins the fellowship `inviter` asks it into: when it is in the world,
/// free, not an Advocate, the inviter is a real player, and they have room for another companion.
#[must_use]
pub fn will_join(w: &World, inviter: ObjectGuid, bot: ObjectGuid) -> bool {
    let free = w.ai_players.bots.get(&bot.full()).is_some_and(|b| {
        b.stage == super::Stage::InWorld
            && b.placed
            && !b.advocate
            && b.fellow.as_ref().is_none_or(|f| !f.in_fellowship)
    });
    free && !super::is_ai_player(w, inviter.full())
        && super::companions(w, inviter, bot) < super::max_companions(w)
        && (!super::escort::far_above(w, bot, inviter)
            || super::escort::refusal(w, bot.full(), inviter).is_none())
        && w.objects
            .get(bot)
            .is_some_and(|o| !monster_combat::is_dead(o) && !o.wo.world_object.teleporting)
}

/// AI Player `bot` has joined `inviter`'s fellowship: it drops what it was doing and follows them.
pub fn joined(w: &mut World, bot: ObjectGuid, inviter: ObjectGuid) {
    if player_fellowship::fellowship(w, bot).is_none() {
        return;
    }
    let id = bot.full();
    let Some(b) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    let sitting = b.sitting;
    if let Some(h) = b.hunt.take() {
        super::open_corpses(w, &h.loot);
    }
    let Some(b) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    b.fellow = Some(Fellow::new(inviter, true));
    b.buffing = None;
    b.errand = None;
    b.sitting = false;
    walk::halt_here(w, id, bot);
    if sitting {
        walk::stand(w, id, bot);
    }
    let leader = super::journal::who(w, inviter);
    super::journal::note(w, id, super::journal::Event::Joined { leader });
    // Far above them: an escort, and told so when no one speaks for it.
    if super::escort::far_above(w, bot, inviter) {
        let now = super::now(w);
        super::escort::start(w, id, inviter, now);
        if !super::chat::available(w) {
            let name = super::journal::who(w, bot);
            let text = format!(
                "{name} will escort you: it keeps you healed and buffed but won't fight for you, for about {} minutes, then heads back to town.",
                super::escort::minutes(w)
            );
            if let Some(s) = crate::managers::player_manager::player_session(w, inviter) {
                crate::network::chat_packet::send_server_message(
                    w,
                    Some(s),
                    &text,
                    empyrean_entity::enums::ChatMessageType::System,
                );
            }
        }
    }
}

/// Metres between two positions, through the world's metres.
fn apart(a: &Position, b: &Position) -> f32 {
    let (a, b) = (walk::global(a), walk::global(b));
    dereth_primitives::num::math::hypotf(
        dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1]),
        a[2] - b[2],
    )
}

/// A fellow's turn: follow its player, through portals after them, and fight beside them.
pub fn live(w: &mut World, id: u32, p: ObjectGuid, now: f64) {
    let Some(mut f) = w.ai_players.bots.get(&id).and_then(|b| b.fellow.clone()) else {
        return;
    };
    let mine = player_fellowship::fellowship(w, p);
    let online = w.objects.get(f.follow).is_some()
        && crate::managers::player_manager::get_online_player(w, f.follow.full()).is_some();
    if !f.in_fellowship && !online {
        let_go(w, id, p);
        return;
    }
    let follow_on = online
        && (!f.in_fellowship
            || (mine.is_some() && player_fellowship::fellowship(w, f.follow) == mine));
    if !follow_on {
        // Its player gone: the fellowship's leader, if a real player, else log out.
        let leader = mine
            .map(|fs| ObjectGuid::new(fs.leader_guid(w)))
            .filter(|l| {
                *l != f.follow
                    && !super::is_ai_player(w, l.full())
                    && crate::managers::player_manager::get_online_player(w, l.full()).is_some()
            });
        if let Some(leader) = leader {
            f = Fellow::new(leader, true);
        } else {
            let at = *f.leaving_at.get_or_insert(now + LINGER);
            walk::halt_here(w, id, p);
            set(w, id, f);
            if now >= at {
                super::log_out(w, id);
            }
            return;
        }
    }

    let them = f.follow;
    // Outside a fellowship, a player who neither moves nor talks to it a long while is let go.
    if !f.in_fellowship {
        if let Some(at) = w.objects.get(them).and_then(|o| o.location()) {
            if f.moved_from.as_ref().is_none_or(|m| apart(m, &at) > MOVED) {
                f.moved_from = Some(at);
                f.active_at = Some(now);
            }
        }
        if now - *f.active_at.get_or_insert(now) > IDLE_FOR {
            set(w, id, f);
            let_go(w, id, p);
            return;
        }
    }
    // Its player used a portal: after them through it, when near enough to see them go.
    let seen = *f.portal_seen.get_or_insert(now);
    if let Some(t) = w
        .ai_players
        .portals_taken
        .get(&them.full())
        .filter(|t| t.when > seen)
        .cloned()
    {
        f.portal_seen = Some(t.when);
        let near = w
            .objects
            .get(p)
            .and_then(|o| o.location())
            .is_some_and(|m| apart(&m, &t.at) <= LOST);
        if near && f.stranded.is_none() && f.travel.as_ref().is_none_or(|j| !j.taking()) {
            f.trail.clear();
            f.fight.target = None;
            f.lever = None;
            f.travel = Some(travel::through(&t, t.at, now));
        }
    }
    let teleporting = w
        .objects
        .get(them)
        .is_some_and(|o| o.wo.world_object.teleporting);
    if teleporting && f.travel.is_none() {
        // In portal space: wait for them to come out.
        walk::halt_here(w, id, p);
        set(w, id, f);
        return;
    }
    let (Some(their_at), Some(my_at)) = (
        w.objects.get(them).and_then(|o| o.location()),
        w.objects.get(p).and_then(|o| o.location()),
    ) else {
        set(w, id, f);
        return;
    };

    if !teleporting {
        // Out of portal space somewhere else: their path starts again there.
        if f.seen.as_ref().is_some_and(|s| apart(s, &their_at) > 30.0) {
            f.trail.clear();
        }
        if f.seen.as_ref().is_none_or(|s| apart(s, &their_at) > 0.5) {
            f.still_since = now;
        }
        f.seen = Some(their_at);
        if f.trail.back().is_none_or(|c| apart(c, &their_at) >= CRUMB) {
            f.trail.push_back(their_at);
            if f.trail.len() > TRAIL {
                f.trail.pop_front();
            }
        }
    }

    let d = apart(&my_at, &their_at);
    let met = !teleporting
        && d <= LOST
        && (my_at.landblock() == their_at.landblock() || !my_at.indoors() && !their_at.indoors());
    // Got on since it said it was stuck: on its way again, or beside its player.
    if f.complained.as_ref().is_some_and(|c| {
        apart(c, &my_at) > UNSTUCK
            || d <= GAP + 1.0 && now >= f.blocked_until && f.lever.is_none() && f.stranded.is_none()
    }) {
        f.complained = None;
    }
    if std::mem::take(&mut f.revived) {
        f.travel = None;
        f.stranded = None;
        f.lever = None;
        f.lost_since = None;
        f.complained = None;
        if !met {
            head_off(w, id, p, &mut f, &my_at, &their_at, now, true);
        }
    }
    if away(w, id, p, &mut f, &their_at, met, teleporting, now) {
        set(w, id, f);
        return;
    }
    // Lost a while: a journey to them.
    if d > LOST {
        let since = *f.lost_since.get_or_insert(now);
        if now - since >= LOST_FOR {
            f.lost_since = None;
            head_off(w, id, p, &mut f, &my_at, &their_at, now, false);
            set(w, id, f);
            return;
        }
    } else {
        f.lost_since = None;
    }

    hunt::bind(w, p, &mut f.fight, now);

    // Asked to come over: there, it waits a minute and stops following.
    if f.arrive_then_wait && d <= GAP {
        walk::halt_here(w, id, p);
        let in_fellowship = f.in_fellowship;
        f.arrive_then_wait = false;
        set(w, id, f);
        if let Some(b) = w.ai_players.bots.get_mut(&id) {
            b.hold_until = now + 60.0;
            if !in_fellowship {
                b.fellow = None;
            }
        }
        return;
    }

    // The fight: still on, and near its player?
    if let Some(t) = f.fight.target {
        let o = w.objects.get(t);
        let dead = o.is_some_and(monster_combat::is_dead);
        let strayed = o
            .and_then(|o| o.location())
            .is_none_or(|at| apart(&at, &their_at) > LEASH);
        if dead {
            f.fight.kills += 1;
        }
        if dead || strayed || d > LEASH {
            f.fight.target = None;
        }
    }
    f.unreachable.retain(|(_, until)| *until > now);
    f.fight.unseen.retain(|(_, until)| *until > now);
    // Assisting a player in combat mode: onto what they aim at, switching as they do.
    if f.stance == Stance::Assist && f.escort.is_none() && in_combat_mode(w, them) {
        if let Some(t) = aimed_at(w, them).filter(|t| {
            f.fight.target != Some(*t)
                && !f.fight.shuns(*t)
                && !f.unreachable.iter().any(|(g, _)| g == t)
                && (f.in_fellowship || !super::flee::too_strong(w, p, *t))
        }) {
            f.fight.target = Some(t);
        }
    }
    // A healer tends its company first.
    if f.stance == Stance::Heal && f.fight.target.is_none() && care(w, id, p, &mut f, now) {
        set(w, id, f);
        return;
    }
    if f.fight.target.is_none() && now >= f.next_look {
        f.next_look = now + LOOK_EVERY;
        f.fight.target = foe(w, p, &f, &their_at);
    }
    if let Some(t) = f.fight.target {
        hunt::fight(w, id, p, t, &mut f.fight, now);
        // No way to it (another part of a dungeon): leave it be a while.
        if walk::indoor_failures(w, id) >= 2 {
            walk::forget_indoor(w, id);
            f.unreachable.push((t, now + UNREACHABLE_FOR));
            f.fight.target = None;
        }
        set(w, id, f);
        return;
    }

    if door_in_way(w, id, p, &mut f, &their_at, now) {
        set(w, id, f);
        return;
    }
    follow(w, id, p, &mut f, &my_at, &their_at, now);
    set(w, id, f);
}

/// Lines a fellow says when it wakes at its lifestone, as it heads back.
const BACK_LINES: [&str; 3] = [
    "I'm back at my lifestone. I'll make my way back to you.",
    "Back on my feet at the lifestone. Heading your way now.",
    "That one got me. I'm at my lifestone and on my way back to you.",
];
/// What a fellow says when it has lost its player and sets off by portal or recall to find them.
const LOST_LINE: &str = "I lost you. I'm making my way to you now.";

/// AI Player `id`, a fellow, died and is on its way to its lifestone: from there it will make its
/// own way back.
pub fn revived(w: &mut World, id: u32) {
    if let Some(f) = w
        .ai_players
        .bots
        .get_mut(&id)
        .and_then(|b| b.fellow.as_mut())
    {
        f.revived = true;
        f.travel = None;
        f.fight.target = None;
        f.trail.clear();
    }
}

/// Says `line` to its player: in fellowship chat, or by tell outside one.
fn say(w: &mut World, id: u32, f: &Fellow, line: &str) {
    let channel = if f.in_fellowship {
        super::chat::Channel::Fellowship
    } else {
        super::chat::Channel::Tell
    };
    super::chat::speak(w, id, f.follow, channel, line);
}

/// Says it is stuck, or has no way, once until it gets on again.
fn complain(w: &mut World, id: u32, p: ObjectGuid, f: &mut Fellow, line: &str) {
    if f.complained.is_none() {
        f.complained = w.objects.get(p).and_then(|o| o.location());
        say(w, id, f, line);
    }
}

/// Sets off on a journey to its player: back from its lifestone after dying (`died`), or having
/// lost them. With no way, it says so and waits where it is.
#[allow(clippy::too_many_arguments)]
fn head_off(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    f: &mut Fellow,
    my_at: &Position,
    their_at: &Position,
    now: f64,
    died: bool,
) {
    walk::halt_here(w, id, p);
    f.trail.clear();
    f.fight.target = None;
    f.lever = None;
    match travel::plan(w, p, their_at, &f.skip, now) {
        Ok(t) => {
            if died {
                say(
                    w,
                    id,
                    f,
                    BACK_LINES[usize::try_from(id).unwrap_or(0) % BACK_LINES.len()],
                );
            } else if t.far() {
                say(w, id, f, LOST_LINE);
            }
            f.travel = Some(t);
        }
        Err(no) => {
            let from = travel::here(w, p, my_at);
            let back = if died { "back " } else { "" };
            let line = match no {
                travel::NoWay::Refused(why) => format!(
                    "I can't find a way {back}to you from {from} that I can take. {why} Come and get me, or let me go."
                ),
                travel::NoWay::None => format!(
                    "I can't find a way {back}to you from {from}. Come and get me, or let me go."
                ),
            };
            complain(w, id, p, f, &line);
            strand(f, their_at, now);
        }
    }
}

fn strand(f: &mut Fellow, their_at: &Position, now: f64) {
    f.travel = None;
    f.stranded = Some(Stranded {
        toward: *their_at,
        next_try: now + RETRY_EVERY,
    });
}

/// Whether its player has gone on from `then` to `now`, far enough to look for the way again.
fn moved_on(then: &Position, now: &Position) -> bool {
    then.landblock() != now.landblock() || apart(then, now) > MOVED_ON
}

/// Away from its player, on a journey to them or waiting with no way: a turn of that. Answers
/// whether it is still away; back with them (`met`), it follows again.
#[allow(clippy::too_many_arguments)]
fn away(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    f: &mut Fellow,
    their_at: &Position,
    met: bool,
    teleporting: bool,
    now: f64,
) -> bool {
    if let Some(mut t) = f.travel.take() {
        if met && !t.taking() && (!t.through || now - t.planned_at > THROUGH_FOR) {
            walk::halt_here(w, id, p);
            return false;
        }
        // Its player gone on: the way planned again, now and then.
        if !teleporting
            && !t.through
            && !t.taking()
            && now - t.planned_at >= REPLAN_EVERY
            && moved_on(&t.toward, their_at)
        {
            match travel::plan(w, p, their_at, &f.skip, now) {
                Ok(n) => t = n,
                Err(_) => t.planned_at = now,
            }
        }
        if defend(w, id, p, f, now) || door_in_way(w, id, p, f, their_at, now) {
            f.travel = Some(t);
            return true;
        }
        let taken = t.taken;
        match travel::step(w, id, p, &mut t, now) {
            travel::Step::Going => {
                if t.taken > taken {
                    f.complained = None;
                    f.took += 1;
                    if t.through {
                        if let Some(at) = w.objects.get(p).and_then(|o| o.location()) {
                            super::journal::followed(w, id, f.follow, &at);
                        }
                    }
                }
                f.travel = Some(t);
            }
            travel::Step::Arrived => {
                // Where they were: their path from here, or another journey if they went on.
                walk::halt_here(w, id, p);
                f.trail.clear();
            }
            travel::Step::Stuck(line) => {
                walk::halt_here(w, id, p);
                complain(w, id, p, f, &line);
                strand(f, their_at, now);
            }
            travel::Step::NoRecall(spell) => {
                f.skip.push(spell);
                match travel::plan(w, p, their_at, &f.skip, now) {
                    Ok(n) => f.travel = Some(n),
                    Err(_) => {
                        let at = w
                            .objects
                            .get(p)
                            .and_then(|o| o.location())
                            .unwrap_or(*their_at);
                        let from = travel::here(w, p, &at);
                        complain(
                            w,
                            id,
                            p,
                            f,
                            &format!("I can't find a way to you from {from}. Come and get me, or let me go."),
                        );
                        strand(f, their_at, now);
                    }
                }
            }
        }
        return true;
    }
    let Some(mut s) = f.stranded.clone() else {
        return false;
    };
    if met {
        f.stranded = None;
        return false;
    }
    if !defend(w, id, p, f, now) {
        walk::halt_here(w, id, p);
    }
    // Another look for a way now and then, sooner when its player has gone on.
    if !teleporting && now >= s.next_try {
        let gone_on = moved_on(&s.toward, their_at);
        s.next_try = now
            + if gone_on {
                RETRY_EVERY
            } else {
                3.0 * RETRY_EVERY
            };
        s.toward = *their_at;
        // Found, it sets off without a word: it said it was stuck, and says so again only once
        // it has got on.
        if let Ok(t) = travel::plan(w, p, their_at, &f.skip, now) {
            f.stranded = None;
            f.travel = Some(t);
            return true;
        }
    }
    f.stranded = Some(s);
    true
}

/// Away from its player, it fights only what attacks it. Answers whether it is fighting.
fn defend(w: &mut World, id: u32, p: ObjectGuid, f: &mut Fellow, now: f64) -> bool {
    f.fight.target = attacker(w, p);
    let Some(t) = f.fight.target else {
        return false;
    };
    hunt::fight(w, id, p, t, &mut f.fight, now);
    true
}

/// The nearest live monster in sight attacking AI Player `p`.
fn attacker(w: &World, p: ObjectGuid) -> Option<ObjectGuid> {
    let h = w.objects.get(p)?.phys?;
    let my_at = w.objects.get(p)?.location()?;
    crate::physics::object_maint::get_visible_objects_values_of_type_creature(w, h)
        .into_iter()
        .filter(|m| {
            w.objects
                .get(*m)
                .is_some_and(|o| !o.is_player() && o.attackable() && !monster_combat::is_dead(o))
                && monster_awareness::is_awake(w, *m)
                && monster_combat::attack_target(w, *m) == Some(p)
        })
        .filter_map(|m| Some((m, apart(&w.objects.get(m)?.location()?, &my_at))))
        .filter(|(_, d)| *d <= ASSIST)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(m, _)| m)
}

/// A door that shut its way a moment ago: a lever pulled for it, or, locked with nothing to open
/// it, said once, and it waits a while before it tries again. Answers whether it is busy so.
fn door_in_way(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    f: &mut Fellow,
    their_at: &Position,
    now: f64,
) -> bool {
    let shut = w
        .ai_players
        .bots
        .get_mut(&id)
        .and_then(|b| b.shut.take())
        .filter(|(_, _, at)| now - at <= SHUT_FRESH);
    let dir = |w: &World, door: ObjectGuid| {
        w.objects
            .get(door)
            .and_then(|o| o.location())
            .map_or("near", |at| doors::direction(their_at, &at))
    };
    let line = |w: &World, door: ObjectGuid, what: &str| {
        format!(
            "I'm stuck behind {what} {} of you and can't get through. Can you open it for me?",
            dir(w, door)
        )
    };
    match shut {
        Some((door, doors::Shut::Lever(lever), _)) => f.lever = Some((door, lever)),
        Some((door, doors::Shut::Locked, _)) => {
            let l = line(w, door, "a locked door");
            complain(w, id, p, f, &l);
            f.blocked_until = now + BLOCKED_FOR;
            walk::halt_here(w, id, p);
            return true;
        }
        Some((door, doors::Shut::NoLever, _)) => {
            let l = line(w, door, "a door that won't open from my side");
            complain(w, id, p, f, &l);
            f.blocked_until = now + BLOCKED_FOR;
            walk::halt_here(w, id, p);
            return true;
        }
        Some((_, doors::Shut::Opening | doors::Shut::Used, _)) | None => {}
    }
    let Some((door, lever)) = f.lever else {
        return false;
    };
    let open = w.objects.get(door).is_none_or(|o| o.is_open());
    if open || !w.objects.contains(lever) {
        f.lever = None;
        return false;
    }
    if doors::pull(w, id, p, lever, now) {
        f.lever = None;
        f.progress = None;
        return true;
    }
    if walk::indoor_failures(w, id) >= 2 {
        walk::forget_indoor(w, id);
        f.lever = None;
        let l = format!(
            "I'm stuck behind a door {} of you and can't reach the lever that opens it. Can you open it for me?",
            dir(w, door)
        );
        complain(w, id, p, f, &l);
        f.blocked_until = now + BLOCKED_FOR;
        walk::halt_here(w, id, p);
    }
    true
}

fn set(w: &mut World, id: u32, f: Fellow) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.fellow = Some(f);
    }
}

/// The nearest monster near its player that fights, or was hurt by, the fellowship (or the two of
/// them), and that no one outside it has hurt.
fn foe(w: &World, p: ObjectGuid, f: &Fellow, their_at: &Position) -> Option<ObjectGuid> {
    if f.stance == Stance::Passive || f.escort.is_some() {
        return None;
    }
    if f.stance == Stance::Assist {
        return in_combat_mode(w, f.follow)
            .then(|| players_target(w, p, f.follow))
            .flatten()
            .filter(|m| {
                !f.fight.shuns(*m) && (f.in_fellowship || !super::flee::too_strong(w, p, *m))
            });
    }
    let fellows = company(w, p, f);
    let h = w.objects.get(p)?.phys?;
    let my_at = w.objects.get(p)?.location()?;
    let mut best: Option<(ObjectGuid, f32)> = None;
    for monster in crate::physics::object_maint::get_visible_objects_values_of_type_creature(w, h) {
        let Some(o) = w.objects.get(monster) else {
            continue;
        };
        if o.is_player()
            || !o.attackable()
            || monster_combat::is_dead(o)
            || f.unreachable.iter().any(|(g, _)| *g == monster)
            || f.fight.shuns(monster)
            || (!f.in_fellowship && super::flee::too_strong(w, p, monster))
        {
            continue;
        }
        let Some(at) = o.location() else { continue };
        if apart(&at, their_at) > ASSIST {
            continue;
        }
        let fighting = monster_awareness::is_awake(w, monster)
            && monster_combat::attack_target(w, monster).is_some_and(|t| fellows.contains(&t));
        let hurt = crate::entity::damage_history::of(w, monster)
            .damagers()
            .iter()
            .any(|d| fellows.contains(&d.guid));
        // A healer only defends itself.
        if f.stance == Stance::Heal
            && !(monster_awareness::is_awake(w, monster)
                && monster_combat::attack_target(w, monster) == Some(p))
        {
            continue;
        }
        let wanted = fighting || hurt || f.stance == Stance::Aggressive;
        if !wanted || taken(w, monster, &fellows) {
            continue;
        }
        let dist = apart(&at, &my_at);
        if best.is_none_or(|(_, bd)| dist < bd) {
            best = Some((monster, dist));
        }
    }
    best.map(|(m, _)| m)
}

/// Whether `player` is in melee, missile or magic combat mode.
fn in_combat_mode(w: &World, player: ObjectGuid) -> bool {
    use empyrean_entity::enums::CombatMode;
    w.objects.get(player).is_some_and(|o| o.is_creature())
        && [CombatMode::Melee, CombatMode::Missile, CombatMode::Magic].contains(
            &crate::world_objects::creature_combat::combat_mode(w, player),
        )
}

/// The live hostile creature near `player` they aim at: the one they have selected, else the one
/// they attack.
#[must_use]
pub fn aimed_at(w: &World, player: ObjectGuid) -> Option<ObjectGuid> {
    let o = w.objects.get(player)?;
    let pl = o.player.as_ref()?;
    let at = o.location()?;
    [
        crate::world_objects::player_tracking::selected_target(w, player),
        pl.player_melee.melee_target,
        pl.player_missile.missile_target,
    ]
    .into_iter()
    .flatten()
    .find(|t| {
        w.objects.get(*t).is_some_and(|m| {
            m.is_creature()
                && !m.is_player()
                && !m.is_pet()
                && m.attackable()
                && !monster_combat::is_dead(m)
                && m.location().is_some_and(|mat| apart(&mat, &at) <= ASSIST)
        })
    })
}

/// What `player` is fighting, as AI Player `p` sees it: what they aim at, else the nearest monster
/// they have hurt, else the nearest fighting them.
#[must_use]
pub fn players_target(w: &World, p: ObjectGuid, player: ObjectGuid) -> Option<ObjectGuid> {
    if let Some(t) = aimed_at(w, player) {
        return Some(t);
    }
    let h = w.objects.get(p)?.phys?;
    let at = w.objects.get(player)?.location()?;
    let mut hurt: Option<(ObjectGuid, f32)> = None;
    let mut fighting: Option<(ObjectGuid, f32)> = None;
    for m in crate::physics::object_maint::get_visible_objects_values_of_type_creature(w, h) {
        let Some(o) = w.objects.get(m) else { continue };
        if o.is_player() || !o.attackable() || monster_combat::is_dead(o) {
            continue;
        }
        let Some(mat) = o.location() else { continue };
        let d = apart(&mat, &at);
        if d > ASSIST {
            continue;
        }
        let by_them = crate::entity::damage_history::of(w, m)
            .damagers()
            .iter()
            .any(|x| x.guid == player);
        let at_them = monster_awareness::is_awake(w, m)
            && monster_combat::attack_target(w, m) == Some(player);
        let slot = if by_them {
            &mut hurt
        } else if at_them {
            &mut fighting
        } else {
            continue;
        };
        if slot.is_none_or(|(_, bd)| d < bd) {
            *slot = Some((m, d));
        }
    }
    hurt.or(fighting).map(|(m, _)| m)
}

/// A healer's care for its company: the most hurt below 65% health healed, then stamina or mana
/// below 30% restored, then, every couple of minutes, the buffs they lack. Answers whether it
/// set about something.
fn care(w: &mut World, id: u32, p: ObjectGuid, f: &mut Fellow, now: f64) -> bool {
    if now < f.next_care {
        return false;
    }
    f.next_care = now + 1.0;
    let Some(here) = w.objects.get(p).and_then(|o| o.location()) else {
        return false;
    };
    let members: Vec<ObjectGuid> = company(w, p, f)
        .into_iter()
        .filter(|m| {
            w.objects
                .get(*m)
                .and_then(|o| o.location())
                .is_some_and(|at| apart(&at, &here) <= CARE_RANGE)
                && !w.objects.get(*m).is_some_and(monster_combat::is_dead)
        })
        .collect();
    let share = |w: &mut World, g: ObjectGuid, k: usize| -> f32 {
        let Some(o) = w.objects.get(g) else {
            return 1.0;
        };
        let v = [o.health(), o.stamina(), o.mana()][k];
        let now_v = v.current(o);
        let most = v.max_value(
            &mut crate::world_objects::entity::creature_attribute::StatCtx::in_world(w, g),
        );
        #[allow(clippy::cast_precision_loss)]
        if most == 0 {
            1.0
        } else {
            now_v as f32 / most as f32
        }
    };
    for (k, below, vital) in [(0, 0.65, "health"), (1, 0.3, "stamina"), (2, 0.3, "mana")] {
        let mut worst: Option<(ObjectGuid, f32)> = None;
        for m in &members {
            let s = share(w, *m, k);
            if s < below && worst.is_none_or(|(_, ws)| s < ws) {
                worst = Some((*m, s));
            }
        }
        if let Some((m, _)) = worst {
            if let Some(spell) = super::commands::boost_spell(w, p, vital) {
                super::buff::order(w, id, m, vec![spell], true, now);
                return true;
            }
        }
    }
    if now >= f.next_rebuff {
        f.next_rebuff = now + REBUFF_EVERY;
        for m in members.into_iter().filter(|m| *m != p) {
            let spells = super::buff::chosen(w, id, m, "");
            if !spells.is_empty() {
                super::buff::order(w, id, m, spells, false, now);
                return true;
            }
        }
    }
    false
}

/// Whether a player outside `company` is fighting `monster` or has hurt it.
#[must_use]
pub fn taken(w: &World, monster: ObjectGuid, company: &[ObjectGuid]) -> bool {
    let others = crate::entity::damage_history::of(w, monster)
        .damagers()
        .iter()
        .any(|d| {
            !company.contains(&d.guid) && w.objects.get(d.guid).is_some_and(|o| o.is_player())
        });
    others || hunt::claimed_by_real_outside(w, monster, company)
}

/// Who AI Player `p` fights beside, following `f`: its fellowship, or the two of them.
#[must_use]
pub fn company(w: &World, p: ObjectGuid, f: &Fellow) -> Vec<ObjectGuid> {
    match player_fellowship::fellowship(w, p).filter(|_| f.in_fellowship) {
        Some(fs) => crate::entity::fellowship::get_fellowship_members_read_only(w, &fs),
        None => vec![p, f.follow],
    }
}

/// Along its player's path to within a few metres of them.
fn follow(
    w: &mut World,
    id: u32,
    p: ObjectGuid,
    f: &mut Fellow,
    my_at: &Position,
    their_at: &Position,
    now: f64,
) {
    if apart(my_at, their_at) <= GAP {
        f.progress = None;
        walk::halt_here(w, id, p);
        return;
    }
    // No way to them close by: it waits a while before it tries again.
    if now < f.blocked_until {
        walk::halt_here(w, id, p);
        return;
    }
    // Off the path behind it: from the point nearest it on.
    if let Some(i) = f
        .trail
        .iter()
        .enumerate()
        .min_by(|a, b| apart(a.1, my_at).total_cmp(&apart(b.1, my_at)))
        .map(|(i, _)| i)
    {
        f.trail.drain(..i);
    }
    let on_path =
        now >= f.off_path_until && f.trail.front().is_some_and(|c| apart(c, my_at) <= 10.0);
    if !on_path {
        // Off its player's path: straight to them outdoors, indoors along a planned route; with
        // no way to them on foot, it says so and waits a while.
        f.progress = None;
        walk::close_in(w, id, p, f.follow, GAP * 0.8, now);
        if walk::indoor_failures(w, id) >= 2 {
            walk::forget_indoor(w, id);
            f.blocked_until = now + BLOCKED_FOR;
            walk::halt_here(w, id, p);
            let line = format!(
                "I can't find a way to you from here, {} of you. Can you come back for me?",
                doors::direction(their_at, my_at)
            );
            complain(w, id, p, f, &line);
        }
        return;
    }
    if now < f.next_step {
        return;
    }
    f.next_step = now + STEP;
    // No metre gained along the path a while (a door shut across it): from here by a planned
    // route instead.
    match f.progress {
        Some((since, from)) if now - since >= STUCK_AFTER => {
            if apart(&from, my_at) < 1.0 {
                f.progress = None;
                f.off_path_until = now + BLOCKED_FOR;
                walk::open_doors_near(w, p);
                walk::halt_here(w, id, p);
                return;
            }
            f.progress = Some((now, *my_at));
        }
        Some(_) => {}
        None => f.progress = Some((now, *my_at)),
    }
    #[allow(clippy::cast_possible_truncation)]
    let mut left = walk::run_speed(w, p) * STEP as f32;
    let mut from = *my_at;
    let mut to: Option<Position> = None;
    while let Some(c) = f.trail.front() {
        if apart(c, their_at) < GAP {
            break;
        }
        let seg = apart(&from, c);
        if seg > left && to.is_some() {
            break;
        }
        left -= seg;
        from = *c;
        to = f.trail.pop_front();
    }
    if let Some(mut to) = to {
        let toward = f.trail.front().unwrap_or(their_at);
        walk::face(&mut to, walk::global(toward));
        walk::run_to(w, id, &to);
    } else {
        // The path's only points are beside its player: straight on to them.
        walk::close_in(w, id, p, f.follow, GAP * 0.8, now);
    }
}

/// AI Player `id` stops following and goes back to what it was doing, a hunter walking out to its
/// ground again; in a dungeon or far from home it logs out where it stands, as a player who stops
/// playing does, never sent home.
pub(super) fn let_go(w: &mut World, id: u32, p: ObjectGuid) {
    walk::halt_here(w, id, p);
    if let Some(f) = w.ai_players.bots.get(&id).and_then(|b| b.fellow.as_ref()) {
        let whom = super::journal::who(w, f.follow);
        super::journal::note(w, id, super::journal::Event::LetGo { whom });
    }
    let Some(at) = w.objects.get(p).and_then(|o| o.location()) else {
        return;
    };
    let here = super::map_coords(&at);
    let towns = super::towns::all(w);
    let deep = super::in_dungeon(w, p);
    let Some(b) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    b.fellow = None;
    let home = b.hunt.as_ref().map_or_else(
        || (towns[b.town].ns, towns[b.town].ew),
        |h| hunt::map_centre(h.ground),
    );
    if let Some(h) = b.hunt.as_mut() {
        h.arrived = false;
        h.target = None;
    }
    if deep || super::distance_m(here, home) > 1000.0 {
        super::log_out(w, id);
    }
}
