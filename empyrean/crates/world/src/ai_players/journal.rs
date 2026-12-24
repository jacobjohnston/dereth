//! What has happened to each AI Player lately: where it went, what it fought, who it helped. Plain
//! server data, kept while it is logged in; its talk reads it as the AI Player's own memory.

use std::collections::VecDeque;
use std::fmt;

use empyrean_entity::{ObjectGuid, Position};

use super::{hunt, towns};
use crate::World;

/// Entries kept, and seconds within which the same kind of entry is counted on the last one.
const KEPT: usize = 40;
const COALESCE: f64 = 120.0;
/// A first look back: entries this many seconds old at most, and how many.
const LOOK_BACK: f64 = 1800.0;
const MOST_SHOWN: usize = 8;
/// Metres within which an AI Player sees a real player die.
const WITNESS: f32 = 45.0;
/// Kills of one monster in a row worth a word.
const STREAK: u32 = 5;

/// Something that happened to an AI Player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Came to a town by portal (sent home).
    Arrived {
        place: String,
    },
    /// Logged in, where it stands.
    LoggedIn {
        place: String,
    },
    /// Followed someone through a portal.
    Followed {
        whom: String,
        place: String,
    },
    /// A hunter reached its hunting ground.
    Ground {
        place: String,
    },
    Killed {
        what: String,
        level: i32,
        count: u32,
        beside: Option<String>,
        place: String,
    },
    Died {
        killer: Option<String>,
        place: String,
    },
    /// Ran from a monster far above it.
    Fled {
        what: String,
        level: i32,
        place: String,
    },
    Revived,
    Bound {
        count: u32,
    },
    Looted {
        count: u32,
    },
    Cast {
        whom: String,
        count: u32,
        heal: bool,
    },
    Joined {
        leader: String,
    },
    LeftFellowship,
    Following {
        whom: String,
    },
    Waiting,
    LetGo {
        whom: String,
    },
    SawDie {
        whom: String,
        killer: Option<String>,
    },
    /// Filed a report for the administrators.
    Reported {
        whom: String,
    },
    /// An Advocate sent back to its post.
    BackToPost,
    /// An Advocate greeted a player who came near.
    Greeted {
        whom: String,
    },
    /// Completed a trade: what it gave and got.
    Traded {
        whom: String,
        gave: String,
        got: String,
    },
    /// Escorted a player (by guid): written as it starts, its minutes when it ends.
    Escorted {
        whom: String,
        guid: u32,
        minutes: Option<u32>,
    },
    /// Saw its player reach a level.
    Leveled {
        whom: String,
        level: i32,
    },
    /// Was nearly killed, or saw its player (`whom`) nearly killed.
    CloseCall {
        whom: Option<String>,
    },
}

