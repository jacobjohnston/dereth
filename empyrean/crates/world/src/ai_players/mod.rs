//! AI Players: server-controlled characters that play like players. Not ACE; see `AI_PLAYERS.md`.
//!
//! Each AI Player is a character on the `aiplayers` account, in the world as a Player with a stub
//! session: a [`SessionData`] whose id the transport does not know, so what is sent to it is
//! dropped. [`tick`] runs on the world thread: it finishes logins and teleports (no client answers
//! for an AI Player), and every few seconds the director logs AI Players in near real players and
//! out again when none is near.

pub mod activity;
pub mod advocates;
pub mod arrival;
pub mod buff;
pub mod chat;
pub mod commands;
pub mod control;
pub mod doors;
pub mod dossier;
pub mod escort;
pub mod extensions;
pub mod fellows;
pub mod flee;
pub mod hunt;
pub mod journal;
pub mod knowledge;
pub mod levels;
pub mod lfg;
pub mod names;
pub mod packs;
pub mod places;
pub mod planner;
pub mod remarks;
pub mod reports;
pub mod routes;
pub mod schedule;
pub mod selfbuff;
pub mod situation;
pub mod spells;
pub mod suit;
pub mod towns;
pub mod trade;
pub mod travel;
pub mod walk;
pub mod wiki;

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use empyrean_entity::enums::{AccessLevel, MagicSchool, SkillAdvancementClass};
use empyrean_entity::{ObjectGuid, Position};
use empyrean_net::{SessionId, SessionState};

use crate::managers::{player_manager, world_manager};
use crate::sessions::{self, SessionData};
use crate::world_objects::{player_location, player_networking};
use crate::World;

/// What an AI Player's name starts with, as an admin's starts with `+`.
pub const MARKER: char = '~';
/// The account every AI Player is a character of.
pub const ACCOUNT: &str = "aiplayers";
/// The server property that switches AI Players on.
pub const PROPERTY: &str = "ai_players_enabled";

/// Seconds between logouts past the cap, and before logins again after one failed.
const LOGIN_EVERY: f64 = 5.0;
/// At most this many logins in one look of the director.
const FILL_AT_ONCE: usize = 40;
/// How often the director looks again.
const DIRECTOR_EVERY: f64 = 2.0;
/// Seconds between the AI Players' turns while no real player is online.
const IDLE_TURN: f64 = 1.0;
/// AI Players log in within this many metres of a real player.
const SPAWN_RADIUS: f64 = 5000.0;
/// And stay while one is within this many.
const KEEP_RADIUS: f64 = 6000.0;
/// Seconds a login may take before it is given up.
const LOGIN_TIMEOUT: f64 = 60.0;
/// Seconds an AI Player stays in portal space, as a client would.
const PORTAL_SPACE: f64 = 1.0;
/// Seconds an AI Player may lie dead before it is sent to its lifestone (a death cut short by a
/// fault would otherwise leave it dead, and a shutdown waiting on its logout).
const DEAD_AT_MOST: f64 = 30.0;
/// Seconds after an AI Player comes into the world (a login, a portal, a recall) that no monster
/// targets or hits it.
pub const ARRIVAL_GRACE: f64 = 20.0;
/// `[ai_players]` in `empyrean.toml`, or its defaults.
fn settings() -> empyrean_common::master_configuration::AiPlayersConfiguration {
    empyrean_common::config_manager::ConfigManager::try_config()
        .map(|c| c.ai_players.clone())
        .unwrap_or_default()
}
/// Metres in one map unit.
const METRES_PER_UNIT: f64 = 240.0;

/// A new AI Player to make: its name, heritage, gender and level, and the seed its build and gear
/// are rolled with.
#[derive(Debug, Clone)]
pub struct BotRequest {
    pub name: String,
    pub heritage: u32,
    pub gender: u32,
    pub level: u32,
    pub seed: u64,
}

/// Makes a new AI Player's character on `account`; answers its id. The command crate makes it,
/// with the playtest characters' builds and gear.
pub type BuildFn = fn(&mut World, account: &str, request: &BotRequest) -> Result<u32, String>;

static BUILDER: OnceLock<BuildFn> = OnceLock::new();

/// Sets how new AI Players are made (once, at startup).
pub fn set_builder(build: BuildFn) {
    let _ = BUILDER.set(build);
}

/// Fills an AI Player's pack with what a player of its level carries. The command crate fills it,
/// with the playtest characters' loot tiers.
pub type StockFn = fn(&mut World, ObjectGuid);

static STOCKER: OnceLock<StockFn> = OnceLock::new();

/// Sets how AI Players' packs are filled (once, at startup).
pub fn set_stocker(stock: StockFn) {
    let _ = STOCKER.set(stock);
}

/// Whether AI Player `p` stands in a dungeon (not a building on the land).
pub(super) fn in_dungeon(w: &mut World, p: ObjectGuid) -> bool {
    let Some(at) = w.objects.get(p).and_then(|o| o.location()) else {
        return false;
    };
    if !at.indoors() {
        return false;
    }
    let id = empyrean_entity::LandblockId::new(at.landblock_id().raw() | 0xFFFF);
    w.landblock_manager
        .landblocks
        .get_mut(id)
        .is_some_and(crate::entity::landblock::Landblock::is_dungeon)
}

/// Seconds a fellow's player stands still before it buffs itself.
const STILL_FOR: f64 = 5.0;

/// Whether fighter `id` is free to buff itself: a hunter between fights with nothing to loot, a
/// fellow not fighting and standing with the one it follows.
fn free_to_buff(w: &World, id: u32, p: ObjectGuid, now: f64) -> bool {
    let Some(b) = w.ai_players.bots.get(&id) else {
        return false;
    };
    if let Some(f) = &b.fellow {
        let near = match (
            w.objects.get(p).and_then(|o| o.location()),
            w.objects.get(f.follow).and_then(|o| o.location()),
        ) {
            (Some(a), Some(c)) => chat::metres(&a, &c).is_some_and(|d| d <= 8.0),
            _ => false,
        };
        // Beside its player, who has stood still a while: not while they are on the move. Or
        // waiting where it is, with no way to them.
        return f.fight.target.is_none()
            && f.travel.is_none()
            && (near && !f.arrive_then_wait && now - f.still_since >= STILL_FOR
                || f.stranded.is_some());
    }
    b.hunt
        .as_ref()
        .is_some_and(|h| h.target.is_none() && h.loot.is_empty())
}

/// Once its inventory has loaded after a login: a thin pack is filled, unless it is laden already.
fn stock(w: &mut World, id: u32, p: ObjectGuid) {
    let due = w.ai_players.bots.get(&id).is_some_and(|b| !b.stocked);
    let loaded = w
        .objects
        .get(p)
        .and_then(|o| o.container.as_ref())
        .is_some_and(|c| c.container.inventory_loaded);
    if !due || !loaded {
        return;
    }
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.stocked = true;
    }
    // Never short of spell components, however it was made.
    if let Some(o) = w.objects.get_mut(p) {
        o.set_property(
            empyrean_entity::enums::PropertyBool::SpellComponentsRequired,
            false,
        );
        o.set_property(
            empyrean_entity::enums::PropertyBool::SafeSpellComponents,
            true,
        );
    }
    // An Advocate takes up its part; one that played one before and is not now leaves it.
    let advocate = w.ai_players.bots.get(&id).is_some_and(|b| b.advocate);
    if advocate && !advocates::flagged(w, p) {
        advocates::make(w, id, p);
    }
    if advocate {
        suit::dress(w, p);
    } else if !advocate && advocates::flagged(w, p) {
        advocates::unmake(w, id, p);
    }
    // Thin, and not already as laden as it can be.
    let light = w.objects.get(p).is_some_and(|o| {
        let capacity = crate::world_objects::player_inventory::get_encumbrance_capacity(w, o);
        o.encumbrance_val().unwrap_or(0) * 10 < capacity * 7
    });
    // Not within 6 hours of a trade, nor while it holds more than twice its allowance.
    let recent = w
        .ai_players
        .traded_at
        .get(&id)
        .is_some_and(|t| now(w) - t < trade::RESTOCK_AFTER);
    let level = w
        .objects
        .get(p)
        .and_then(crate::world_objects::world_object::WorldObject::level)
        .and_then(|l| u32::try_from(l).ok())
        .unwrap_or(1);
    let (pyreals, notes) = trade::coin_held(w, p);
    let rich = pyreals + notes > 2 * packs::allowance(level);
    if light && !recent && !rich && carried(w, p).len() < STOCKED {
        if let Some(fill) = STOCKER.get() {
            fill(w, p);
        }
        if let Some(b) = w.ai_players.bots.get_mut(&id) {
            b.bought.clear();
        }
    }
}

/// Items in a pack below which an AI Player's is filled when it logs in.
pub const STOCKED: usize = 12;

/// The items AI Player `p` carries in its packs, not worn or wielded.
#[must_use]
pub fn carried(w: &World, p: ObjectGuid) -> Vec<ObjectGuid> {
    let mut out = Vec::new();
    let mut open = vec![p];
    while let Some(c) = open.pop() {
        for item in crate::world_objects::container::inventory_values(w, c) {
            if w.objects.get(item).is_some_and(|o| o.is_container()) {
                open.push(item);
            } else {
                out.push(item);
            }
        }
    }
    out
}

