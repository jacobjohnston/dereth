//! A battle's faux players: Player objects as AI Players are, on an account that exists only in
//! memory. They come in, fight and go without the databases hearing of them.

use std::sync::{Arc, OnceLock};

use dereth_primitives::num::math as m;
use dereth_protocol::movement::{
    AutonomousPosition, MoveTimestamps, MoveToStatePack, MovementAutonomousPosition,
    MovementMoveToState, RawMotionState,
};
use dereth_protocol::Message;
use empyrean_common::dotnet::datetime::DotNetDateTime;
use empyrean_common::dotnet::DotNetDict;
use empyrean_entity::enums::{
    AccessLevel, AttackHeight, CombatMode, PositionType, PropertyInt, WeenieError,
};
use empyrean_entity::{Biota, ObjectGuid, Position};
use empyrean_net::{ClientMessage, SessionId, SessionState};
use empyrean_store::adapter::BiotaConverter;
use empyrean_store::entity::possessed_biotas::PossessedBiotas;
use empyrean_store::models::auth::Account;
use empyrean_store::models::shard::Character;

use super::spells::{self, Chance, Known, Rotation, Use};
use super::{Draw, Member, Side};
use crate::ai_players::{self, walk};

use crate::entity::i_player::IPlayer;
use crate::entity::offline_player::OfflinePlayer;
use crate::managers::player_manager::OrdinalIgnoreCase;
use crate::managers::{guid_manager, player_manager, world_manager};
use crate::network::managers::inbound_message_manager;
use crate::sessions::{self, SessionData};
use crate::world_objects::entity::creature_attribute::StatCtx;
use crate::world_objects::{
    creature_combat, creature_equipment, creature_vitals, player_combat, player_magic,
    player_melee, player_missile,
};
use crate::World;

/// The account every faux player is on. No database has it.
pub const ACCOUNT_ID: u32 = u32::MAX;
const ACCOUNT: &str = "stagedbattle";

/// The faux players' account, if `id` is its.
#[must_use]
pub fn account(id: u32) -> Option<Account> {
    (id == ACCOUNT_ID).then(|| Account {
        account_id: ACCOUNT_ID,
        account_name: ACCOUNT.to_owned(),
        // No new account: 1999.
        create_time: DotNetDateTime::new(1999, 11, 1),
        ..Account::default()
    })
}

/// A faux player to make copies of: a character with its gear, owned by nobody.
#[derive(Debug, Clone)]
pub struct Template {
    pub player: Biota,
    pub items: Vec<Biota>,
    pub record: Character,
    pub heritage: u32,
    pub gender: u32,
}

/// What a template is made as.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Order {
    pub kind: String,
    pub level: u32,
    /// Which of the kind's outfits, and the battle's seed.
    pub outfit: u32,
    pub seed: u64,
}

/// How templates are made. The command crate makes them, with the playtest characters' builds
/// and gear, saving nothing.
#[derive(Debug, Clone, Copy)]
pub struct Maker {
    /// The kinds of player this world has.
    pub kinds: fn(&World) -> Vec<String>,
    /// Begins whatever slow reading the first needs, off the world thread. Whether it is done.
    pub ready: fn(&mut World) -> bool,
    pub make: fn(&mut World, &Order) -> Result<Template, String>,
}

static MAKER: OnceLock<Maker> = OnceLock::new();

/// Sets how templates are made (once, at startup).
pub fn set_maker(maker: Maker) {
    let _ = MAKER.set(maker);
}

/// How templates are made, once set.
#[must_use]
pub fn maker() -> Option<Maker> {
    MAKER.get().copied()
}

/// How a faux player fights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Magic,
    Missile,
    Melee,
}

/// A faux player's state.
#[derive(Debug, Clone)]
pub struct Fighter {
    pub session: SessionId,
    stamp: u32,
    ready: bool,
    style: Style,
    arsenal: Arc<Vec<Known>>,
    rotation: Rotation,
    draw: Draw,
    next_look: f64,
    next_attack: f64,
    next_supply: f64,
    target: Option<ObjectGuid>,
    target_until: f64,
    running: bool,
    stepped: f64,
}

/// What a faux player did in its turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Did {
    Nothing,
    Cast(Known),
    Struck,
}