impl Event {
    /// The same kind as `other`, so counted on it: kills of one monster, binds, loots.
    fn joins(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Killed {
                    what,
                    level,
                    beside,
                    ..
                },
                Self::Killed {
                    what: w2,
                    level: l2,
                    beside: b2,
                    ..
                },
            ) => what == w2 && level == l2 && beside == b2,
            (
                Self::Cast {
                    whom, heal: true, ..
                },
                Self::Cast {
                    whom: w2,
                    heal: true,
                    ..
                },
            ) => whom == w2,
            (Self::Bound { .. }, Self::Bound { .. })
            | (Self::Looted { .. }, Self::Looted { .. }) => true,
            _ => false,
        }
    }

    /// Worth a word unasked to an AI Player of level `own`: a monster as high as it or a run of
    /// kills, a new place, a death, a level, a close call.
    fn worth_a_word(&self, own: i32) -> bool {
        match self {
            Self::Killed { level, count, .. } => *level >= own || *count >= STREAK,
            Self::Arrived { .. }
            | Self::Followed { .. }
            | Self::Ground { .. }
            | Self::Died { .. }
            | Self::SawDie { .. }
            | Self::Leveled { .. }
            | Self::CloseCall { .. } => true,
            _ => false,
        }
    }

    fn count_up(&mut self, by: u32) {
        match self {
            Self::Killed { count, .. }
            | Self::Bound { count }
            | Self::Looted { count }
            | Self::Cast { count, .. } => {
                *count += by;
            }
            _ => {}
        }
    }
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Arrived { place } => write!(f, "arrived by portal {place}"),
            Self::LoggedIn { place } => write!(f, "logged in {place}"),
            Self::Followed { whom, place } => write!(f, "followed {whom} through a portal {place}"),
            Self::Ground { place } => write!(f, "reached its hunting ground {place}"),
            Self::Killed {
                what,
                level,
                count,
                beside,
                place,
            } => {
                write!(f, "killed {count} {what} (L{level}) {place}")?;
                if let Some(b) = beside {
                    write!(f, " beside {b}")?;
                }
                Ok(())
            }
            Self::Died { killer, place } => match killer {
                Some(k) => write!(f, "died to {k} {place}"),
                None => write!(f, "died {place}"),
            },
            Self::Fled { what, level, place } => write!(f, "ran from {what} (L{level}) {place}"),
            Self::Revived => write!(f, "woke at its lifestone"),
            Self::Bound { count } => write!(f, "bound its wounds x{count}"),
            Self::Looted { count } => write!(f, "looted {count} corpses"),
            Self::Cast { whom, count, heal } => {
                if *heal && *count > 1 {
                    write!(f, "healed {whom} {count} times")
                } else if *heal {
                    write!(f, "healed {whom}")
                } else {
                    write!(f, "cast {count} buffs on {whom}")
                }
            }
            Self::Joined { leader } => write!(f, "joined {leader}'s fellowship"),
            Self::LeftFellowship => write!(f, "left its fellowship"),
            Self::Following { whom } => write!(f, "started following {whom}"),
            Self::Waiting => write!(f, "was asked to wait"),
            Self::LetGo { whom } => write!(f, "stopped following {whom}"),
            Self::Reported { whom } => write!(f, "reported a problem for {whom}"),
            Self::BackToPost => write!(f, "went back to its post"),
            Self::Greeted { whom } => write!(f, "greeted {whom}"),
            Self::Traded { whom, gave, got }
                if got.ends_with(" pyreals") && !gave.contains("pyreals") =>
            {
                write!(f, "sold {gave} for {got} to {whom}")
            }
            Self::Traded { whom, gave, got }
                if gave.ends_with(" pyreals") && !got.contains("pyreals") =>
            {
                write!(f, "bought {got} for {gave} from {whom}")
            }
            Self::Traded { whom, gave, got } => write!(f, "traded {gave} for {got} with {whom}"),
            Self::Escorted {
                whom,
                minutes: Some(m),
                ..
            } => write!(f, "escorted {whom} for {m} min"),
            Self::Escorted { whom, .. } => write!(f, "began escorting {whom}"),
            Self::SawDie { whom, killer } => match killer {
                Some(k) => write!(f, "saw {whom} killed by {k}"),
                None => write!(f, "saw {whom} die"),
            },
            Self::Leveled { whom, level } => write!(f, "saw {whom} reach level {level}"),
            Self::CloseCall { whom: None } => write!(f, "was nearly killed"),
            Self::CloseCall { whom: Some(w) } => write!(f, "saw {w} nearly killed"),
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    seq: u64,
    /// World seconds.
    at: f64,
    event: Event,
}

/// One AI Player's recent past, and a count of what fell off the end.
#[derive(Debug, Clone, Default)]
pub struct Journal {
    entries: VecDeque<Entry>,
    next: u64,
    kills: u32,
    deaths: u32,
    been: Vec<String>,
}

impl Journal {
    /// Whether it still remembers escorting the player `guid`.
    #[must_use]
    pub fn escorted(&self, guid: u32) -> bool {
        self.entries
            .iter()
            .any(|e| matches!(&e.event, Event::Escorted { guid: g, .. } if *g == guid))
    }

    /// Its escort of `guid` ended after `m` minutes: the entry says so, and is told again.
    fn escort_ended(&mut self, guid: u32, m: u32) {
        self.next += 1;
        let seq = self.next;
        if let Some(e) = self.entries.iter_mut().rev().find(
            |e| matches!(&e.event, Event::Escorted { guid: g, minutes: None, .. } if *g == guid),
        ) {
            if let Event::Escorted { minutes, .. } = &mut e.event {
                *minutes = Some(m);
            }
            e.seq = seq;
        }
    }

    fn push(&mut self, at: f64, event: Event) {
        self.next += 1;
        let seq = self.next;
        if let Some(last) = self
            .entries
            .back_mut()
            .filter(|e| at - e.at <= COALESCE && e.event.joins(&event))
        {
            last.event.count_up(match &event {
                Event::Killed { count, .. }
                | Event::Bound { count }
                | Event::Looted { count }
                | Event::Cast { count, .. } => *count,
                _ => 1,
            });
            // Sent again with its new count.
            last.seq = seq;
            last.at = at;
            return;
        }
        self.entries.push_back(Entry { seq, at, event });
        while self.entries.len() > KEPT {
            if let Some(old) = self.entries.pop_front() {
                self.forget(&old.event);
            }
        }
    }

    fn forget(&mut self, e: &Event) {
        match e {
            Event::Killed { count, .. } => self.kills += count,
            Event::Died { .. } => self.deaths += 1,
            Event::Arrived { place }
            | Event::LoggedIn { place }
            | Event::Followed { place, .. }
            | Event::Ground { place } => {
                let p = place.trim_start_matches("in ").trim_start_matches("near ");
                if !self.been.iter().any(|b| b == p) && self.been.len() < 6 {
                    self.been.push(p.to_owned());
                }
            }
            _ => {}
        }
    }