/// AI Player `p` puts wielded `g` in its pack, as a client's dequip does; answers whether it did.
/// With no room for it, `g` stays wielded.
pub fn stow(w: &mut World, p: ObjectGuid, g: ObjectGuid) -> bool {
    use crate::world_objects::player_inventory::{self, DequipObjectAction};
    let at = w
        .objects
        .get(g)
        .and_then(crate::world_objects::world_object::WorldObject::current_wielded_location);
    // A dequip to the pack leaves `g` nowhere until it is put there.
    if player_inventory::try_dequip_object_with_networking(
        w,
        p,
        g,
        DequipObjectAction::DequipToPack,
    )
    .is_none()
    {
        return false;
    }
    if player_inventory::try_create_in_inventory_with_networking(w, p, g).is_some() {
        return true;
    }
    if let Some(at) = at {
        player_inventory::try_equip_object_with_networking(w, p, g, at);
    }
    false
}

/// Where an AI Player is in its life.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stage {
    /// Its character is loading.
    Entering {
        since: f64,
    },
    /// In portal space, on its way to `since + PORTAL_SPACE`.
    Teleporting {
        since: f64,
    },
    InWorld,
    LoggingOut,
}

/// One AI Player in the world.
#[derive(Debug, Clone)]
pub struct Bot {
    pub session: SessionId,
    pub stage: Stage,
    /// The town it was sent to, by [`towns::all`] index.
    pub town: usize,
    /// When no real player was last near, if none is now.
    pub alone_since: Option<f64>,
    /// Whether it stands where it belongs: it arrives so, and a portal into a dungeon undoes it.
    pub placed: bool,
    /// When it last came out of portal space into the world.
    pub appeared: f64,
    /// Where it is walking.
    pub walk: Option<walk::Walk>,
    /// Its client's game action sequence.
    pub stamp: u32,
    /// When it next does something.
    pub idle_until: f64,
    pub sitting: bool,
    /// A hunter's ground and fight; `None` for a town AI Player.
    pub hunt: Option<hunt::Hunt>,
    /// The real player a town AI Player is buffing, and when it next looks for one.
    pub buffing: Option<buff::Buffing>,
    pub next_buff_look: f64,
    /// A town AI Player's errand, and where the last one was.
    pub errand: Option<places::Kind>,
    pub errand_at: Option<[f32; 2]>,
    /// In a real player's fellowship: whom it follows and its fight.
    pub fellow: Option<fellows::Fellow>,
    /// Running from a monster far above it, and the monsters it keeps away from.
    pub flee: flee::Flee,
    /// Whether it is running on its own steps (not a planned walk), and when it next steps.
    pub running: bool,
    pub step_at: f64,
    /// The motion it last sent, and when it last stepped.
    pub gait: walk::Gait,
    pub stepped_at: f64,
    /// Until when it waits where it stands, as a real player asked.
    pub hold_until: f64,
    /// Whether its pack has been looked at since it logged in.
    pub stocked: bool,
    /// When it was last found dead and not yet revived.
    pub dead_since: Option<f64>,
    /// Its route indoors, while it closes in on something there.
    pub indoor: Option<walk::Indoor>,
    /// Buffing itself, and when it next looks whether it should.
    pub selfbuff: Option<selfbuff::Round>,
    pub next_selfbuff: f64,
    /// Whether it plays its town's Advocate, and the weapons it put away to.
    pub advocate: bool,
    pub stowed: Vec<(ObjectGuid, empyrean_entity::enums::EquipMask)>,
    /// What has happened to it lately.
    pub journal: journal::Journal,
    /// Its open trade window.
    pub trade: Option<trade::Trade>,
    /// Slots it bought an upgrade for since it last restocked.
    pub bought: Vec<u32>,
    /// The rest of a reply: when each line is said, to whom and how.
    pub lines: std::collections::VecDeque<(f64, ObjectGuid, chat::Channel, String)>,
    /// A town AI Player's day, and when it next goes hunting or comes back to town.
    pub day: Option<schedule::Day>,
    pub shift_at: f64,
    /// Its tries at doors lately, and the last door that shut its way: what it asks, and when.
    pub doors: Vec<doors::Try>,
    pub shut: Option<(ObjectGuid, doors::Shut, f64)>,
    /// Trips through portal space since it logged in: deaths, portals and recalls.
    pub trips: u32,
}

/// The world's AI Players.
#[derive(Debug, Default)]
pub struct AiPlayersState {
    account_id: Option<u32>,
    /// Whether an existing account has been looked for.
    account_sought: bool,
    /// By character id.
    pub bots: BTreeMap<u32, Bot>,
    /// When the next ordinary AI Player may log in (Advocates don't wait).
    pub next_login: f64,
    next_director: f64,
    /// With no real player online, when the AI Players' next turn comes.
    next_idle_turn: f64,
    /// Since when no real player has been online.
    empty_since: Option<f64>,
    next_stub: u16,
    /// Where each real player last stood outdoors, by character id.
    last_outdoor: HashMap<u32, (f64, f64)>,
    rng: u64,
    /// The route planner's thread, started with the first route.
    planner: Option<planner::Planner>,
    /// The land's monster levels, worked out as asked.
    pub levels: levels::Levels,
    /// Keeps every AI Player in whether or not a real player is near (load runs).
    pub pinned: bool,
    /// `max_total` over the configuration's (load runs).
    pub max_total_override: Option<u32>,
    /// Stand-ins for real players, as map coordinates (load runs).
    pub extra_anchors: Vec<(f64, f64)>,
    /// Logins as fast as the director can make them (load runs).
    pub fast_fill: bool,
    /// When the next AI Player may leave because real players are many.
    next_fade: f64,
    /// Real players no hunter could be placed near lately, by where they stand (tenths of a map
    /// unit), and until when they are passed over.
    barren: HashMap<(i32, i32), f64>,
    /// Logins that failed, by why (for operators and load runs).
    pub failures: std::collections::BTreeMap<String, u32>,
    /// Towns whose Advocate failed to log in, by town, until when it is not tried again.
    pub advocate_retry: HashMap<usize, f64>,
    /// The verbose log's look at what each AI Player is doing.
    pub activity: activity::Watch,
    /// Real players buffed lately, by character id, until when they are left be.
    pub buffed: HashMap<u32, f64>,
    /// Buffs AI Players have cast (for operators).
    pub buffs_cast: u64,
    /// Each town's places, read once.
    pub places: HashMap<usize, std::sync::Arc<Vec<places::Place>>>,
    /// The world's places from its content, and its towns, each worked out once.
    pub world_places: std::sync::OnceLock<std::sync::Arc<dereth_world_places::WorldPlaces>>,
    pub towns: std::sync::OnceLock<std::sync::Arc<Vec<towns::Town>>>,
    /// The plainest ammunition class of each ammunition type, looked up as needed.
    ammo: HashMap<i32, Option<u32>>,
    /// Each landblock's doors, found once.
    pub doors: HashMap<u16, Vec<ObjectGuid>>,
    /// The plainest caster class, looked up once.
    plain_caster: Option<Option<u32>>,
    /// The world's player spells by family, built at an Advocate's first question about spells.
    spell_families: Option<std::sync::Arc<Vec<spells::Family>>>,
    /// The world's portal network, built at an Advocate's first question about the way somewhere.
    pub routes: Option<std::sync::Arc<routes::Network>>,
    /// Each real player's last routes, by character id: where to, and each route's notebook pages.
    pub route_pages: HashMap<u32, (String, Vec<Vec<routes::Page>>)>,
    /// Talking through Claude, started with the first line a real player says to an AI Player.
    pub chat: Option<chat::Chat>,
    /// What answers in Claude's place (tests).
    pub chat_backend: Option<std::sync::Arc<dyn chat::Backend>>,
    /// `[ai_chat] daily_token_limit` over the configuration's (tests).
    pub chat_token_limit: Option<u64>,
    chat_ready: Vec<chat::Answer>,
    /// Problems AI Players filed for the administrators.
    pub reports: reports::Reports,
    /// Fellows' next remarks to their fellowships.
    pub remarks: remarks::Remarks,
    /// `[ai_players] max_companions` over the configuration's (tests).
    pub max_companions_override: Option<u32>,
    /// `[ai_players] escort_minutes` over the configuration's (tests).
    pub escort_minutes_override: Option<u32>,
    /// `[ai_players] advocates` over the configuration's (tests).
    pub advocates_override: Option<bool>,
    /// `[ai_players] trade_enabled` over the configuration's (tests).
    pub trade_enabled_override: Option<bool>,
    /// When each AI Player last completed a trade, by character id (forgotten on restart).
    pub traded_at: HashMap<u32, f64>,
    /// Trade-room adverts answered: when each player's last was, and the last of all.
    pub ads: HashMap<u32, f64>,
    pub last_ad: Option<f64>,
    /// The server's reading of an advert, by AI Player and player, for its `ad` line.
    pub ad_readings: HashMap<(u32, u32), String>,
    /// When each real player's LFG line was last answered, and any LFG line.
    pub lfg: HashMap<u32, f64>,
    pub last_lfg: Option<f64>,
    /// The AI fellows each extension client was last sent, by player, and when to look again.
    pub fellows_sent: HashMap<u32, Vec<dereth_protocol::extensions::AiFellow>>,
    pub next_fellows_look: f64,
    /// What Advocates are told, built once.
    pub knowledge: knowledge::Knowledge,
    /// Each town's Advocate's post, worked out once.
    pub posts: HashMap<usize, advocates::Post>,
    /// Where each AI Player still logging in arrives, in world metres.
    pub arrivals: HashMap<u32, [f32; 2]>,
    /// Players each Advocate has greeted this run, and the greeting line each used last.
    pub greeted: std::collections::HashSet<(u32, u32)>,
    pub greeting_last: HashMap<u32, usize>,
    /// `[ai_players] advocate_greeting` over the configuration's (tests).
    pub advocate_greeting_override: Option<bool>,
    /// The wiki knowledge base Advocates draw on.
    pub wiki: wiki::Wiki,
    /// `[ai_chat] wiki_dir` over the configuration's (tests).
    pub wiki_dir_override: Option<String>,
    /// `[ai_players] town_hunt_minutes` over the configuration's, in seconds (tests).
    pub town_hunt_seconds_override: Option<f64>,
    /// `[ai_players] advocate_max_grant_level` over the configuration's (tests).
    pub max_grant_level_override: Option<u32>,
    /// `[ai_players] advocate_max_buff_level` over the configuration's (tests).
    pub max_buff_level_override: Option<u32>,
    /// The buffs Advocates give at each spell level, from the world's spell table.
    pub advocate_buffs: HashMap<u32, Vec<u32>>,
    /// The portal each player last used, by character id.
    pub portals_taken: HashMap<u32, travel::Taken>,
}