/// Seconds between a faux player's looks at the fight, and between its strides.
const LOOK: f64 = 0.25;
const STRIDE: f64 = 0.5;
/// Seconds between top-ups of its mana, stamina and arrows.
const SUPPLY: f64 = 4.0;
/// Meters it fights from: a mage, an archer, and a blade's length.
const MAGE_REACH: f32 = 24.0;
const ARCHER_REACH: f32 = 28.0;
const BLADE_REACH: f32 = 1.2;
/// How many of the nearest monsters it picks its target from.
const NEAREST: usize = 6;
/// Meters within which it heals and buffs a friend.
const FRIENDS: f32 = 30.0;

/// Further than this from where it was sent, in meters, a faux player was put somewhere else.
const ASTRAY: f32 = 20.0;

/// Brings a copy of `t` into the world at `at` as `name`.
///
/// # Errors
/// When it could not be placed.
pub fn enter(
    w: &mut World,
    t: &Template,
    name: &str,
    at: &Position,
    draw: Draw,
) -> Result<(ObjectGuid, Fighter), String> {
    let guid = guid_manager::new_player_guid(w);
    let id = guid.full();
    let (mut player, mut items, mut record) = (t.player.clone(), t.items.clone(), t.record.clone());
    empyrean_store::character_file::renumber(
        &mut player,
        &mut items,
        &mut record,
        (id, ACCOUNT_ID, name),
        || guid_manager::new_dynamic_guid(w).full(),
    );
    player.set_position(PositionType::Location, at);
    w.shard.keep_out(id);
    for i in &items {
        w.shard.keep_out(i.id);
    }
    let made: Vec<ObjectGuid> = items.iter().map(|i| ObjectGuid::new(i.id)).collect();
    // As it is stored: what it wields apart from what it carries.
    let (wielded, carried): (Vec<Biota>, Vec<Biota>) = items.into_iter().partition(|b| {
        b.get_property(PropertyInt::CurrentWieldedLocation)
            .is_some()
    });
    let stored = |all: &[Biota]| {
        all.iter()
            .map(|b| BiotaConverter::convert_from_entity_biota(b, false))
            .collect()
    };
    let possessed = PossessedBiotas::new(stored(&carried), stored(&wielded));

    w.player_manager.offline_players.insert(
        id,
        OfflinePlayer {
            biota: player.clone(),
            guid,
            account: account(ACCOUNT_ID),
            last_requested_database_save: DotNetDateTime::MIN_VALUE,
            changes_detected: false,
            allegiance: None,
            allegiance_node: None,
        },
    );
    w.player_manager
        .player_accounts
        .get_or_insert_with(ACCOUNT_ID, DotNetDict::new)
        .insert(id, IPlayer::Offline(guid));

    w.staged_battles.stubs = w.staged_battles.stubs.wrapping_add(1);
    let stub = w.staged_battles.stubs;
    let session = SessionId {
        // Below the AI Players' stubs, above any client's.
        #[allow(clippy::cast_possible_truncation)]
        client_id: u16::MAX - 4096 - (stub % 4096) as u16,
        generation: stub,
    };
    let mut data = SessionData {
        account_id: ACCOUNT_ID,
        account: Some(ACCOUNT.to_owned()),
        access_level: AccessLevel::Player,
        characters: vec![record.clone()],
        ..SessionData::default()
    };
    data.init_session_for_world_login();
    w.sessions.insert(session, data);
    sessions::set_state(w, session, SessionState::WorldConnected);
    w.staged_battles.members.insert(
        guid,
        Member {
            side: Side::Fighters,
            session: Some(session),
        },
    );
    world_manager::do_player_enter_world(w, session, record, player, possessed);

    // One with no room where it was sent is put somewhere else in the world, as any player is.
    let placed = w.objects.get(guid).is_some_and(|o| {
        o.current_landblock.is_some()
            && o.phys.is_some()
            && o.location().is_some_and(|l| l.distance_to(at) < ASTRAY)
    });
    if !placed {
        leave(w, guid, session);
        // What never came into the world is free again too.
        for g in made {
            if w.shard.is_kept_out(g.full()) {
                guid_manager::recycle_dynamic_guid(w, g);
            }
        }
        return Err(format!("{name} could not be placed"));
    }
    let fighter = Fighter {
        session,
        stamp: 0,
        ready: false,
        style: Style::Melee,
        arsenal: Arc::default(),
        rotation: Rotation::default(),
        draw,
        next_look: 0.0,
        next_attack: 0.0,
        next_supply: 0.0,
        target: None,
        target_until: 0.0,
        running: false,
        stepped: 0.0,
    };
    Ok((guid, fighter))
}

