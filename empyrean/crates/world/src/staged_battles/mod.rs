//! Staged battles: `@battle` fields a crowd of monsters against creatures and faux players for a
//! load test, keeps it topped up, and clears it away. Not ACE (V-faux-player-battles).
//!
//! Everything in a battle exists in memory only: each thing's id is kept out of the shard
//! ([`empyrean_store::serialized_shard_database::ShardHandle::keep_out`]), so nothing is left to
//! clean up after a stop, a restart or a crash. The monsters and those who fight them carry
//! faction bits no society has, which is what makes ACE's creatures fight each other, and
//! [`apart`] keeps them off everyone else. With no battle on, each hook answers from an empty map.

pub mod field;
pub mod fighters;
pub mod spells;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use empyrean_common::config_manager::ConfigManager;
use empyrean_common::staged_battles::{load, named, Preset};
use empyrean_entity::enums::{ChatMessageType, FactionBits, Tolerance, WeenieType};
use empyrean_entity::{LandblockId, ObjectGuid, Position};
use empyrean_net::SessionId;

use crate::entity::landblock;
use crate::managers::landblock_manager;
use crate::world_objects::{monster, monster_combat};
use crate::World;
use field::Field;
use fighters::{Did, Fighter, Order, Template};

/// The sides' faction bits, past the societies' (1, 2 and 4).
const MONSTER_BITS: FactionBits = FactionBits(0x100);
const FIGHTER_BITS: FactionBits = FactionBits(0x200);
/// Meters a battle's creatures notice an enemy from.
const AWARENESS: f64 = 60.0;
/// How long a tick spends bringing them in or taking them away (at least one of them), and the
/// seconds between.
const BUDGET: Duration = Duration::from_millis(4);
const EVERY: f64 = 0.015;
/// Seconds between a battle's counts of the fallen, and between keeping its land awake.
const COUNT: f64 = 0.25;
const WAKE: f64 = 1.0;
/// Seconds between the making of two templates, each a longer tick than most.
const MAKE: f64 = 0.25;
/// Seconds before another try at a place no one could be put.
const RETRY: f64 = 2.0;
/// A tick worth a line in the debug log.
const SLOW: Duration = Duration::from_millis(17);
/// Tick times kept for the status: a minute's.
const KEPT: usize = 3600;

/// Which side someone in a battle is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Monsters,
    Fighters,
}

/// A seeded draw: the same seed draws the same battle.
#[derive(Debug, Clone)]
pub struct Draw(u64);

impl Draw {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        // splitmix64, so neighboring seeds draw apart.
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Self((z ^ (z >> 31)) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A seed for something drawn on its own.
    pub fn seed(&mut self) -> u64 {
        self.next()
    }

    /// A number under `n` (0 when `n` is).
    pub fn below(&mut self, n: usize) -> usize {
        usize::try_from((self.next() >> 16) % (n.max(1) as u64)).unwrap_or(0)
    }

    /// A number from 0 up to 1.
    pub fn unit(&mut self) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let v = (self.next() >> 40) as f32 / (1u64 << 24) as f32;
        v
    }

    pub fn shuffle<T>(&mut self, all: &mut [T]) {
        for i in (1..all.len()).rev() {
            all.swap(i, self.below(i + 1));
        }
    }
}

/// Someone in a battle, from arrival until their body is gone.
#[derive(Debug, Clone, Copy)]
struct Member {
    side: Side,
    /// A faux player's session.
    session: Option<SessionId>,
}

/// Who stands at a post.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Who {
    Creature(u32),
    Player(Order),
}

/// One place in a battle's ranks, filled again as whoever holds it falls.
#[derive(Debug, Clone)]
struct Post {
    side: Side,
    place: usize,
    who: Who,
    holder: Option<ObjectGuid>,
    /// When it is next to be filled; `None` once it is not to be.
    due: Option<f64>,
}

/// A battle under way.
#[derive(Debug)]
struct Battle {
    preset: Preset,
    field: Field,
    starter: Option<ObjectGuid>,
    started: f64,
    ends: Option<f64>,
    posts: Vec<Post>,
    totals: (u32, u32),
    draw: Draw,
    next_fill: f64,
    next_make: f64,
    next_count: f64,
    next_wake: f64,
    /// Kinds that could not be made, and why.
    unmade: BTreeMap<Order, String>,
    tally: Tally,
}

/// What a battle has seen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    /// Fallen monsters and fighters.
    pub fallen: (u32, u32),
    /// Places no one could be put, tried again since.
    pub misplaced: u32,
    /// Spells the faux players cast, by use, and which.
    pub casts: BTreeMap<&'static str, u32>,
    pub spells: BTreeSet<u32>,
    /// Shots and swings.
    pub strikes: u32,
}