impl AiPlayersState {
    fn next_random(&mut self) -> u64 {
        if self.rng == 0 {
            self.rng = 0x9E37_79B9_7F4A_7C15;
        }
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next_random() % (n.max(1) as u64)).unwrap_or(0)
    }

    fn unit(&mut self) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let v = (self.next_random() >> 40) as f32 / (1u64 << 24) as f32;
        v
    }
}

/// Whether AI Players are switched on.
#[must_use]
pub fn enabled(w: &World) -> bool {
    player_manager::property_manager_get_bool(w, PROPERTY)
}

/// Switches AI Players on or off: off logs every one out, on lets the director log them in.
pub fn set_enabled(w: &mut World, on: bool) {
    crate::managers::property_manager::modify_bool(w, PROPERTY, on);
    w.ai_players.next_director = 0.0;
}

/// Whether character `guid` is an AI Player.
#[must_use]
pub fn is_ai_player(w: &World, guid: u32) -> bool {
    if crate::staged_battles::is_faux_player(w, guid) {
        return true;
    }
    let Some(account) = w.ai_players.account_id else {
        return false;
    };
    let pm = &w.player_manager;
    pm.online_players
        .get(&guid)
        .and_then(|p| p.account.as_ref())
        .or_else(|| {
            pm.offline_players
                .get(&guid)
                .and_then(|p| p.account.as_ref())
        })
        .is_some_and(|a| a.account_id == account)
}

/// Whether no monster may target or hit character `guid`: an AI Player loading, in portal space,
/// or less than [`ARRIVAL_GRACE`] in the world.
#[must_use]
pub fn untouchable(w: &World, guid: u32) -> bool {
    w.ai_players.bots.get(&guid).is_some_and(|b| match b.stage {
        Stage::Entering { .. } | Stage::Teleporting { .. } => true,
        Stage::InWorld => now(w) - b.appeared < ARRIVAL_GRACE,
        Stage::LoggingOut => false,
    })
}

/// When `bot` is an AI Player, tells `asker` it can't do `what` and answers true.
pub fn turn_away(w: &mut World, asker: ObjectGuid, bot: u32, what: &str) -> bool {
    if !is_ai_player(w, bot) {
        return false;
    }
    let name = name_of(w, ObjectGuid::new(bot)).unwrap_or_default();
    let session = crate::world_objects::world_object_networking::shims::player_session(w, asker);
    crate::network::chat_packet::send_server_message(
        w,
        session,
        &format!("{name} is an AI Player and can't {what}."),
        empyrean_entity::enums::ChatMessageType::Broadcast,
    );
    true
}

/// Whether `session` is an AI Player's, still loading, which the session sweep must keep.
#[must_use]
pub fn holds(w: &World, session: SessionId) -> bool {
    w.ai_players
        .bots
        .values()
        .any(|b| b.session == session && matches!(b.stage, Stage::Entering { .. }))
}

/// `g`'s name, or its offline player's; `None` when neither is known (`world_object_name` panics
/// on an object gone from the world).
#[must_use]
pub fn name_of(w: &World, g: ObjectGuid) -> Option<String> {
    if w.objects.get(g).is_some() {
        return crate::world_objects::world_object::world_object_name(w, g);
    }
    w.player_manager
        .offline_players
        .get(&g.full())
        .and_then(|p| p.name())
}

/// Metres between `a` and `b`, body to body; `None` when either has no body (gone, or logging
/// out), where the server's measure panics.
#[must_use]
pub fn body_distance(w: &World, a: ObjectGuid, b: ObjectGuid) -> Option<f64> {
    let has = |g| w.objects.get(g).is_some_and(|o| o.phys.is_some());
    (has(a) && has(b))
        .then(|| crate::world_objects::monster_navigation::get_distance_to_object(w, a, b, true))
}

/// Every online player who is not an AI Player.
#[must_use]
pub fn real_players_online(w: &World) -> Vec<ObjectGuid> {
    player_manager::get_all_online(w)
        .into_iter()
        .filter(|g| !is_ai_player(w, g.full()))
        .collect()
}

/// How many AI Players the world may hold now: `max_total`, less one for each real player online
/// past `fade_from_players`.
#[must_use]
pub fn cap(w: &World) -> usize {
    let s = settings();
    let real = u32::try_from(real_online_count(w).max(0)).unwrap_or(0);
    let max_total = w.ai_players.max_total_override.unwrap_or(s.max_total);
    cap_of(max_total, s.fade_from_players, real)
}

/// [`cap`] for `real` players online.
#[must_use]
pub fn cap_of(max_total: u32, fade_from: u32, real: u32) -> usize {
    let over = real.saturating_sub(fade_from);
    usize::try_from(max_total.saturating_sub(over)).unwrap_or(usize::MAX)
}

/// How many players are online, not counting AI Players.
#[must_use]
pub fn real_online_count(w: &World) -> i32 {
    i32::try_from(real_players_online(w).len()).unwrap_or(i32::MAX)
}

/// The world's clock, in seconds.
pub fn now(w: &World) -> f64 {
    w.now.monotonic.as_secs_f64()
}

/// The AI Players' turn on the world thread, each tick.
pub fn tick(w: &mut World) {
    let now = now(w);
    if w.ai_players.account_id.is_none() {
        // Made only when there is someone to log in; an existing one is found at once.
        if !w.ai_players.account_sought {
            w.ai_players.account_sought = true;
            find_account(w);
        }
        let wanted = enabled(w) || advocates::wanted(w);
        if w.ai_players.account_id.is_none() && (!wanted || !ensure_account(w)) {
            return;
        }
    }
    // No real player online: a turn once a second, not every tick.
    let real = w
        .player_manager
        .online_players
        .keys()
        .any(|g| !w.ai_players.bots.contains_key(g));
    if !real && !w.ai_players.fast_fill {
        if now < w.ai_players.next_idle_turn {
            return;
        }
        w.ai_players.next_idle_turn = now + IDLE_TURN;
    }
    advance(w, now);
    walk::take_routes(w);
    chat::take_answers(w);
    chat::say_lines(w);
    remarks::tick(w, now);
    live(w, now);
    extensions::tick(w, now);
    activity::tick(w, now);
    if now < w.ai_players.next_director {
        return;
    }
    w.ai_players.next_director = now
        + if w.ai_players.fast_fill {
            0.1
        } else {
            DIRECTOR_EVERY
        };
    direct(w, now);
}

/// Finds the AI Players' account, if it has been made.
fn find_account(w: &mut World) {
    let found = w.auth.lock().get_account_by_name(ACCOUNT);
    if let Some(a) = found {
        w.ai_players.account_id = Some(a.account_id);
    }
}

/// Finds or makes the AI Players' account.
fn ensure_account(w: &mut World) -> bool {
    let mut auth = w.auth.lock();
    let account = auth.get_account_by_name(ACCOUNT).or_else(|| {
        let password = format!("{:032x}", w.ai_players.next_random() as u128 * 31 + 7);
        auth.create_account(
            ACCOUNT,
            &password,
            AccessLevel::Player,
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        )
        .ok()
    });
    drop(auth);
    match account {
        Some(a) => {
            w.ai_players.account_id = Some(a.account_id);
            true
        }
        None => {
            log::warn!("AI Players: the {ACCOUNT} account could not be made");
            false
        }
    }
}

/// What [`advance`] reads of a Bot.
struct Seen {
    session: SessionId,
    stage: Stage,
    gait: walk::Gait,
    placed: bool,
    town: usize,
}