/// Takes faux player `p` out of the world at once, with all it holds, saving nothing.
pub fn leave(w: &mut World, p: ObjectGuid, session: SessionId) {
    let id = p.full();
    if let Some(landblock) = w.objects.get(p).and_then(|o| o.current_landblock) {
        crate::entity::landblock::remove_world_object(w, landblock, p, false, false, true);
    }
    let pm = &mut w.player_manager;
    pm.online_players.remove(&id);
    let offline = pm.offline_players.remove(&id);
    if let Some(on) = pm.player_accounts.get_mut(&ACCOUNT_ID) {
        on.remove(&id);
    }
    let name = w
        .objects
        .get(p)
        .and_then(|o| o.get_property(empyrean_entity::enums::PropertyString::Name))
        .or_else(|| offline.and_then(|o| o.name()))
        .map(OrdinalIgnoreCase);
    if let Some(name) = name {
        // Unless someone else has come by the name since.
        let its = |x: &IPlayer| matches!(x, IPlayer::Online(g) | IPlayer::Offline(g) if *g == p);
        if w.player_manager.player_names.get(&name).is_some_and(its) {
            w.player_manager.player_names.remove(&name);
        }
    }
    w.sessions.remove(session);
    w.staged_battles.members.remove(&p);
    if w.objects.get(p).is_none() {
        return;
    }
    let held = crate::world_objects::player_database::player_get_all_possessions(w, p);
    for g in held.into_iter().chain([p]) {
        if let Some(h) = crate::physics::phys_ext::physics_obj(w, g) {
            crate::physics::phys_ext::destroy_object(w, h);
        }
        w.objects.remove(g);
        if g != p {
            guid_manager::recycle_dynamic_guid(w, g);
        }
    }
}

/// A name for a faux player of `heritage` and `gender` that no character has.
pub fn name(w: &World, heritage: u32, gender: u32, draw: &mut Draw) -> String {
    let names = ai_players::names::all();
    let fits: Vec<&str> = names
        .iter()
        .filter(|n| n.gender == gender && (n.heritage == heritage || heritage > 3))
        .map(|n| n.name)
        .collect();
    let free = |n: &str| player_manager::find_by_name(w, n).0.is_none();
    let from = draw.below(fits.len());
    if let Some(n) = (0..fits.len())
        .map(|i| fits[(from + i) % fits.len()])
        .find(|n| free(n))
    {
        return n.to_owned();
    }
    // More of them than there are names: two together.
    loop {
        let (a, b) = (draw.below(names.len()), draw.below(names.len()));
        let n = format!("{} {}", names[a].name, names[b].name);
        if free(&n) && dereth_rules::chargen::name_length_ok(&n) {
            return n;
        }
    }
}

fn dead(w: &World, g: ObjectGuid) -> bool {
    w.objects
        .get(g)
        .is_none_or(crate::world_objects::monster_combat::is_dead)
}

fn at(w: &World, g: ObjectGuid) -> Option<[f32; 3]> {
    Some(walk::global(&w.objects.get(g)?.location()?))
}

fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    m::hypotf(a[0] - b[0], a[1] - b[1])
}