/// How long the world's ticks took while a battle was on, in milliseconds.
#[derive(Debug, Clone, Default)]
pub struct Times {
    /// The last [`KEPT`] ticks that moved the world on, in a ring.
    recent: Vec<f32>,
    next: usize,
    longest: f32,
    /// How many ticks took longer than a sixtieth of a second, of how many.
    late: u32,
    count: u32,
}

/// What [`Times`] comes to.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Summary {
    pub average: f32,
    pub p95: f32,
    pub p99: f32,
    pub longest_recent: f32,
    pub longest: f32,
    pub late: u32,
    pub count: u32,
}

impl Times {
    fn add(&mut self, ms: f32, moved: bool) {
        self.longest = self.longest.max(ms);
        // A pass that only waits on the clock is no tick.
        if !moved {
            return;
        }
        self.count += 1;
        self.late += u32::from(ms > 1000.0 / 60.0);
        if self.recent.len() < KEPT {
            self.recent.push(ms);
        } else {
            self.recent[self.next] = ms;
        }
        self.next = (self.next + 1) % KEPT;
    }

    #[must_use]
    pub fn summary(&self) -> Summary {
        let mut all = self.recent.clone();
        all.sort_unstable_by(f32::total_cmp);
        let at = |share: usize| all.get((all.len() * share / 100).min(all.len().max(1) - 1));
        #[allow(clippy::cast_precision_loss)]
        let average = all.iter().sum::<f32>() / all.len().max(1) as f32;
        Summary {
            average,
            p95: at(95).copied().unwrap_or(0.0),
            p99: at(99).copied().unwrap_or(0.0),
            longest_recent: all.last().copied().unwrap_or(0.0),
            longest: self.longest,
            late: self.late,
            count: self.count,
        }
    }
}

/// The staged battles' state: at most one battle, and what is left of the last.
#[derive(Debug, Default)]
pub struct StagedBattlesState {
    battle: Option<Battle>,
    members: HashMap<ObjectGuid, Member>,
    fighters: BTreeMap<ObjectGuid, Fighter>,
    /// Faux players whose death is over.
    fallen: Vec<ObjectGuid>,
    /// Whether what was in the air is being taken away.
    sweeping: bool,
    /// Real players no battle may touch, by character id.
    safe: HashSet<u32>,
    templates: HashMap<Order, Arc<Template>>,
    pool: Option<Arc<Vec<spells::Known>>>,
    times: Times,
    last: Vec<String>,
    pub(crate) stubs: u32,
}

/// Whether a battle is on or being cleared away.
#[must_use]
pub fn busy(w: &World) -> bool {
    let s = &w.staged_battles;
    s.battle.is_some() || !s.members.is_empty() || s.sweeping
}

/// Whether `g` is in a battle.
#[must_use]
pub fn is_member(w: &World, g: ObjectGuid) -> bool {
    w.staged_battles.members.contains_key(&g)
}

/// Whether character `guid` is a battle's faux player.
#[must_use]
pub fn is_faux_player(w: &World, guid: u32) -> bool {
    let members = &w.staged_battles.members;
    !members.is_empty()
        && members
            .get(&ObjectGuid::new(guid))
            .is_some_and(|m| m.session.is_some())
}

/// Whether a battle keeps `this` from targeting or harming `target`: those in it fight only the
/// other side, except that monsters and real players may fight each other. A player who is safe,
/// an AI Player and the world's own creatures are left out of it.
#[must_use]
pub fn apart(w: &World, this: ObjectGuid, target: ObjectGuid) -> bool {
    let members = &w.staged_battles.members;
    if members.is_empty() || this == target {
        return false;
    }
    let side = |g: ObjectGuid| members.get(&g).map(|m| m.side);
    let with_monsters = |g: ObjectGuid| {
        let Some(o) = w.objects.get(g) else {
            return false;
        };
        o.is_combat_pet() || (o.is_player() && !crate::ai_players::is_ai_player(w, g.full()))
    };
    match (side(this), side(target)) {
        (None, None) => false,
        (Some(a), Some(b)) => a == b,
        (Some(Side::Fighters), None) | (None, Some(Side::Fighters)) => true,
        (Some(Side::Monsters), None) => {
            !with_monsters(target) || w.staged_battles.safe.contains(&target.full())
        }
        (None, Some(Side::Monsters)) => !with_monsters(this),
    }
}

/// Faux player `p` has finished dying: it goes rather than wake at a lifestone. False when `p`
/// is no faux player.
pub fn fell(w: &mut World, p: ObjectGuid) -> bool {
    let its = is_faux_player(w, p.full());
    if its {
        w.staged_battles.fallen.push(p);
    }
    its
}