/// Finishes what no client answers for: the login, and each trip through portal space.
fn advance(w: &mut World, now: f64) {
    let ids: Vec<u32> = w.ai_players.bots.keys().copied().collect();
    for id in ids {
        // The few fields it reads, not the whole Bot (its journal and conversations), each tick.
        let Some(bot) = w.ai_players.bots.get(&id).map(|b| Seen {
            session: b.session,
            stage: b.stage,
            gait: b.gait,
            placed: b.placed,
            town: b.town,
        }) else {
            continue;
        };
        if w.sessions.get(bot.session).is_none() {
            w.ai_players.bots.remove(&id);
            continue;
        }
        let player = w
            .sessions
            .player(bot.session)
            .filter(|p| w.objects.get(*p).is_some());
        if let Some(p) = player {
            revive_if_stuck(w, id, p, now);
        }
        match bot.stage {
            Stage::Entering { since } => {
                if let Some(p) = player {
                    login_complete(w, p);
                    learn_spells(w, p);
                    resupply(w, p);
                    set_stage(w, id, Stage::InWorld);
                    arrived(w, id, p);
                } else if now - since > LOGIN_TIMEOUT {
                    log::warn!("AI Players: character {id:#x} did not load; given up");
                    w.sessions.remove(bot.session);
                    w.ai_players.bots.remove(&id);
                    w.ai_players.arrivals.remove(&id);
                    drop_half_entered(w, ObjectGuid::new(id));
                }
            }
            Stage::Teleporting { since } => {
                if let Some(p) = player {
                    if now - since >= PORTAL_SPACE {
                        if teleporting(w, p) {
                            player_location::on_teleport_complete(w, p);
                        }
                        set_stage(w, id, Stage::InWorld);
                        // Out of portal space standing, whatever motion it went in with.
                        if bot.gait != walk::Gait::Still {
                            walk::stand(w, id, p);
                        }
                    }
                }
            }
            Stage::InWorld => {
                let Some(p) = player else { continue };
                if teleporting(w, p) {
                    // Died, or sent somewhere: it comes out the other side as a client would,
                    // and a hunter walks back to its ground.
                    set_stage(w, id, Stage::Teleporting { since: now });
                    let mut unlooted = Vec::new();
                    if let Some(b) = w.ai_players.bots.get_mut(&id) {
                        b.trips += 1;
                        b.walk = None;
                        b.running = false;
                        b.flee.from = None;
                        if let Some(h) = b.hunt.as_mut() {
                            h.arrived = false;
                            h.target = None;
                            unlooted = std::mem::take(&mut h.loot);
                        }
                    }
                    open_corpses(w, &unlooted);
                } else if !bot.placed {
                    // Only a login that left it somewhere it cannot stand comes here.
                    send_to_town(w, id, p, bot.town);
                    if let Some(b) = w.ai_players.bots.get_mut(&id) {
                        b.trips += 1;
                    }
                    set_stage(w, id, Stage::Teleporting { since: now });
                }
            }
            Stage::LoggingOut => {}
        }
    }
}

/// The server is shutting down: each AI Player is saved and taken out of the world at once, not
/// logged out as a player is (one lying dead wakes at its lifestone first), and its session ends.
pub fn shut_down(w: &mut World) {
    let bots: Vec<SessionId> = w.ai_players.bots.values().map(|b| b.session).collect();
    for session in bots {
        let player = w
            .sessions
            .player(session)
            .filter(|p| w.objects.get(*p).is_some());
        if let Some(p) = player {
            wake_at_lifestone(w, p);
            if let Some(d) = w.objects.get_mut(p).and_then(|o| o.player.as_mut()) {
                d.player.forced_log_off_requested = true;
            }
            crate::world_objects::player::force_logoff(w, p);
            w.sessions.remove(session);
            crate::world_objects::player::release_logged_off_player(w, p);
        } else {
            w.sessions.remove(session);
        }
    }
    w.ai_players.bots.clear();
}

/// A dead character `p` stands at its lifestone with three quarters of its vitals, as its death
/// would have ended.
fn wake_at_lifestone(w: &mut World, p: ObjectGuid) {
    let Some(o) = w.objects.get(p) else { return };
    if !crate::world_objects::monster_combat::is_dead(o) {
        return;
    }
    let to = o.sanctuary().or_else(|| o.instantiation());
    for vital in [o.health(), o.stamina(), o.mana()] {
        let max = vital.max_value(
            &mut crate::world_objects::entity::creature_attribute::StatCtx::in_world(w, p),
        );
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let at = (f64::from(max) * 0.75).round() as u32;
        crate::dispatch::update_vital::update_vital_uint(w, p, vital, at);
    }
    if let (Some(to), Some(o)) = (to, w.objects.get_mut(p)) {
        o.set_location(Some(to));
    }
}

/// Sends AI Player `id` (character `p`) to its lifestone when it has lain dead too long, as its
/// death would have: the death was cut short.
fn revive_if_stuck(w: &mut World, id: u32, p: ObjectGuid, now: f64) {
    let dead = w
        .objects
        .get(p)
        .is_some_and(crate::world_objects::monster_combat::is_dead);
    let Some(b) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    if !dead {
        b.dead_since = None;
        return;
    }
    let since = *b.dead_since.get_or_insert(now);
    if now - since < DEAD_AT_MOST {
        return;
    }
    b.dead_since = Some(now);
    log::warn!("AI Players: {id:#x} lay dead {DEAD_AT_MOST} s; sent to its lifestone");
    if let Some(o) = w.objects.get_mut(p) {
        o.wo.world_object.is_busy = false;
    }
    crate::world_objects::player_death::thread_safe_teleport_on_death(w, p);
}

/// Takes character `p` out of the store, with all it holds, where its login stopped part way (it
/// is in the store but not online); else the next login finds it already in the world.
fn drop_half_entered(w: &mut World, p: ObjectGuid) {
    let half = w
        .objects
        .get(p)
        .is_some_and(|o| o.current_landblock.is_none())
        && player_manager::get_online_player(w, p.full()).is_none();
    if half {
        crate::world_objects::world_object::drop_unreferenced(w, p);
    }
}

/// AI Player `id` (character `p`) is in the world: where it was to arrive, or, placed elsewhere
/// all the same, it is sent to another spot.
fn arrived(w: &mut World, id: u32, p: ObjectGuid) {
    let Some(meant) = w.ai_players.arrivals.remove(&id) else {
        return;
    };
    let at = w.objects.get(p).and_then(|o| o.location());
    let there = at.as_ref().is_some_and(|l| {
        let g = walk::global(l);
        !l.indoors() && dereth_primitives::num::math::hypotf(g[0] - meant[0], g[1] - meant[1]) < 1.0
    });
    if !there {
        log::warn!("AI Players: {id:#x} was not placed where it was to arrive; sent elsewhere");
        if let Some(b) = w.ai_players.bots.get_mut(&id) {
            b.placed = false;
        }
        return;
    }
    let place = journal::place_of(w, p);
    journal::note(w, id, journal::Event::LoggedIn { place });
}

fn set_stage(w: &mut World, id: u32, stage: Stage) {
    let now = now(w);
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        if stage == Stage::InWorld {
            b.appeared = now;
        }
        b.stage = stage;
    }
}

fn teleporting(w: &World, p: ObjectGuid) -> bool {
    w.objects
        .get(p)
        .is_some_and(|o| o.wo.world_object.teleporting)
}

/// What `GameActionLoginComplete` does for a client that has left portal space.
pub(crate) fn login_complete(w: &mut World, p: ObjectGuid) {
    player_location::on_teleport_complete(w, p);
    let first = w
        .objects
        .get(p)
        .is_some_and(|o| !o.first_enter_world_done());
    if first {
        if let Some(o) = w.objects.get_mut(p) {
            o.set_first_enter_world_done(true);
        }
        player_networking::send_property_updates_and_overrides(w, p);
    }
}

/// Each AI Player in the world does what it is doing: walks on, or, idle long enough, sets off
/// somewhere in town or sits down for a while.
fn live(w: &mut World, now: f64) {
    let real = real_players_online(w);
    let anchors = anchors(w, &real);
    let ids: Vec<u32> = w
        .ai_players
        .bots
        .iter()
        .filter(|(_, b)| b.stage == Stage::InWorld && b.placed)
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        let Some(p) = w
            .ai_players
            .bots
            .get(&id)
            .and_then(|b| w.sessions.player(b.session))
        else {
            continue;
        };
        if w.objects.get(p).is_none() || teleporting(w, p) || advocates::asleep(w, p) {
            continue;
        }
        walk::settle(w, id, p, now);
        stock(w, id, p);
        // In a dungeon with no one to follow there: it stops playing where it stands, as a
        // player does, rather than be sent home.
        let following = w
            .ai_players
            .bots
            .get(&id)
            .is_some_and(|b| b.fellow.is_some());
        if !following && in_dungeon(w, p) {
            log_out(w, id);
            continue;
        }
        if w.ai_players.bots.get(&id).is_some_and(|b| b.advocate) && advocates::leash(w, id, p) {
            continue;
        }
        // A monster far above it coming for it: it runs.
        if flee::live(w, id, p, now) {
            continue;
        }
        if trade::live(w, id, p, now) {
            continue;
        }
        let holding = w
            .ai_players
            .bots
            .get(&id)
            .is_some_and(|b| b.hold_until > now);
        if holding {
            walk::halt_here(w, id, p);
            continue;
        }
        if w.ai_players.bots.get(&id).is_some_and(|b| b.advocate) {
            advocates::greet(w, id, p, &real);
            advocates::live(w, id, p, now);
            continue;
        }
        schedule::shift(w, id, p, now, &anchors);
        let (fellow, hunter) = w
            .ai_players
            .bots
            .get(&id)
            .map_or((false, false), |b| (b.fellow.is_some(), b.hunt.is_some()));
        // An escort's time up or its player gone: home; else its heals and buffs are ordered.
        if fellow && escort::tend(w, id, p, now) {
            continue;
        }
        // Asked for buffs or a heal, a fellow or hunter sees to it first (a town AI Player's day
        // does).
        if (fellow || hunter) && buff::tend(w, id, p, now) {
            continue;
        }
        // Buffing itself, or due to: a fighter between fights takes the time.
        if (fellow || hunter) && selfbuff::tend(w, id, p, now) {
            continue;
        }
        if (fellow || hunter) && free_to_buff(w, id, p, now) && selfbuff::due(w, id, p, now) {
            selfbuff::start(w, id, p, now);
            continue;
        }
        if fellow {
            fellows::live(w, id, p, now);
        } else if hunter {
            hunt::live(w, id, p, now, &anchors);
        } else {
            town_life(w, id, p, now);
        }
    }
}