/// Faux player `p`'s turn: in from portal space, then closing with a monster and fighting it.
/// `monsters` and `friends` are where each stands.
pub fn live(
    w: &mut World,
    f: &mut Fighter,
    p: ObjectGuid,
    now: f64,
    monsters: &[(ObjectGuid, [f32; 3])],
    friends: &[(ObjectGuid, [f32; 3])],
) -> Did {
    if !f.ready {
        arrive(w, f, p, now);
        return Did::Nothing;
    }
    if now < f.next_look || dead(w, p) {
        return Did::Nothing;
    }
    f.next_look = now + LOOK;
    let teleporting = |w: &World| {
        w.objects
            .get(p)
            .is_some_and(|o| o.wo.world_object.teleporting)
    };
    let Some(me) = at(w, p).filter(|_| !teleporting(w)) else {
        return Did::Nothing;
    };
    if now >= f.next_supply {
        f.next_supply = now + SUPPLY;
        ai_players::resupply(w, p);
        if let Some(stamina) = w.objects.get(p).map(|o| o.stamina()) {
            creature_vitals::update_vital_delta(w, p, stamina, 1_000_000);
        }
    }
    let Some((t, reach)) = target(w, f, me, now, monsters) else {
        stand(w, f, p);
        return Did::Nothing;
    };
    let far = match f.style {
        Style::Magic => MAGE_REACH,
        Style::Missile => ARCHER_REACH,
        Style::Melee => BLADE_REACH,
    };
    let gap = if f.style == Style::Melee {
        #[allow(clippy::cast_possible_truncation)]
        ai_players::body_distance(w, p, t).map_or(reach, |d| d as f32)
    } else {
        reach
    };
    if player_magic::is_busy(w, p) {
        return Did::Nothing;
    }
    if gap > far {
        if now - f.stepped >= STRIDE {
            stride(w, f, p, t, gap - far, now);
        }
        return Did::Nothing;
    }
    stand(w, f, p);
    let mode = match f.style {
        Style::Magic => CombatMode::Magic,
        Style::Missile => CombatMode::Missile,
        Style::Melee => CombatMode::Melee,
    };
    if creature_combat::combat_mode(w, p) != mode {
        player_combat::handle_action_change_combat_mode(w, p, mode, false, None);
        f.next_attack = now + 1.5;
        return Did::Nothing;
    }
    if now < f.next_attack {
        return Did::Nothing;
    }
    let height = u32::try_from(AttackHeight::Medium.0).unwrap_or(2);
    match f.style {
        Style::Melee => {
            f.next_attack = now + 2.0;
            face(w, f, p, t);
            player_melee::on_attack_done(w, p, WeenieError::None);
            player_melee::handle_action_targeted_melee_attack(w, p, t.full(), height, 0.75);
            Did::Struck
        }
        Style::Missile => {
            f.next_attack = now + 2.5;
            face(w, f, p, t);
            player_missile::handle_action_targeted_missile_attack(w, p, t.full(), height, 0.75);
            Did::Struck
        }
        Style::Magic => cast(w, f, p, (t, reach), me, friends, now),
    }
}

/// In from portal space at full strength, with its spells learned.
fn arrive(w: &mut World, f: &mut Fighter, p: ObjectGuid, now: f64) {
    if w.objects.get(p).is_none() {
        return;
    }
    ai_players::login_complete(w, p);
    f.ready = true;
    f.style = if creature_equipment::get_equipped_missile_weapon(w, p).is_some() {
        Style::Missile
    } else if creature_equipment::get_equipped_wand(w, p).is_some() {
        Style::Magic
    } else {
        Style::Melee
    };
    if f.style == Style::Magic {
        let pool = super::pool(w);
        f.arsenal = spells::arsenal(w, p, &pool);
        spells::learn(w, p, &f.arsenal);
    }
    let vitals = w
        .objects
        .get(p)
        .map(|o| [o.health(), o.stamina(), o.mana()]);
    for v in vitals.into_iter().flatten() {
        creature_vitals::update_vital_delta(w, p, v, 1_000_000);
    }
    // They do not all begin at once.
    f.next_look = now + 0.5 + f64::from(f.draw.unit()) * 2.0;
}