/// `g`'s id is free: whatever has it next is in no battle.
pub fn forget(w: &mut World, g: ObjectGuid) {
    if !w.staged_battles.members.is_empty() {
        w.staged_battles.members.remove(&g);
    }
}

/// Whether the world's ticks are being timed.
#[must_use]
pub fn timing(w: &World) -> bool {
    w.staged_battles.battle.is_some()
}

/// A tick took `took`; `moved` when it moved the world on.
pub fn timed(w: &mut World, took: Duration, moved: bool) {
    if timing(w) {
        if took > SLOW {
            let ms = took.as_secs_f32() * 1000.0;
            log::debug!("Staged battles: a tick took {ms:.1} ms");
        }
        w.staged_battles
            .times
            .add(took.as_secs_f32() * 1000.0, moved);
    }
}

/// How long the ticks of the battle on, or of the last one, took.
#[must_use]
pub fn times(w: &World) -> Summary {
    w.staged_battles.times.summary()
}

/// What the battle on has seen.
#[must_use]
pub fn tally(w: &World) -> Option<&Tally> {
    w.staged_battles.battle.as_ref().map(|b| &b.tally)
}

/// How many monsters and fighters stand in the battle on, and of how many.
#[must_use]
pub fn standing(w: &World) -> ((u32, u32), (u32, u32)) {
    let Some(b) = &w.staged_battles.battle else {
        return ((0, 0), (0, 0));
    };
    let of = |side: Side| {
        let up = b.posts.iter().filter(|p| p.side == side);
        u32::try_from(up.filter(|p| p.holder.is_some()).count()).unwrap_or(0)
    };
    ((of(Side::Monsters), of(Side::Fighters)), b.totals)
}

/// Everyone in the battle on, or still being cleared away, on `side`.
#[must_use]
pub fn members(w: &World, side: Side) -> Vec<ObjectGuid> {
    let mut all: Vec<ObjectGuid> = w
        .staged_battles
        .members
        .iter()
        .filter(|(_, m)| m.side == side)
        .map(|(g, _)| *g)
        .collect();
    all.sort_unstable();
    all
}

/// Whether no battle may touch real player `p`; [`set_safe`] changes it. It lasts until the
/// server restarts and is saved nowhere.
#[must_use]
pub fn is_safe(w: &World, p: ObjectGuid) -> bool {
    w.staged_battles.safe.contains(&p.full())
}

pub fn set_safe(w: &mut World, p: ObjectGuid, on: bool) {
    let safe = &mut w.staged_battles.safe;
    if on {
        safe.insert(p.full());
    } else {
        safe.remove(&p.full());
    }
}

impl StagedBattlesState {
    fn is_empty(&self) -> bool {
        self.battle.is_none() && self.members.is_empty()
    }
}

/// The battles there are to start, read afresh.
///
/// # Errors
/// A presets file that cannot be read.
pub fn presets() -> Result<Vec<Preset>, String> {
    let file = ConfigManager::try_config()
        .map(|c| c.staged_battles.presets_file.clone())
        .unwrap_or_default();
    load(&file)
}

/// The preset `name`.
fn find(name: &str) -> Result<Preset, String> {
    let all = presets()?;
    named(&all, name).cloned().ok_or_else(|| {
        let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        format!(
            "There is no battle called {name}. There are {}.",
            names.join(", ")
        )
    })
}

/// Whether this world has everyone `preset` fields.
fn check(w: &World, preset: &Preset) -> Result<(), String> {
    for c in preset.monsters.iter().chain(&preset.creatures) {
        let weenie = w
            .content
            .get_cached_weenie(c.class)
            .ok_or_else(|| format!("This world has no creature of class {}.", c.class))?;
        if weenie.weenie_type != WeenieType::Creature || weenie.properties_generator.is_some() {
            return Err(format!(
                "Class {} is not a creature that can fight.",
                c.class
            ));
        }
    }
    if !preset.players.is_empty() {
        let kinds = fighters::maker().map_or_else(Vec::new, |m| (m.kinds)(w));
        for kind in preset.players.iter().flat_map(|p| &p.kinds) {
            if !kinds.contains(kind) {
                return Err(format!(
                    "This world has no {kind} players. It has {}.",
                    kinds.join(", ")
                ));
            }
        }
    }
    Ok(())
}

/// Where a battle is to be: a place to be centered on, or beside whoever starts it.
fn ground(
    w: &World,
    preset: &Preset,
    starter: Option<ObjectGuid>,
    at: Option<Position>,
) -> Result<(Field, Position), String> {
    let centered = at.is_some();
    let from = at
        .or_else(|| w.objects.get(starter?)?.location())
        .ok_or("Say where: a battle started from the console needs a place, as 42.1N 33.6E.")?;
    if from.indoors() {
        return Err("A battle needs open ground. Go outdoors first.".into());
    }
    Ok((Field::new(preset, &from, centered), from))
}