/// A town AI Player's day ([`schedule`]), after any buffing it was asked for.
fn town_life(w: &mut World, id: u32, p: ObjectGuid, now: f64) {
    // Listening to a real player, it buffs no one.
    if !schedule::listening(w, id, now) && buff::live(w, id, p, now) {
        return;
    }
    schedule::live(w, id, p, now);
}

/// The magic schools, and how sure of a cast an AI Player must be to learn a level's spells.
const SCHOOLS: [MagicSchool; 5] = [
    MagicSchool::CreatureEnchantment,
    MagicSchool::ItemEnchantment,
    MagicSchool::LifeMagic,
    MagicSchool::WarMagic,
    MagicSchool::VoidMagic,
];
const RELIABLE: f64 = 0.9;

/// Every AI Player in the world, ready.
fn bots_in_world(w: &World) -> Vec<ObjectGuid> {
    w.ai_players
        .bots
        .values()
        .filter(|b| b.stage == Stage::InWorld)
        .filter_map(|b| w.sessions.player(b.session))
        .filter(|p| w.objects.get(*p).is_some())
        .collect()
}

/// The highest spell level an AI Player of `skill` casts reliably: one whose hardest spells it
/// casts at least nine times in ten.
#[must_use]
pub fn reliable_level(skill: u32) -> u32 {
    use crate::entity::spell_formula::{min_power, MAX_SPELL_LEVEL};
    (1..=MAX_SPELL_LEVEL)
        .rev()
        .find(|&level| {
            let hardest = if level < MAX_SPELL_LEVEL {
                min_power(level + 1) - 1
            } else {
                min_power(level) + 50
            };
            let skill = i32::try_from(skill).unwrap_or(i32::MAX);
            let hardest = i32::try_from(hardest).unwrap_or(i32::MAX);
            skill >= hardest - 50
                && crate::world_objects::skill_check::get_magic_skill_chance(skill, hardest)
                    >= RELIABLE
        })
        .unwrap_or(0)
}

/// An AI Player knows every spell of the schools it trains, up to the level it casts reliably.
fn learn_spells(w: &mut World, p: ObjectGuid) {
    for school in SCHOOLS {
        let Some(skill) = w
            .objects
            .get_mut(p)
            .and_then(|o| o.get_creature_skill_school(school))
        else {
            continue;
        };
        let trained = w.objects.get(p).is_some_and(|o| {
            matches!(
                skill.advancement_class(o),
                SkillAdvancementClass::Trained | SkillAdvancementClass::Specialized
            )
        });
        if !trained {
            continue;
        }
        let top = reliable_level(skill.current(w, p));
        for level in 1..=top {
            crate::world_objects::player_spells::learn_spells_in_bulk(w, p, school, level, false);
        }
    }
}

/// An AI Player never runs short of mana.
pub(crate) fn resupply(w: &mut World, p: ObjectGuid) {
    let Some(o) = w.objects.get(p) else { return };
    if crate::world_objects::monster_combat::is_dead(o) {
        return;
    }
    let mana = o.mana();
    crate::world_objects::creature_vitals::update_vital_delta(w, p, mana, 1_000_000);
    // Nor of arrows: some always ready.
    ready_ammo(w, p);
    if let Some(ammo) = crate::world_objects::creature_equipment::get_equipped_ammo(w, p) {
        if let Some(a) = w.objects.get_mut(ammo) {
            let max = i32::from(a.max_stack_size().unwrap_or(1));
            if a.stack_size().unwrap_or(0) < max {
                a.set_stack_size(Some(max));
            }
        }
    }
}

/// An AI Player with a bow, crossbow or atlatl has what it shoots ready: from its pack, else a
/// fresh stack of the plainest kind.
pub fn ready_ammo(w: &mut World, p: ObjectGuid) {
    use crate::world_objects::creature_equipment as eq;
    use empyrean_entity::enums::{EquipMask, PropertyInt, WeenieType};
    let Some(weapon) = eq::get_equipped_missile_weapon(w, p) else {
        return;
    };
    if eq::get_equipped_ammo(w, p).is_some() {
        return;
    }
    let Some(shoots) = w
        .objects
        .get(weapon)
        .and_then(|o| o.get_property(PropertyInt::AmmoType))
    else {
        return;
    };
    let packed = carried(w, p).into_iter().find(|g| {
        w.objects.get(*g).is_some_and(|o| {
            o.biota.weenie_type == WeenieType::Ammunition
                && o.get_property(PropertyInt::AmmoType) == Some(shoots)
        })
    });
    let item = packed.or_else(|| {
        let class = ammo_class(w, shoots)?;
        let mut o =
            crate::factories::world_object_factory::create_new_world_object_by_wcid_in_world(
                w, class,
            )?;
        let max = i32::from(o.max_stack_size().unwrap_or(1));
        o.set_stack_size(Some(max));
        let g = o.guid;
        w.objects.insert(o).ok()?;
        if crate::world_objects::player_inventory::try_create_in_inventory_with_networking(w, p, g)
            .is_none()
        {
            w.objects.remove(g);
            return None;
        }
        Some(g)
    });
    if let Some(item) = item {
        crate::world_objects::player_inventory::handle_action_get_and_wield_item(
            w,
            p,
            item.full(),
            EquipMask::MissileAmmo,
        );
    }
}