    fn older(&self) -> Option<String> {
        if self.kills == 0 && self.deaths == 0 && self.been.is_empty() {
            return None;
        }
        let mut parts = vec![format!("{} kills", self.kills)];
        if self.deaths > 0 {
            parts.push(format!("{} deaths", self.deaths));
        }
        if !self.been.is_empty() {
            parts.push(format!("been to {}", self.been.join(", ")));
        }
        Some(format!("earlier {}", parts.join(", ")))
    }
}

/// AI Player `id` did or saw `event`.
pub fn note(w: &mut World, id: u32, event: Event) {
    super::activity::note(w, id, "event", &format!("{event:?}"));
    let at = super::now(w);
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.journal.push(at, event);
    }
}

/// Whether AI Player `id` remembers escorting `player`.
#[must_use]
pub fn escorted(w: &World, id: u32, player: ObjectGuid) -> bool {
    w.ai_players
        .bots
        .get(&id)
        .is_some_and(|b| b.journal.escorted(player.full()))
}

/// AI Player `id`'s escort of `player` ended after `minutes`.
pub fn escort_ended(w: &mut World, id: u32, player: ObjectGuid, minutes: u32) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.journal.escort_ended(player.full(), minutes);
    }
}

/// Minutes from `base` as `T+3` or `T-12`.
#[must_use]
pub fn stamp(at: f64, base: f64) -> String {
    #[allow(clippy::cast_possible_truncation)]
    let m = ((at - base) / 60.0).round() as i64;
    if m < 0 {
        format!("T{m}")
    } else {
        format!("T+{m}")
    }
}

/// AI Player `id`'s entries after `seq` (`0`: the last half hour's, and what came before), as lines
/// timed from `base`, and the last one's number.
#[must_use]
pub fn since(w: &World, id: u32, seq: u64, base: f64) -> (Vec<String>, u64) {
    let Some(b) = w.ai_players.bots.get(&id) else {
        return (Vec::new(), seq);
    };
    let j = &b.journal;
    let now = super::now(w);
    let fresh: Vec<&Entry> = j
        .entries
        .iter()
        .filter(|e| e.seq > seq && (seq > 0 || now - e.at <= LOOK_BACK))
        .collect();
    let skip = fresh.len().saturating_sub(MOST_SHOWN);
    let mut lines = Vec::new();
    if seq == 0 {
        lines.extend(j.older());
    }
    lines.extend(
        fresh
            .iter()
            .skip(skip)
            .map(|e| format!("{} {}", stamp(e.at, base), e.event)),
    );
    (lines, j.next.max(seq))
}

/// The newest of AI Player `id`'s entries after `seq` and at most `fresh` seconds old, when one is
/// worth a word unasked.
#[must_use]
pub fn worth_a_word(w: &World, id: u32, seq: u64, fresh: f64) -> Option<u64> {
    let b = w.ai_players.bots.get(&id)?;
    let own = w.objects.get(ObjectGuid::new(id))?.level().unwrap_or(1);
    let now = super::now(w);
    b.journal
        .entries
        .iter()
        .filter(|e| e.seq > seq && now - e.at <= fresh)
        .any(|e| e.event.worth_a_word(own))
        .then_some(b.journal.next)
}

/// The number of AI Player `id`'s newest entry.
#[must_use]
pub fn latest(w: &World, id: u32) -> u64 {
    w.ai_players.bots.get(&id).map_or(0, |b| b.journal.next)
}

/// Real player `p` reached `level`: the AI Players following them see it.
pub fn leveled(w: &mut World, p: ObjectGuid, level: i32) {
    let fellows: Vec<u32> = w
        .ai_players
        .bots
        .iter()
        .filter(|(_, b)| b.fellow.as_ref().is_some_and(|f| f.follow == p))
        .map(|(id, _)| *id)
        .collect();
    let whom = name(w, p);
    for id in fellows {
        let whom = whom.clone();
        note(w, id, Event::Leveled { whom, level });
    }
}

/// Where `at` is, as a journal says it: `in Holtburg`, `in a dungeon`, or `near 40.1N 33.2E`.
pub fn place(w: &mut World, at: &Position) -> String {
    if at.indoors() {
        let id = empyrean_entity::LandblockId::new(at.landblock_id().raw() | 0xFFFF);
        let dungeon = w
            .landblock_manager
            .landblocks
            .get_mut(id)
            .is_some_and(crate::entity::landblock::Landblock::is_dungeon);
        if dungeon {
            return "in a dungeon".to_owned();
        }
    }
    let (ns, ew) = super::map_coords(at);
    let town = towns::get(w, hunt::nearest_town(w, (ns, ew)));
    if super::distance_m((ns, ew), (town.ns, town.ew)) < 250.0 {
        format!("in {}", town.name)
    } else {
        format!("near {}", super::situation::coords(ns, ew))
    }
}