/// Starts the battle `name` beside `starter`, or centered on `at`, for `minutes` if given, and
/// answers what was started.
///
/// # Errors
/// Why it was not.
pub fn start(
    w: &mut World,
    name: &str,
    starter: Option<ObjectGuid>,
    at: Option<Position>,
    minutes: Option<u32>,
) -> Result<String, String> {
    let mut preset = find(name)?;
    preset.minutes = minutes.unwrap_or(preset.minutes);
    begin(w, preset, starter, at)
}

/// [`start`] of a preset in hand.
///
/// # Errors
/// As [`start`].
pub fn begin(
    w: &mut World,
    preset: Preset,
    starter: Option<ObjectGuid>,
    at: Option<Position>,
) -> Result<String, String> {
    if w.staged_battles.battle.is_some() {
        return Err("A battle is on already. Stop it first.".into());
    }
    if busy(w) {
        return Err("The last battle is still being cleared away. Try again in a moment.".into());
    }
    check(w, &preset)?;
    let (field, from) = ground(w, &preset, starter, at)?;
    // The land under it, before anyone looks for a place to stand.
    let block = landblock_manager::get_landblock(w, from.landblock_id(), true, false);
    landblock::set_active(w, block, false);
    if !field.stands(w) {
        return Err("The ground there is too steep. Pick somewhere flatter.".into());
    }
    let now = crate::ai_players::now(w);
    let minutes = preset.minutes;
    if let (Some(p), true) = (starter, preset.safe) {
        set_safe(w, p, true);
    }
    let totals = preset.totals();
    let mut draw = Draw::new(preset.seed);
    let posts = posts(&preset, &mut draw, now);
    let s = &mut w.staged_battles;
    s.times = Times::default();
    s.last.clear();
    let text = format!(
        "The battle {} has begun: {} monsters against {} fighters, {}.",
        preset.name,
        totals.0,
        totals.1,
        if minutes == 0 {
            "until it is stopped".to_owned()
        } else {
            format!("for {minutes} minutes")
        }
    );
    log::info!("Staged battles: {text} Seed {}.", preset.seed);
    s.battle = Some(Battle {
        field,
        starter,
        started: now,
        ends: (minutes > 0).then(|| now + f64::from(minutes) * 60.0),
        posts,
        totals,
        draw,
        next_fill: now,
        next_make: now,
        next_count: now,
        next_wake: now,
        unmade: BTreeMap::new(),
        tally: Tally::default(),
        preset,
    });
    Ok(text)
}

/// `preset`'s posts, each side's kinds mixed through its ranks and the two sides filled together.
fn posts(preset: &Preset, draw: &mut Draw, now: f64) -> Vec<Post> {
    let creatures = |all: &[empyrean_common::staged_battles::Creatures]| -> Vec<Who> {
        all.iter()
            .flat_map(|c| (0..c.count).map(|_| Who::Creature(c.class)))
            .collect()
    };
    let mut monsters = creatures(&preset.monsters);
    let mut fighters = creatures(&preset.creatures);
    for p in &preset.players {
        let kinds = u32::try_from(p.kinds.len()).unwrap_or(1);
        fighters.extend((0..p.count).map(|i| {
            Who::Player(Order {
                kind: p.kinds[(i % kinds) as usize].clone(),
                level: p.level,
                outfit: i / kinds % p.outfits,
                seed: preset.seed,
            })
        }));
    }
    draw.shuffle(&mut monsters);
    draw.shuffle(&mut fighters);
    let ranks = |side: Side, all: Vec<Who>| {
        let count = all.len();
        all.into_iter().enumerate().map(move |(place, who)| {
            #[allow(clippy::cast_precision_loss)]
            let share = place as f64 / count as f64;
            let post = Post {
                side,
                place,
                who,
                holder: None,
                due: Some(now),
            };
            (share, post)
        })
    };
    let mut all: Vec<(f64, Post)> = ranks(Side::Monsters, monsters)
        .chain(ranks(Side::Fighters, fighters))
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    all.into_iter().map(|(_, p)| p).collect()
}

/// Ends the battle, if one is on, because of `why`; it is cleared away over the next ticks.
/// Answers what to say of it.
pub fn stop(w: &mut World, why: &str) -> Option<String> {
    let mut last = status(w);
    let battle = w.staged_battles.battle.take()?;
    let text = format!("The battle {} is over: {why}.", battle.preset.name);
    log::info!("Staged battles: {text} {}", last.join(" "));
    last.insert(0, text.clone());
    w.staged_battles.last = last;
    clear_shots(w);
    Some(text)
}