/// The plainest ammunition of `ammo_type` (the cheapest the world has), looked up once.
fn ammo_class(w: &mut World, ammo_type: i32) -> Option<u32> {
    use empyrean_entity::enums::{PropertyInt, WeenieType};
    if let Some(known) = w.ai_players.ammo.get(&ammo_type) {
        return *known;
    }
    // Read past the weenie cache, which a whole read fills with every weenie.
    let mut best: Option<(i32, u32)> = None;
    w.content.for_each_weenie(&mut |g| {
        let ints = &g.weenie_properties_int;
        if g.r#type != WeenieType::Ammunition.0.cast_signed()
            || !ints
                .iter()
                .any(|i| i.r#type == PropertyInt::AmmoType.0 && i.value == ammo_type)
        {
            return;
        }
        let value = ints
            .iter()
            .find(|i| i.r#type == PropertyInt::Value.0)
            .map_or(i32::MAX, |i| i.value);
        best = Some(best.map_or((value, g.class_id), |b| b.min((value, g.class_id))));
    });
    let found = best.map(|(_, class)| class);
    w.ai_players.ammo.insert(ammo_type, found);
    found
}

/// The cheapest ammunition of each type in `content`, which is read whole.
#[must_use]
pub fn plainest_ammo(content: &dyn empyrean_content::WorldDatabase) -> BTreeMap<i32, u32> {
    use empyrean_entity::enums::{PropertyInt, WeenieType};
    let mut plainest: BTreeMap<i32, (i32, u32)> = BTreeMap::new();
    // Read past the weenie cache, which a whole read fills with every weenie.
    content.for_each_weenie(&mut |g| {
        if g.r#type != WeenieType::Ammunition.0.cast_signed() {
            return;
        }
        let int = |p: PropertyInt| {
            let mut all = g.weenie_properties_int.iter();
            all.find(|i| i.r#type == p.0).map(|i| i.value)
        };
        let Some(ammo_type) = int(PropertyInt::AmmoType) else {
            return;
        };
        let this = (int(PropertyInt::Value).unwrap_or(i32::MAX), g.class_id);
        let best = plainest.entry(ammo_type).or_insert(this);
        *best = this.min(*best);
    });
    plainest
        .into_iter()
        .map(|(k, (_, class))| (k, class))
        .collect()
}

/// Has `plainest`, read ahead of its first use, answer for the world's ammunition.
pub fn know_ammo(w: &mut World, plainest: &BTreeMap<i32, u32>) {
    for (ammo_type, class) in plainest {
        w.ai_players.ammo.insert(*ammo_type, Some(*class));
    }
}

/// Sends AI Player `id` through a portal to where it would arrive: a spot in town `town`, its
/// hunting ground, or its post.
fn send_to_town(w: &mut World, id: u32, p: ObjectGuid, town: usize) {
    if let Some(b) = w.ai_players.bots.get_mut(&id) {
        b.placed = true;
    }
    let kind = arrival_of(w, id, town);
    let Some(pos) = arrival::choose(w, id, kind) else {
        log::warn!(
            "AI Players: no spot outdoors in {}",
            towns::get(w, town).name
        );
        return;
    };
    if matches!(kind, arrival::Arrival::Advocate(_)) {
        let g = walk::global(&pos);
        if let Some(b) = w.ai_players.bots.get_mut(&id) {
            b.errand_at = Some([g[0], g[1]]);
        }
    }
    player_location::teleport(w, p, &pos, false);
    let place = journal::place(w, &pos);
    journal::note(w, id, journal::Event::Arrived { place });
}

/// What AI Player `id`, of town `town`, arrives as.
fn arrival_of(w: &World, id: u32, town: usize) -> arrival::Arrival {
    let bot = w.ai_players.bots.get(&id);
    if bot.is_some_and(|b| b.advocate) {
        arrival::Arrival::Advocate(town)
    } else if let Some(h) = bot.and_then(|b| b.hunt.as_ref()) {
        arrival::Arrival::Ground(h.ground)
    } else {
        arrival::Arrival::Town(town)
    }
}

/// `pos` as map coordinates: north, then east.
#[must_use]
pub fn map_coords(pos: &Position) -> (f64, f64) {
    let raw = pos.landblock_id().raw();
    let p = pos.pos();
    let at =
        |block: u32, v: f32| (f64::from(block) * 192.0 + f64::from(v)) / METRES_PER_UNIT - 101.95;
    (at((raw >> 16) & 0xFF, p.y), at(raw >> 24, p.x))
}

fn distance_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() * METRES_PER_UNIT
}

/// Where each real player counts from: where they stand, or where they last stood outdoors.
fn anchors(w: &mut World, real: &[ObjectGuid]) -> Vec<(f64, f64)> {
    let mut out = w.ai_players.extra_anchors.clone();
    for &g in real {
        let Some(pos) = w.objects.get(g).and_then(|o| o.location()) else {
            continue;
        };
        if pos.indoors() {
            if let Some(at) = w.ai_players.last_outdoor.get(&g.full()) {
                out.push(*at);
            }
        } else {
            let at = map_coords(&pos);
            w.ai_players.last_outdoor.insert(g.full(), at);
            out.push(at);
        }
    }
    out
}

/// The director: log AI Players out where no real player is near, and in at once where a town
/// near a real player, or the land round one, is short of them.
fn direct(w: &mut World, now: f64) {
    let shutting = w.server_manager.shutdown_in_progress;
    if !shutting {
        advocates::keep(w, now);
    }
    if !enabled(w) || shutting {
        // Off: every ordinary AI Player leaves; Advocates stay until shutdown.
        let leaving: Vec<u32> = w
            .ai_players
            .bots
            .iter()
            .filter(|(_, b)| b.stage != Stage::LoggingOut && (shutting || !b.advocate))
            .map(|(id, _)| *id)
            .collect();
        for id in leaving {
            log_out(w, id);
        }
        return;
    }

    for p in bots_in_world(w) {
        resupply(w, p);
    }
    w.ai_players.buffed.retain(|_, until| *until > now);

    let real = real_players_online(w);
    let anchors = anchors(w, &real);

    // Out: every AI Player but the Advocates once no real player has been online for a while.
    let empty_for = if real.is_empty() && w.ai_players.extra_anchors.is_empty() {
        now - *w.ai_players.empty_since.get_or_insert(now)
    } else {
        w.ai_players.empty_since = None;
        0.0
    };
    if !w.ai_players.pinned && empty_for >= f64::from(settings().leave_when_empty_seconds) {
        let leaving: Vec<u32> = w
            .ai_players
            .bots
            .iter()
            .filter(|(_, b)| b.stage != Stage::LoggingOut && !b.advocate)
            .map(|(id, _)| *id)
            .collect();
        for id in leaving {
            log_out(w, id);
        }
    }

    // Out: AI Players whose town has had no real player near for a while.
    let ids: Vec<u32> = w.ai_players.bots.keys().copied().collect();
    let all = towns::all(w);
    for id in ids {
        let Some(bot) = w.ai_players.bots.get(&id).cloned() else {
            continue;
        };
        if bot.stage == Stage::LoggingOut || bot.fellow.is_some() || bot.advocate {
            continue;
        }
        let at = bot.hunt.as_ref().map_or_else(
            || (all[bot.town].ns, all[bot.town].ew),
            |h| hunt::map_centre(h.ground),
        );
        let kept = anchors.iter().any(|a| distance_m(*a, at) <= KEEP_RADIUS);
        if w.ai_players.pinned || kept {
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.alone_since = None;
            }
        } else {
            let since = bot.alone_since.unwrap_or(now);
            if let Some(b) = w.ai_players.bots.get_mut(&id) {
                b.alone_since = Some(since);
            }
            if now - since >= f64::from(settings().leave_after_seconds) {
                log_out(w, id);
            }
        }
    }

    // Advocates don't count toward the cap.
    let active = |w: &World| {
        w.ai_players
            .bots
            .values()
            .filter(|b| b.stage != Stage::LoggingOut && !b.advocate)
            .count()
    };
    // Out: one at a time while there are more than the cap, the one farthest from real players
    // first.
    let cap = cap(w);
    if active(w) > cap && now >= w.ai_players.next_fade {
        w.ai_players.next_fade = now + LOGIN_EVERY;
        let farthest = w
            .ai_players
            .bots
            .iter()
            .filter(|(_, b)| b.stage != Stage::LoggingOut && b.fellow.is_none() && !b.advocate)
            .map(|(id, b)| {
                let t = &all[b.town];
                let d = anchors
                    .iter()
                    .map(|a| distance_m(*a, (t.ns, t.ew)))
                    .fold(f64::INFINITY, f64::min);
                (*id, d)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id);
        if let Some(id) = farthest {
            log_out(w, id);
        }
    }
    // In: every town near a real player, and the land round each, filled at once to the cap.
    if now < w.ai_players.next_login {
        return;
    }
    for _ in 0..FILL_AT_ONCE {
        if active(w) >= cap {
            break;
        }
        match log_in_one(w, now, &anchors) {
            Some(true) => {}
            Some(false) => {
                w.ai_players.next_login = now + LOGIN_EVERY;
                break;
            }
            None => break,
        }
    }
}

/// Logs in one AI Player where one is wanted most: in the town near a real player shortest of
/// them, or hunting near the real player with the fewest hunters round them. Answers `None`
/// where none is wanted, else whether to go on (a town login that failed is tried again later).
fn log_in_one(w: &mut World, now: f64, anchors: &[(f64, f64)]) -> Option<bool> {
    let near = |t: &towns::Town, r: f64| anchors.iter().any(|a| distance_m(*a, (t.ns, t.ew)) <= r);
    let mut short: Vec<(usize, usize)> = towns::of(w)
        .into_iter()
        .filter(|(_, t)| near(t, SPAWN_RADIUS))
        .map(|(i, t)| {
            let have = w
                .ai_players
                .bots
                .values()
                .filter(|b| {
                    b.town == i && b.stage != Stage::LoggingOut && b.fellow.is_none() && !b.advocate
                })
                .count();
            (i, t.size.capacity().saturating_sub(have))
        })
        .filter(|(_, short)| *short > 0)
        .collect();
    short.sort_by_key(|s| std::cmp::Reverse(s.1));
    // The real player with the fewest hunters within 5 km of them.
    let hunters: Vec<(f64, f64)> = w
        .ai_players
        .bots
        .values()
        .filter(|b| b.stage != Stage::LoggingOut)
        .filter_map(|b| b.hunt.as_ref().map(|h| hunt::map_centre(h.ground)))
        .collect();
    w.ai_players.barren.retain(|_, until| *until > now);
    let barren = &w.ai_players.barren;
    let wild = anchors
        .iter()
        .filter(|a| !barren.contains_key(&barren_key(**a)))
        .map(|a| {
            let have = hunters
                .iter()
                .filter(|h| distance_m(*a, **h) <= SPAWN_RADIUS)
                .count();
            (*a, hunt::PER_PLAYER.saturating_sub(have))
        })
        .max_by_key(|(_, short)| *short)
        .filter(|(_, short)| *short > 0);
    let town_short = short.first().map_or(0, |s| s.1);
    match wild {
        Some((at, wild_short)) if wild_short >= town_short => {
            let ground = hunt::pick_ground(w, at, SPAWN_RADIUS, anchors, 150.0);
            let failed = match ground.map(|g| log_in_hunter(w, g, now)) {
                Some(Err(e)) => {
                    log::warn!("AI Players: no hunter login: {e}");
                    *w.ai_players.failures.entry(e).or_default() += 1;
                    true
                }
                None => {
                    log::debug!("AI Players: no hunting ground near {at:?}");
                    *w.ai_players
                        .failures
                        .entry("no hunting ground".into())
                        .or_default() += 1;
                    true
                }
                Some(Ok(())) => false,
            };
            // Pass this player over for a while, so the others are served.
            if failed {
                w.ai_players.barren.insert(barren_key(at), now + BARREN_FOR);
            }
            Some(true)
        }
        _ => {
            let &(town, _) = short.first()?;
            if let Err(e) = log_in(w, town, now) {
                log::warn!("AI Players: no login for {}: {e}", towns::get(w, town).name);
                *w.ai_players.failures.entry(e).or_default() += 1;
                return Some(false);
            }
            Some(true)
        }
    }
}

/// Seconds a real player no hunter could be placed near is passed over.
const BARREN_FOR: f64 = 120.0;

/// A real player's spot as a key: tenths of a map unit (24 m).
fn barren_key(at: (f64, f64)) -> (i32, i32) {
    #[allow(clippy::cast_possible_truncation)]
    let k = |v: f64| (v * 10.0).round() as i32;
    (k(at.0), k(at.1))
}

/// AI Player `killer` killed `what` (its name and level), which left `corpse`: a hunter loots
/// it; a fellow leaves it to its fellowship; anyone may loot one no hunter will.
pub fn killed(w: &mut World, killer: ObjectGuid, corpse: ObjectGuid, what: (String, i32)) {
    if !w.ai_players.bots.contains_key(&killer.full()) {
        return;
    }
    journal::killed(w, killer.full(), what.0, what.1);
    let Some(b) = w.ai_players.bots.get_mut(&killer.full()) else {
        return;
    };
    match &b.fellow {
        Some(f) if f.in_fellowship => return,
        // Following someone outside a fellowship: theirs as much as anyone's.
        Some(_) => {
            open_corpses(w, &[corpse]);
            return;
        }
        None => {}
    }
    if let Some(h) = b.hunt.as_mut() {
        h.loot.push(corpse);
    } else {
        open_corpses(w, &[corpse]);
    }
}

/// The most AI Players one real player may have with them.
#[must_use]
pub fn max_companions(w: &World) -> usize {
    let n = w
        .ai_players
        .max_companions_override
        .unwrap_or_else(|| settings().max_companions);
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The highest level an Advocate raises a player to when asked, held to the server's top level;
/// 0 when it raises none.
#[must_use]
pub fn max_grant_level(w: &World) -> u32 {
    w.ai_players
        .max_grant_level_override
        .unwrap_or_else(|| settings().advocate_max_grant_level)
        .min(crate::world_objects::player_xp::get_max_level(w))
}

/// The highest spell level an Advocate buffs a player with when asked; 0 when it buffs none.
#[must_use]
pub fn max_buff_level(w: &World) -> u32 {
    w.ai_players
        .max_buff_level_override
        .unwrap_or_else(|| settings().advocate_max_buff_level)
        .min(7)
}

/// AI Players with real player `player`: following them, or in their fellowship; not `but`.
#[must_use]
pub fn companions(w: &World, player: ObjectGuid, but: ObjectGuid) -> usize {
    let theirs = crate::world_objects::player_fellowship::fellowship(w, player);
    w.ai_players
        .bots
        .iter()
        .filter(|(id, b)| **id != but.full() && b.stage != Stage::LoggingOut)
        .filter(|(id, b)| {
            b.fellow.as_ref().is_some_and(|f| f.follow == player)
                || theirs.is_some_and(|fs| {
                    crate::world_objects::player_fellowship::fellowship(w, ObjectGuid::new(**id))
                        == Some(fs)
                })
        })
        .count()
}

/// Whether AI Player `bot` is more than 10 levels above a real player it accompanies (its player
/// or a real fellow): its kills then drop no treasure and give its fellowship no experience.
#[must_use]
pub fn over_levelled(w: &World, bot: ObjectGuid) -> bool {
    let Some(f) = w
        .ai_players
        .bots
        .get(&bot.full())
        .and_then(|b| b.fellow.as_ref())
    else {
        return false;
    };
    let level = |g: ObjectGuid| w.objects.get(g).and_then(|o| o.level());
    let Some(mine) = level(bot) else {
        return false;
    };
    let mut theirs = vec![f.follow];
    if let Some(fs) = crate::world_objects::player_fellowship::fellowship(w, bot) {
        theirs.extend(crate::entity::fellowship::get_fellowship_members_read_only(
            w, &fs,
        ));
    }
    theirs
        .into_iter()
        .filter(|g| *g != bot && !is_ai_player(w, g.full()))
        .filter_map(level)
        .any(|l| mine > l + 10)
}

/// Corpses an AI Player will not loot now: anyone may.
fn open_corpses(w: &mut World, corpses: &[ObjectGuid]) {
    for &c in corpses {
        crate::world_objects::corpse::open_to_all(w, c);
    }
}

/// Logs AI Player `id` out, as a player who asks to.
pub fn log_out(w: &mut World, id: u32) {
    let Some(bot) = w.ai_players.bots.get_mut(&id) else {
        return;
    };
    bot.stage = Stage::LoggingOut;
    bot.walk = None;
    bot.buffing = None;
    let unlooted = bot
        .hunt
        .as_mut()
        .map(|h| std::mem::take(&mut h.loot))
        .unwrap_or_default();
    let session = bot.session;
    open_corpses(w, &unlooted);
    if w.sessions.player(session).is_some() {
        sessions::log_off_player(w, session, true);
    } else {
        w.sessions.remove(session);
        w.ai_players.bots.remove(&id);
    }
}

/// The level range town `town` wants: its level to 20 above it, within the world's.
fn levels_for(w: &mut World, town: usize) -> (u32, u32) {
    let max = crate::world_objects::player_xp::get_max_level(w);
    let low = levels::town_level(w, town).clamp(1, max);
    (low, (low + 20).min(max))
}

/// Logs in an AI Player for town `town` now, near a real player or not (load runs).
///
/// # Errors
/// Why none could be.
pub fn log_in_at(w: &mut World, town: usize) -> Result<(), String> {
    if w.ai_players.account_id.is_none() && !ensure_account(w) {
        return Err("no account".into());
    }
    let now = now(w);
    log_in(w, town, now)
}

/// Logs in AI Players' character `id` for town `town` now (tests).
///
/// # Errors
/// Why it could not be.
pub fn log_in_character(w: &mut World, town: usize, id: u32) -> Result<(), String> {
    let now = now(w);
    enter(w, town, None, id, now, false).map(|_| ())
}

/// Logs in a hunter for ground `ground` now, near a real player or not (load runs and tests).
///
/// # Errors
/// Why none could be.
pub fn log_in_hunter_at(w: &mut World, ground: u16) -> Result<(), String> {
    if w.ai_players.account_id.is_none() && !ensure_account(w) {
        return Err("no account".into());
    }
    let now = now(w);
    log_in_hunter(w, ground, now)
}

/// Logs in an AI Player for town `town`: one of the pool of its level when there is one, a new
/// one otherwise.
fn log_in(w: &mut World, town: usize, now: f64) -> Result<(), String> {
    let (low, high) = levels_for(w, town);
    log_in_as(w, town, None, (low, high), now).map(|_| ())
}

/// Logs in a hunter for ground `ground`, at the town nearest it.
fn log_in_hunter(w: &mut World, ground: u16, now: f64) -> Result<(), String> {
    let level = hunt::level_for(w, ground).ok_or("no monsters there")?;
    let max = crate::world_objects::player_xp::get_max_level(w);
    let town = hunt::nearest_town(w, hunt::map_centre(ground));
    log_in_as(
        w,
        town,
        Some(ground),
        (level.saturating_sub(2).max(1), (level + 2).min(max)),
        now,
    )
    .map(|_| ())
}

/// Logs in an AI Player of a level from `low` to `high` at town `town`, hunting `ground` if given.
fn log_in_as(
    w: &mut World,
    town: usize,
    ground: Option<u16>,
    (low, high): (u32, u32),
    now: f64,
) -> Result<u32, String> {
    let account_id = w.ai_players.account_id.ok_or("no account")?;
    let pool: Vec<u32> = w
        .player_manager
        .offline_players
        .values()
        .filter(|p| {
            p.account
                .as_ref()
                .is_some_and(|a| a.account_id == account_id)
        })
        // An Advocate's character plays only that.
        .filter(|p| !advocates::named(&p.name().unwrap_or_default()))
        .filter(|p| {
            p.level()
                .and_then(|l| u32::try_from(l).ok())
                .is_some_and(|l| (low..=high).contains(&l))
        })
        // A hunter is one that can fight.
        .filter(|p| ground.is_none() || hunt::fights(&p.biota))
        .map(|p| p.guid.full())
        .filter(|id| !w.ai_players.bots.contains_key(id))
        .collect();
    let id = if pool.is_empty() {
        let mut made = build(w, low, high)?;
        // A new hunter that turns out a pure mage stays in the pool for town; another is made.
        for _ in 0..4 {
            let fights = w
                .player_manager
                .offline_players
                .get(&made)
                .is_some_and(|p| hunt::fights(&p.biota));
            if ground.is_none() || fights {
                break;
            }
            made = build(w, low, high)?;
        }
        made
    } else {
        let i = w.ai_players.below(pool.len());
        pool[i]
    };
    enter(w, town, ground, id, now, false)
}

/// Character `id` of the AI Players' account enters the world for town `town` (or hunting
/// `ground`, or as its Advocate), at a spot chosen for it there. Never one whose name another
/// account's character holds.
fn enter(
    w: &mut World,
    town: usize,
    ground: Option<u16>,
    id: u32,
    now: f64,
    advocate: bool,
) -> Result<u32, String> {
    let account_id = w.ai_players.account_id.ok_or("no account")?;
    let name = w
        .player_manager
        .offline_players
        .get(&id)
        .and_then(crate::entity::offline_player::OfflinePlayer::name)
        .unwrap_or_default();
    if clashes(w, id, &name) {
        log::warn!(
            "AI Players: {name} is not logged in: another account has a character of that name"
        );
        return Err("a real player holds the name".into());
    }
    let character = w
        .shard
        .base_database()
        .get_character_stub_by_guid(id)
        .ok_or("the character has no record")?;
    let kind = if advocate {
        arrival::Arrival::Advocate(town)
    } else if let Some(g) = ground {
        arrival::Arrival::Ground(g)
    } else {
        arrival::Arrival::Town(town)
    };
    let pos = arrival::choose(w, id, kind).ok_or("no spot to arrive at")?;
    arrival::set_location(w, id, &pos);
    let at = walk::global(&pos);
    let at = [at[0], at[1]];

    w.ai_players.next_stub = w.ai_players.next_stub.wrapping_add(1);
    let session = SessionId {
        client_id: u16::MAX - (w.ai_players.next_stub % 4096),
        generation: u32::from(w.ai_players.next_stub) + 1,
    };
    let mut data = SessionData {
        account_id,
        account: Some(ACCOUNT.to_owned()),
        access_level: AccessLevel::Player,
        characters: vec![character.clone()],
        ..SessionData::default()
    };
    data.init_session_for_world_login();
    w.sessions.insert(session, data);
    sessions::set_state(w, session, SessionState::WorldConnected);
    w.ai_players.bots.insert(
        id,
        Bot {
            session,
            stage: Stage::Entering { since: now },
            town,
            alone_since: None,
            placed: true,
            appeared: now,
            walk: None,
            stamp: 0,
            idle_until: now + 3.0,
            sitting: false,
            hunt: ground.map(hunt::Hunt::new),
            buffing: None,
            next_buff_look: now + 10.0,
            errand: None,
            errand_at: advocate.then_some(at),
            fellow: None,
            flee: flee::Flee::default(),
            running: false,
            step_at: 0.0,
            gait: walk::Gait::Still,
            stepped_at: 0.0,
            hold_until: 0.0,
            stocked: false,
            dead_since: None,
            indoor: None,
            selfbuff: None,
            next_selfbuff: 0.0,
            advocate,
            stowed: Vec::new(),
            journal: journal::Journal::default(),
            trade: None,
            bought: Vec::new(),
            lines: std::collections::VecDeque::new(),
            day: None,
            shift_at: 0.0,
            doors: Vec::new(),
            shut: None,
            trips: 0,
        },
    );
    w.ai_players.arrivals.insert(id, at);
    world_manager::player_enter_world(w, session, character);
    Ok(id)
}

/// Whether a character other than `id`, on another account, is named `name` (ignoring case and
/// the marker).
fn clashes(w: &World, id: u32, name: &str) -> bool {
    let bare = player_manager::bare_name(name);
    let other = |g: u32, n: &str| {
        g != id && !is_ai_player(w, g) && player_manager::bare_name(n).eq_ignore_ascii_case(bare)
    };
    w.player_manager
        .offline_players
        .values()
        .any(|p| other(p.guid.full(), &p.name().unwrap_or_default()))
        || player_manager::get_all_online(w).into_iter().any(|g| {
            other(
                g.full(),
                &crate::world_objects::player::player_name(w, g).unwrap_or_default(),
            )
        })
}

/// Logs in town `town`'s Advocate, `name`: its own character, made the first time.
pub(crate) fn log_in_advocate(
    w: &mut World,
    town: usize,
    name: &str,
    now: f64,
) -> Result<(), String> {
    let account_id = w.ai_players.account_id.ok_or("no account")?;
    let found = w
        .player_manager
        .offline_players
        .values()
        .find(|p| {
            p.account
                .as_ref()
                .is_some_and(|a| a.account_id == account_id)
                && p.name().is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .map(|p| p.guid.full());
    let id = match found {
        Some(id) => id,
        None => {
            let (level, _) = advocates::levels(w);
            build_named(w, name, level)?
        }
    };
    // Still in the world, or still on its way out: next pass.
    if w.ai_players.bots.contains_key(&id) || w.player_manager.online_players.contains_key(&id) {
        return Ok(());
    }
    enter(w, town, None, id, now, true).map(|_| ())
}

/// Makes the character `name` at `level`, with a look drawn from the name library.
fn build_named(w: &mut World, name: &str, level: u32) -> Result<u32, String> {
    let builder = *BUILDER.get().ok_or("no builder is set")?;
    let n = names::all()[w.ai_players.below(names::all().len())];
    let request = BotRequest {
        name: name.to_owned(),
        heritage: n.heritage,
        gender: n.gender,
        level,
        seed: w.ai_players.next_random(),
    };
    builder(w, ACCOUNT, &request)
}

/// Makes a new AI Player of a level from `low` to `high`, with a free name.
fn build(w: &mut World, low: u32, high: u32) -> Result<u32, String> {
    let builder = *BUILDER.get().ok_or("no builder is set")?;
    let all = names::all();
    for _ in 0..50 {
        let n = all[w.ai_players.below(all.len())];
        // Taken by anyone, ignoring case and the marker.
        let taken = player_manager::find_by_name(w, n.name).0.is_some()
            || clashes(w, 0, n.name)
            || !w.shard.base_database().is_character_name_available(n.name);
        if taken {
            continue;
        }
        let span = usize::try_from(high - low + 1).unwrap_or(1);
        let level = low + u32::try_from(w.ai_players.below(span)).unwrap_or(0);
        let request = BotRequest {
            name: n.name.to_owned(),
            heritage: n.heritage,
            gender: n.gender,
            level,
            seed: w.ai_players.next_random(),
        };
        return builder(w, ACCOUNT, &request);
    }
    Err("no free name".into())
}

/// One line per AI Player: name, level, town and stage.
#[must_use]
pub fn describe(w: &World) -> Vec<String> {
    w.ai_players
        .bots
        .iter()
        .map(|(id, b)| {
            let o = w.player_manager.offline_players.get(id);
            let name = w
                .sessions
                .player(b.session)
                .and_then(|p| name_of(w, p))
                .or_else(|| o.and_then(|o| o.name()))
                .unwrap_or_else(|| format!("{id:#x}"));
            let stage = match b.stage {
                Stage::Entering { .. } => "logging in",
                Stage::Teleporting { .. } => "in portal space",
                Stage::InWorld => "in the world",
                Stage::LoggingOut => "logging out",
            };
            let fellow = b.fellow.as_ref().map(|f| {
                let whom = name_of(w, f.follow).unwrap_or_else(|| format!("{}", f.follow));
                format!(
                    "following {whom}{}, {} attacks, {} kills",
                    if f.fight.target.is_some() {
                        ", fighting"
                    } else {
                        ""
                    },
                    f.fight.attacks,
                    f.fight.kills
                )
            });
            let fellow = fellow.or_else(|| {
                b.advocate
                    .then(|| format!("Advocate of {}", towns::get(w, b.town).name))
            });
            let place = fellow.unwrap_or_else(|| {
                b.hunt.as_ref().map_or_else(
                    || {
                        let buffing = b.buffing.as_ref().map_or(String::new(), |x| {
                            format!(", buffing ({} cast, {} to go)", x.cast, x.left.len())
                        });
                        format!("{}{buffing}", towns::get(w, b.town).name)
                    },
                    |h| {
                        let (ns, ew) = hunt::map_centre(h.ground);
                        let fighting = format!(
                            "{}, {} attacks, {} kills, {} dropped{}",
                            if h.target.is_some() { ", fighting" } else { "" },
                            h.attacks,
                            h.kills,
                            h.dropped,
                            if h.why.is_empty() {
                                String::new()
                            } else {
                                format!(" (last {})", h.why)
                            }
                        );
                        format!(
                            "hunting at {:.1}{} {:.1}{}{fighting}",
                            ns.abs(),
                            if ns < 0.0 { 'S' } else { 'N' },
                            ew.abs(),
                            if ew < 0.0 { 'W' } else { 'E' }
                        )
                    },
                )
            });
            format!("{MARKER}{name}: {place}, {stage}")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn past_the_fade_each_real_player_takes_one_ai_player_away() {
        assert_eq!(cap_of(300, 300, 0), 300);
        assert_eq!(cap_of(300, 300, 300), 300);
        assert_eq!(cap_of(300, 300, 301), 299);
        assert_eq!(cap_of(300, 300, 450), 150);
        assert_eq!(cap_of(300, 300, 900), 0);
    }

    #[test]
    fn a_spell_level_is_learned_when_its_hardest_spells_succeed_nine_times_in_ten() {
        assert_eq!(reliable_level(0), 0);
        assert_eq!(reliable_level(70), 0);
        assert_eq!(reliable_level(90), 1);
        assert_eq!(reliable_level(300), 5);
        assert_eq!(reliable_level(440), 7);
        assert_eq!(reliable_level(500), 8);
    }

    /// The server moves an AI Player itself only as it enters the world (placed where it
    /// arrives, or sent on from where it cannot stand) and as a death ends at its lifestone; every
    /// other trip is a portal it uses or a recall it casts, through the game's own paths.
    #[test]
    fn no_ai_player_is_moved_by_the_server_but_at_login_and_death() {
        // (pattern, file, uses allowed)
        let allowed = [
            ("player_location::teleport(", "mod.rs", 1),
            ("thread_safe_teleport", "mod.rs", 1),
            (".set_location(", "mod.rs", 1),
            ("arrival::set_location(", "mod.rs", 1),
            ("set_position(", "arrival.rs", 1),
            ("placed = false", "mod.rs", 1),
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ai_players");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("the AI Players' sources") {
            let path = entry.expect("an entry").path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let file = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = std::fs::read_to_string(&path).expect("a source");
            // Only the code, not this test.
            let code = text.split("#[cfg(test)]").next().unwrap_or_default();
            for (pattern, _, _) in allowed {
                let n = code.matches(pattern).count();
                if n > 0 {
                    found.push((pattern, file.clone(), n));
                }
            }
        }
        for (pattern, file, n) in &found {
            let ok = allowed
                .iter()
                .any(|(p, f, most)| p == pattern && f == file && n <= most);
            assert!(ok, "{n} use(s) of `{pattern}` in {file}");
        }
    }
}