/// Where AI Player `p` stands, as [`place`] says it.
pub fn place_of(w: &mut World, p: ObjectGuid) -> String {
    w.objects
        .get(p)
        .and_then(|o| o.location())
        .map(|at| place(w, &at))
        .unwrap_or_default()
}

/// `g`'s name without the marker; empty for one gone from the world and the roster.
fn name(w: &World, g: ObjectGuid) -> String {
    // A killer may be gone by the time its victim dies (a bolt, a monster that died with it).
    w.objects
        .get(g)
        .and_then(|_| crate::world_objects::player::player_name(w, g))
        .or_else(|| super::name_of(w, g))
        .unwrap_or_default()
        .trim_start_matches(super::MARKER)
        .to_owned()
}

/// AI Player `id` killed `monster` (named `what`, of `level`).
pub fn killed(w: &mut World, id: u32, what: String, level: i32) {
    let p = ObjectGuid::new(id);
    let beside = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.fellow.as_ref())
        .map(|f| f.follow);
    let beside = beside.map(|g| name(w, g));
    let place = place_of(w, p);
    note(
        w,
        id,
        Event::Killed {
            what,
            level,
            count: 1,
            beside,
            place,
        },
    );
}

/// Player `dead` dies to `killer`: an AI Player notes its own death; one near a real player sees
/// theirs.
pub fn died(w: &mut World, dead: ObjectGuid, killer: Option<ObjectGuid>) {
    let killer = killer
        .filter(|k| *k != dead)
        .map(|k| name(w, k))
        .filter(|k| !k.is_empty());
    if super::is_ai_player(w, dead.full()) {
        let place = place_of(w, dead);
        note(w, dead.full(), Event::Died { killer, place });
        return;
    }
    let Some(at) = w.objects.get(dead).and_then(|o| o.location()) else {
        return;
    };
    let whom = name(w, dead);
    for b in super::bots_in_world(w) {
        let near = w
            .objects
            .get(b)
            .and_then(|o| o.location())
            .is_some_and(|l| {
                (l.indoors() == at.indoors() || l.landblock() == at.landblock()) && {
                    let (a, c) = (super::walk::global(&l), super::walk::global(&at));
                    dereth_primitives::num::math::hypotf(a[0] - c[0], a[1] - c[1]) <= WITNESS
                }
            });
        if near {
            note(
                w,
                b.full(),
                Event::SawDie {
                    whom: whom.clone(),
                    killer: killer.clone(),
                },
            );
        }
    }
}

/// Player `p` is back at its lifestone after dying.
pub fn revived(w: &mut World, p: ObjectGuid) {
    if super::is_ai_player(w, p.full()) {
        note(w, p.full(), Event::Revived);
        super::fellows::revived(w, p.full());
    }
}

/// AI Player `id` follows `whom` through a portal to `to`.
pub fn followed(w: &mut World, id: u32, whom: ObjectGuid, to: &Position) {
    let whom = name(w, whom);
    let place = place(w, to);
    note(w, id, Event::Followed { whom, place });
}

/// The name of `g`, for an event.
#[must_use]
pub fn who(w: &World, g: ObjectGuid) -> String {
    name(w, g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kills_of_one_kind_are_counted_on_the_last_entry_and_sent_again() {
        let mut j = Journal::default();
        let kill = || Event::Killed {
            what: "Drudge Skulker".into(),
            level: 8,
            count: 1,
            beside: None,
            place: "in Holtburg".into(),
        };
        j.push(0.0, kill());
        let first = j.entries.back().map(|e| e.seq);
        j.push(30.0, kill());
        j.push(60.0, kill());
        assert_eq!(j.entries.len(), 1);
        assert!(j.entries.back().map(|e| e.seq) > first);
        assert_eq!(
            j.entries[0].event.to_string(),
            "killed 3 Drudge Skulker (L8) in Holtburg"
        );
        j.push(400.0, kill());
        assert_eq!(j.entries.len(), 2, "a new entry after a while");
        for i in 0..50 {
            j.push(1000.0 + f64::from(i) * 200.0, Event::Waiting);
        }
        assert_eq!(j.entries.len(), KEPT);
        assert_eq!(j.older().as_deref(), Some("earlier 4 kills"));
        assert_eq!(stamp(100.0, 820.0), "T-12");
        assert_eq!(stamp(1000.0, 820.0), "T+3");
    }
}