/// The server is shutting down: everyone in a battle is gone at once.
pub fn shut_down(w: &mut World) {
    if w.staged_battles.is_empty() {
        return;
    }
    stop(w, "the server is shutting down");
    let all: Vec<ObjectGuid> = w.staged_battles.members.keys().copied().collect();
    for g in all {
        remove(w, g);
    }
}

/// The spells and missiles in flight that someone in a battle, or gone from the world, let fly.
fn shots(w: &World) -> Vec<ObjectGuid> {
    landblock_manager::get_loaded_landblocks(w)
        .into_iter()
        .filter_map(|id| w.landblock_manager.landblocks.get(id))
        .flat_map(landblock::Landblock::get_all_world_objects_for_diagnostics)
        .filter(|g| {
            w.objects
                .get(*g)
                .and_then(|o| o.projectile)
                .and_then(|l| l.source)
                .is_some_and(|s| is_member(w, s) || !w.objects.contains(s))
        })
        .collect()
}

fn clear_shots(w: &mut World) {
    w.staged_battles.sweeping = true;
    for g in shots(w) {
        crate::world_objects::world_object::destroy(w, g, true, false);
    }
    w.staged_battles.sweeping = false;
}

/// Takes `g` out of the world and the battle.
fn remove(w: &mut World, g: ObjectGuid) {
    let member = w.staged_battles.members.get(&g).copied();
    w.staged_battles.fighters.remove(&g);
    match member.and_then(|m| m.session) {
        Some(session) => fighters::leave(w, g, session),
        None if w.objects.contains(g) => {
            crate::world_objects::world_object::destroy(w, g, true, false);
        }
        None => {}
    }
    w.staged_battles.members.remove(&g);
}

/// The battle's turn on the world thread, each tick.
pub fn tick(w: &mut World) {
    if w.staged_battles.is_empty() {
        return;
    }
    let now = crate::ai_players::now(w);
    for p in std::mem::take(&mut w.staged_battles.fallen) {
        remove(w, p);
    }
    let Some(mut b) = w.staged_battles.battle.take() else {
        clear(w);
        return;
    };
    let over = b.live(w, now);
    w.staged_battles.battle = Some(b);
    if let Some(why) = over {
        let starter = w.staged_battles.battle.as_ref().and_then(|b| b.starter);
        if let Some(text) = stop(w, why) {
            tell(w, starter, &text);
        }
    }
}

/// Takes away what is left of a battle that is over, a few each tick.
fn clear(w: &mut World) {
    if w.staged_battles.last.is_empty() {
        // Its turn never ended: the tick's own log line says why.
        let text = "The last battle ended on an error, which the server's log has.";
        w.staged_battles.last.push(text.to_owned());
    }
    let started = Instant::now();
    let left: Vec<ObjectGuid> = w.staged_battles.members.keys().copied().collect();
    for g in left {
        remove(w, g);
        if started.elapsed() > BUDGET {
            return;
        }
    }
    w.staged_battles.fighters.clear();
    clear_shots(w);
    log::info!("Staged battles: the field is clear.");
}

fn tell(w: &mut World, p: Option<ObjectGuid>, text: &str) {
    let Some(p) = p.filter(|p| w.objects.contains(*p)) else {
        return;
    };
    let session = crate::world_objects::world_object_networking::shims::player_session(w, p);
    crate::network::chat_packet::send_server_message(w, session, text, ChatMessageType::Broadcast);
}

fn dead(w: &World, g: ObjectGuid) -> bool {
    w.objects.get(g).is_none_or(monster_combat::is_dead)
}