/// The monster it fights and how far off it is: one of the nearest, kept a while.
fn target(
    w: &World,
    f: &mut Fighter,
    me: [f32; 3],
    now: f64,
    monsters: &[(ObjectGuid, [f32; 3])],
) -> Option<(ObjectGuid, f32)> {
    let kept = f
        .target
        .filter(|&t| now < f.target_until && !dead(w, t))
        .and_then(|t| Some((t, apart(me, at(w, t)?))));
    if kept.is_some() {
        return kept;
    }
    let mut near: Vec<(ObjectGuid, f32)> =
        monsters.iter().map(|(g, a)| (*g, apart(me, *a))).collect();
    if near.is_empty() {
        f.target = None;
        return None;
    }
    let pick = if f.style == Style::Melee { 2 } else { NEAREST };
    let n = pick.min(near.len());
    near.select_nth_unstable_by(n - 1, |a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    near[..n].sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    let (t, reach) = near[f.draw.below(n)];
    f.target = Some(t);
    f.target_until = now + 6.0 + f64::from(f.draw.unit()) * 6.0;
    Some((t, reach))
}

/// Casts the next spell of its rotation.
fn cast(
    w: &mut World,
    f: &mut Fighter,
    p: ObjectGuid,
    (t, reach): (ObjectGuid, f32),
    me: [f32; 3],
    friends: &[(ObjectGuid, [f32; 3])],
    now: f64,
) -> Did {
    let near: Vec<ObjectGuid> = friends
        .iter()
        .filter(|(g, a)| *g != p && apart(me, *a) <= FRIENDS && !dead(w, *g))
        .map(|(g, _)| *g)
        .collect();
    let hurt = near.iter().copied().find(|&g| {
        let health = w.objects.get(g).map(|o| o.health());
        health.is_some_and(|h| h.percent(&mut StatCtx::in_world(w, g)) < 0.5)
    });
    let chance = Chance {
        reach,
        hurt: hurt.is_some(),
    };
    let arsenal = Arc::clone(&f.arsenal);
    let Some(k) = f.rotation.next(&arsenal, chance, &mut f.draw) else {
        f.next_attack = now + 5.0;
        return Did::Nothing;
    };
    let friend = |f: &mut Fighter| match near.len() {
        0 => None,
        n => Some(near[f.draw.below(n)]),
    };
    let on = match k.used {
        Use::Attack(_) | Use::Debuff | Use::BuffSelf => t,
        Use::Heal => hurt.unwrap_or(p),
        Use::BuffOther => friend(f).unwrap_or(p),
    };
    f.next_attack = now + 0.4 + f64::from(f.draw.unit()) * 0.6;
    if k.untargeted {
        player_magic::handle_action_magic_cast_un_targeted_spell(w, p, k.id);
    } else {
        if on != p {
            face(w, f, p, on);
        }
        player_magic::handle_action_cast_targeted_spell(w, p, on.full(), k.id, None);
    }
    // One refused leaves it free.
    if w.objects.get(p).is_some() && player_magic::is_busy(w, p) {
        Did::Cast(k)
    } else {
        Did::Nothing
    }
}

/// Sends `message` as its client would, through the server's own handler.
fn send<M: Message>(w: &mut World, f: &mut Fighter, message: &M) {
    f.stamp = f.stamp.wrapping_add(1);
    if let Some(message) = dereth_protocol::actions::pack_action(f.stamp, message)
        .ok()
        .and_then(ClientMessage::new)
    {
        inbound_message_manager::handle_client_message(w, message, f.session);
    }
}

fn motion(
    w: &mut World,
    f: &mut Fighter,
    at: &Position,
    timestamps: MoveTimestamps,
    raw_motion_state: RawMotionState,
) {
    let m = MovementMoveToState(MoveToStatePack {
        raw_motion_state,
        position: walk::wire(at),
        timestamps,
        contact: true,
        longjump_mode: false,
    });
    send(w, f, &m);
}

/// A stride at a run toward `t`, no farther than `left`.
fn stride(w: &mut World, f: &mut Fighter, p: ObjectGuid, t: ObjectGuid, left: f32, now: f64) {
    let (Some(here), Some(there)) = (at(w, p), at(w, t)) else {
        return;
    };
    let (dx, dy) = (there[0] - here[0], there[1] - here[1]);
    let all = m::hypotf(dx, dy).max(0.01);
    #[allow(clippy::cast_possible_truncation)]
    let step = (walk::run_speed(w, p) * STRIDE as f32)
        .min(left + 0.3)
        .min(all);
    let to = walk::ground_at(
        w,
        here[0] + dx / all * step,
        here[1] + dy / all * step,
        m::atan2f(dx, dy),
    );
    f.stepped = now;
    let stamps = walk::stamps_of(w, p);
    if f.running {
        let m = MovementAutonomousPosition(AutonomousPosition {
            position: walk::wire(&to),
            timestamps: stamps,
            contact: 1,
        });
        send(w, f, &m);
    } else {
        f.running = true;
        motion(w, f, &to, stamps, walk::running());
    }
}

/// Stops, if it was running.
fn stand(w: &mut World, f: &mut Fighter, p: ObjectGuid) {
    if !std::mem::take(&mut f.running) {
        return;
    }
    if let Some(at) = w.objects.get(p).and_then(|o| o.location()) {
        let stamps = walk::stamps_of(w, p);
        motion(w, f, &at, stamps, walk::standing());
    }
}

/// Turns where it stands to face `t`.
fn face(w: &mut World, f: &mut Fighter, p: ObjectGuid, t: ObjectGuid) {
    let Some((mut here, there)) = w.objects.get(p).and_then(|o| o.location()).zip(at(w, t)) else {
        return;
    };
    walk::face(&mut here, there);
    let stamps = walk::stamps_of(w, p);
    motion(w, f, &here, stamps, walk::standing());
}