impl Battle {
    /// Its turn: counts the fallen, fills their posts, and has the faux players fight. Answers
    /// why it is over, once it is.
    fn live(&mut self, w: &mut World, now: f64) -> Option<&'static str> {
        if self.ends.is_some_and(|e| now >= e) {
            return Some("its time is up");
        }
        if now >= self.next_wake {
            self.next_wake = now + WAKE;
            self.wake(w);
        }
        if now >= self.next_count {
            self.next_count = now + COUNT;
            if let Some(why) = self.count(w, now) {
                return Some(why);
            }
        }
        if now >= self.next_fill {
            self.next_fill = now + EVERY;
            self.fill(w, now);
        }
        self.fight(w, now);
        None
    }

    /// Keeps the land it stands on awake: a faux player wakes only its own.
    fn wake(&self, w: &mut World) {
        let blocks: BTreeSet<u32> = w
            .staged_battles
            .members
            .keys()
            .filter_map(|g| w.objects.get(*g)?.current_landblock)
            .map(LandblockId::raw)
            .collect();
        for id in blocks.into_iter().map(LandblockId::new) {
            if landblock_manager::is_loaded(w, id) {
                landblock::set_active(w, id, false);
            }
        }
    }

    /// Empties the posts of the fallen, to be filled again in a while. Answers why the battle is
    /// over when a side has no one left to come.
    fn count(&mut self, w: &mut World, now: f64) -> Option<&'static str> {
        // Gone from the world and never told so (a creature destroyed by an admin, say).
        let gone: Vec<ObjectGuid> = w
            .staged_battles
            .members
            .keys()
            .filter(|g| !w.objects.contains(**g))
            .copied()
            .collect();
        for g in gone {
            remove(w, g);
        }
        for post in &mut self.posts {
            if post.holder.is_none_or(|g| is_member(w, g) && !dead(w, g)) {
                continue;
            }
            post.holder = None;
            let (fallen, again) = match post.side {
                Side::Monsters => (&mut self.tally.fallen.0, self.preset.replace_monsters),
                Side::Fighters => (&mut self.tally.fallen.1, self.preset.replace_fighters),
            };
            *fallen += 1;
            post.due = again.then_some(now + self.preset.refill_seconds);
        }
        let spent = |side: Side| {
            let mut all = self.posts.iter().filter(|p| p.side == side);
            all.all(|p| p.holder.is_none() && p.due.is_none())
        };
        if spent(Side::Monsters) {
            Some("the monsters have all fallen")
        } else if spent(Side::Fighters) {
            Some("the fighters have all fallen")
        } else {
            None
        }
    }

    /// Fills the empty posts that are due, as many as a tick has time for.
    fn fill(&mut self, w: &mut World, now: f64) {
        let started = Instant::now();
        for i in 0..self.posts.len() {
            let post = &self.posts[i];
            if post.holder.is_some() || post.due.is_none_or(|d| d > now) {
                continue;
            }
            let (side, place) = (post.side, post.place);
            let who = post.who.clone();
            let template = match &who {
                Who::Creature(_) => None,
                Who::Player(order) => match self.template(w, order, now) {
                    Some(t) => Some(t),
                    None => {
                        if self.unmade.contains_key(order) {
                            self.posts[i].due = None;
                        }
                        // One made this tick was the tick's work.
                        if started.elapsed() > BUDGET {
                            return;
                        }
                        continue;
                    }
                },
            };
            let count = if side == Side::Monsters {
                self.totals.0
            } else {
                self.totals.1
            };
            let at = self
                .field
                .place(w, side, place, count as usize, &mut self.draw);
            let holder = at.and_then(|at| match (&who, template) {
                (Who::Creature(class), _) => creature(w, side, *class, &at),
                (Who::Player(_), Some(t)) => self.player(w, &t, &at),
                _ => None,
            });
            let post = &mut self.posts[i];
            post.holder = holder;
            if holder.is_none() {
                self.tally.misplaced += 1;
                post.due = Some(now + RETRY);
            }
            if started.elapsed() > BUDGET {
                return;
            }
        }
    }

    /// The template of `order`, made now if it is time to make another.
    fn template(&mut self, w: &mut World, order: &Order, now: f64) -> Option<Arc<Template>> {
        if let Some(t) = w.staged_battles.templates.get(order) {
            return Some(Arc::clone(t));
        }
        if now < self.next_make || self.unmade.contains_key(order) {
            return None;
        }
        self.next_make = now + MAKE;
        if fighters::maker().is_some_and(|m| !(m.ready)(w)) {
            return None;
        }
        let started = Instant::now();
        let made = fighters::maker()
            .ok_or_else(|| "this server makes no players".to_owned())
            .and_then(|m| (m.make)(w, order));
        log::debug!(
            "Staged battles: a {} of level {} took {:.1} ms to make",
            order.kind,
            order.level,
            started.elapsed().as_secs_f32() * 1000.0
        );
        match made {
            Ok(t) => {
                w.staged_battles
                    .templates
                    .insert(order.clone(), Arc::new(t));
            }
            Err(e) => {
                log::warn!(
                    "Staged battles: no {} of level {}: {e}",
                    order.kind,
                    order.level
                );
                self.unmade.insert(order.clone(), e);
            }
        }
        None
    }

    fn player(&mut self, w: &mut World, t: &Template, at: &Position) -> Option<ObjectGuid> {
        let name = fighters::name(w, t.heritage, t.gender, &mut self.draw);
        let draw = Draw::new(self.draw.seed());
        match fighters::enter(w, t, &name, at, draw) {
            Ok((g, f)) => {
                w.staged_battles.fighters.insert(g, f);
                Some(g)
            }
            Err(e) => {
                log::warn!("Staged battles: {e}");
                None
            }
        }
    }

    /// Each faux player's turn.
    fn fight(&mut self, w: &mut World, now: f64) {
        if w.staged_battles.fighters.is_empty() {
            return;
        }
        let at = |w: &World, side: Side, players: bool| -> Vec<(ObjectGuid, [f32; 3])> {
            self.posts
                .iter()
                .filter(|p| p.side == side && (!players || matches!(p.who, Who::Player(_))))
                .filter_map(|p| p.holder)
                .filter(|g| !dead(w, *g))
                .filter_map(|g| {
                    Some((
                        g,
                        crate::ai_players::walk::global(&w.objects.get(g)?.location()?),
                    ))
                })
                .collect()
        };
        let monsters = at(w, Side::Monsters, false);
        let friends = at(w, Side::Fighters, true);
        let all: Vec<ObjectGuid> = w.staged_battles.fighters.keys().copied().collect();
        for g in all {
            let Some(mut f) = w.staged_battles.fighters.remove(&g) else {
                continue;
            };
            let did = fighters::live(w, &mut f, g, now, &monsters, &friends);
            if is_member(w, g) {
                w.staged_battles.fighters.insert(g, f);
            }
            match did {
                Did::Nothing => {}
                Did::Struck => self.tally.strikes += 1,
                Did::Cast(k) => {
                    *self.tally.casts.entry(k.used.word()).or_insert(0) += 1;
                    self.tally.spells.insert(k.id);
                }
            }
        }
    }
}

/// Every spell a faux player of this world could cast, read the first time it is wanted.
pub(crate) fn pool(w: &mut World) -> Arc<Vec<spells::Known>> {
    if let Some(p) = w.staged_battles.pool.clone() {
        return p;
    }
    let started = Instant::now();
    let p = spells::pool(w);
    log::debug!(
        "Staged battles: {} spells took {:.1} ms to read",
        p.len(),
        started.elapsed().as_secs_f32() * 1000.0
    );
    w.staged_battles.pool = Some(Arc::clone(&p));
    p
}

/// Brings a creature of `class` into the battle at `at`, to fight and be fought by the other side
/// only and to leave nothing behind.
fn creature(w: &mut World, side: Side, class: u32, at: &Position) -> Option<ObjectGuid> {
    let mut o =
        crate::factories::world_object_factory::create_new_world_object_by_wcid_in_world(w, class)?;
    let g = o.guid;
    o.set_faction1_bits(Some(match side {
        Side::Monsters => MONSTER_BITS,
        Side::Fighters => FIGHTER_BITS,
    }));
    o.set_visual_awareness_range(Some(AWARENESS));
    o.set_tolerance(Tolerance::None);
    o.set_generator_id(None);
    o.set_location(Some(*at));
    // It says and does nothing the story has it do.
    o.biota.properties_emote = None;
    monster::set_monster_state(&mut o);
    w.shard.keep_out(g.full());
    w.staged_battles.members.insert(
        g,
        Member {
            side,
            session: None,
        },
    );
    if w.objects.insert(o).is_err() {
        w.staged_battles.members.remove(&g);
        return None;
    }
    crate::world_objects::creature::post_insert(w, g);
    if crate::dispatch::enter_world::enter_world(w, g) && w.objects.contains(g) {
        return Some(g);
    }
    remove(w, g);
    None
}

fn clock(seconds: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let s = seconds.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// What the battle on is doing, or how the last one ended.
#[must_use]
pub fn status(w: &World) -> Vec<String> {
    let s = &w.staged_battles;
    let Some(b) = &s.battle else {
        let mut lines = s.last.clone();
        if !s.members.is_empty() {
            lines.push(format!("{} are still being cleared away.", s.members.len()));
        } else if lines.is_empty() {
            lines.push("No battle has been staged since the server started.".into());
        } else {
            lines.push("The field is clear.".into());
        }
        return lines;
    };
    let now = crate::ai_players::now(w);
    let mut lines = vec![format!(
        "The battle {} (seed {}) has run {}{}.",
        b.preset.name,
        b.preset.seed,
        clock(now - b.started),
        b.ends
            .map(|e| format!(" and has {} left", clock(e - now)))
            .unwrap_or_default()
    )];
    let ((monsters, fighters), (all_monsters, all_fighters)) = standing(w);
    lines.push(format!(
        "{monsters} of {all_monsters} monsters stand and {} have fallen. {fighters} of {all_fighters} fighters stand and {} have fallen. {} spells and missiles are in the air.",
        b.tally.fallen.0,
        b.tally.fallen.1,
        shots(w).len()
    ));
    if !b.tally.casts.is_empty() || b.tally.strikes > 0 {
        let casts: u32 = b.tally.casts.values().sum();
        let uses: Vec<String> = b
            .tally
            .casts
            .iter()
            .map(|(word, n)| format!("{n} {word}"))
            .collect();
        lines.push(format!(
            "The faux players have cast {casts} spells, {} of them different ({}), and struck or shot {} times.",
            b.tally.spells.len(),
            uses.join(", "),
            b.tally.strikes
        ));
    }
    let t = s.times.summary();
    lines.push(format!(
        "World ticks: {:.1} ms on average over the last minute, 95% within {:.1}, 99% within {:.1}, longest {:.1}. Since the start the longest is {:.1} ms and {} of {} took over 16.7.",
        t.average, t.p95, t.p99, t.longest_recent, t.longest, t.late, t.count
    ));
    if b.tally.misplaced > 0 {
        lines.push(format!(
            "{} times no one could be put where the ground was too steep or taken.",
            b.tally.misplaced
        ));
    }
    for (order, why) in &b.unmade {
        lines.push(format!(
            "No {} of level {} could be made: {why}.",
            order.kind, order.level
        ));
    }
    lines
}

/// What starting `name` would do, with nothing made or changed.
///
/// # Errors
/// Why it could not be started.
pub fn preview(
    w: &mut World,
    name: &str,
    starter: Option<ObjectGuid>,
    at: Option<Position>,
) -> Result<Vec<String>, String> {
    let p = find(name)?;
    check(w, &p)?;
    let (field, _) = ground(w, &p, starter, at)?;
    let creatures = |all: &[empyrean_common::staged_battles::Creatures]| -> Vec<String> {
        all.iter()
            .map(|c| {
                let weenie = w.content.get_cached_weenie(c.class);
                let name = weenie
                    .and_then(|x| x.get_property(empyrean_entity::enums::PropertyString::Name))
                    .unwrap_or_default();
                format!("{} {name}", c.count)
            })
            .collect()
    };
    let players = p
        .players
        .iter()
        .map(|p| format!("{} level {} {}", p.count, p.level, p.kinds.join("/")));
    let (monsters, fighters) = p.totals();
    let mut lines = vec![format!("{}: {}", p.name, p.about)];
    lines.push(format!(
        "{monsters} monsters: {}.",
        creatures(&p.monsters).join(", ")
    ));
    lines.push(format!(
        "{fighters} fighters: {}.",
        creatures(&p.creatures)
            .into_iter()
            .chain(players)
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let again = |on: bool| if on { "are" } else { "are not" };
    lines.push(format!(
        "It runs {}, with seed {}. Fallen monsters {} replaced and fallen fighters {} replaced, after {} seconds.",
        if p.minutes == 0 {
            "until it is stopped".to_owned()
        } else {
            format!("{} minutes", p.minutes)
        },
        p.seed,
        again(p.replace_monsters),
        again(p.replace_fighters),
        p.refill_seconds
    ));
    let center = crate::ai_players::walk::ground_at(w, field.center[0], field.center[1], 0.0);
    let place = crate::entity::position_extensions::get_map_coord_str(&center).unwrap_or_default();
    lines.push(format!(
        "It would be centered on {place}. Nothing was made."
    ));
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_times_come_to_an_average_shares_and_the_longest() {
        let mut t = Times::default();
        for i in 1..=100_u8 {
            t.add(f32::from(i), true);
        }
        t.add(500.0, false);
        let s = t.summary();
        assert!((s.average - 50.5).abs() < 0.01);
        assert_eq!((s.p95, s.p99, s.longest_recent), (96.0, 100.0, 100.0));
        assert_eq!((s.longest, s.late, s.count), (500.0, 84, 100));
        assert_eq!(Times::default().summary(), Summary::default());
    }

    #[test]
    fn a_seed_draws_the_same_ranks_and_the_sides_fill_together() {
        let all = empyrean_common::staged_battles::parse(empyrean_common::staged_battles::BUILTIN);
        let all = all.unwrap();
        let p = named(&all, "elementals").unwrap();
        let draw = |seed| posts(p, &mut Draw::new(seed), 0.0);
        let who = |all: &[Post]| all.iter().map(|p| p.who.clone()).collect::<Vec<_>>();
        assert_eq!(who(&draw(3)), who(&draw(3)));
        assert_ne!(who(&draw(3)), who(&draw(4)));
        let posts = draw(3);
        assert_eq!(posts.len(), 90);
        let first = &posts[..30];
        assert_eq!(
            first.iter().filter(|p| p.side == Side::Fighters).count(),
            10
        );
    }
}
