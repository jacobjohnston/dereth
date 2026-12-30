//! Trading with AI Players through the game's own secure-trade window. The server values every
//! item, decides whether a deal passes, and drives the AI Player's side through the handlers a
//! client's trade messages reach. Claude only talks and proposes. Not ACE.

use dereth_primitives::ObjectId;
use dereth_protocol::trade as proto;
use dereth_protocol::types::ContentProfile;
use empyrean_entity::enums::{
    CombatMode, EquipMask, ItemType, Skill, SkillAdvancementClass, WeenieError,
};
use empyrean_entity::ObjectGuid;

use super::journal::{self, Event};
use super::situation::Handles;
use super::walk;
use crate::world_objects::{container, creature_equipment, player_inventory, player_trade};
use crate::World;

/// Pyreal coins' class.
pub const PYREAL: u32 = 273;
/// Seconds a window stays open.
const LASTS: f64 = 180.0;
/// Metres its partner may stand off before it closes the window.
const REACH: f64 = 20.0;
/// The share of its allowance it keeps in coin, in percent.
const RESERVE_PERCENT: u64 = 20;
/// The share of its burden capacity goods may fill, in percent.
const BURDEN_PERCENT: i64 = 85;
/// Main-pack slots it keeps free.
const FREE_SLOTS: i32 = 5;
/// Seconds after a trade before its pack is filled again.
pub const RESTOCK_AFTER: f64 = 6.0 * 3600.0;
/// Things listed for sale.
const STOCK_SHOWN: usize = 15;

/// An open window, as the AI Player sees it.
#[derive(Debug, Clone, Default)]
pub struct Trade {
    pub partner: ObjectGuid,
    pub opened: f64,
    /// Each side's items as the server holds them, in the order they came in.
    pub theirs: Vec<ObjectGuid>,
    pub mine: Vec<ObjectGuid>,
    /// The server's last word on the deal.
    pub verdict: String,
    /// Something changed: looked at again next tick.
    pub dirty: bool,
    /// Claude set its side: no coin is offered on its own.
    pub offered: bool,
    /// Items it counts as upgrades, with their slots, as last judged.
    pub upgrades: Vec<(ObjectGuid, u32)>,
}

/// The percentages: what it asks for goods, and counts goods and upgrades for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates {
    pub sell: u64,
    pub buy: u64,
    pub upgrade: u64,
}

impl Rates {
    /// From `[ai_players]`; what it counts stays below 100 and below what it asks.
    #[must_use]
    pub fn of(sell: u32, buy: u32, upgrade: u32) -> Self {
        let sell = u64::from(sell).max(101);
        let most = 99;
        Self {
            sell,
            buy: u64::from(buy).min(most),
            upgrade: u64::from(upgrade).min(most),
        }
    }
}

pub(super) fn rates() -> Rates {
    let s = super::settings();
    Rates::of(
        s.trade_sell_percent,
        s.trade_buy_percent,
        s.trade_upgrade_percent,
    )
}

/// Whether AI Players trade at all.
#[must_use]
pub fn enabled(w: &World) -> bool {
    w.ai_players
        .trade_enabled_override
        .unwrap_or_else(|| super::settings().trade_enabled)
}

// ---------------------------------------------------------------- the numbers

/// What it pays for `worth` counted at `percent`.
#[must_use]
pub fn paid(worth: u64, percent: u64) -> u64 {
    worth * percent / 100
}

/// What it asks for `worth`: coin at face, goods at `sell` percent rounded up.
#[must_use]
pub fn charged(worth: u64, coin: bool, sell: u64) -> u64 {
    if coin {
        worth
    } else {
        (worth * sell).div_ceil(100)
    }
}

/// The coin an AI Player of `level` keeps back.
#[must_use]
pub fn reserve(level: u32) -> u64 {
    super::packs::allowance(level) * RESERVE_PERCENT / 100
}

// ---------------------------------------------------------------- items

fn class(w: &World, g: ObjectGuid) -> u32 {
    w.objects.get(g).map_or(0, |o| o.biota.weenie_class_id)
}

/// Whether `g` is pyreals or a trade note.
#[must_use]
pub fn is_coin(w: &World, g: ObjectGuid) -> bool {
    let c = class(w, g);
    c == PYREAL
        || w.content
            .get_cached_weenie(c)
            .and_then(|x| x.class_name.clone())
            .is_some_and(|n| n.starts_with("tradenote"))
}

/// What `g` is worth in pyreals: a pyreal stack its size, anything else its `Value` (already the
/// whole stack's).
#[must_use]
pub fn worth(w: &World, g: ObjectGuid) -> u64 {
    let Some(o) = w.objects.get(g) else { return 0 };
    if o.biota.weenie_class_id == PYREAL {
        return u64::try_from(o.stack_size().unwrap_or(1)).unwrap_or(0);
    }
    u64::try_from(o.value().unwrap_or(0)).unwrap_or(0)
}

fn burden(w: &World, g: ObjectGuid) -> i64 {
    w.objects
        .get(g)
        .map_or(0, |o| i64::from(o.encumbrance_val().unwrap_or(0)))
}

/// Whether `g` may go through a trade window: not attuned, no pet out, not a container with
/// contents. Bonded only keeps an item on death (Platinum Scarabs are), so it trades.
#[must_use]
pub fn changes_hands(w: &World, g: ObjectGuid) -> bool {
    let Some(o) = w.objects.get(g) else {
        return false;
    };
    let full = o.is_container() && !container::inventory_values(w, g).is_empty();
    !(o.is_pet_device() && o.pet().is_some())
        && !full
        && !crate::dispatch::is_attuned_or_contains_attuned::is_attuned_or_contains_attuned(w, g)
}

/// Whether a vendor would buy `g`: sellable, not retained, worth something.
#[must_use]
pub fn vendor_buys(w: &World, g: ObjectGuid) -> bool {
    w.objects
        .get(g)
        .is_some_and(|o| o.is_sellable() && !o.retained() && o.value().is_some_and(|v| v >= 1))
}

/// Whether `g` is a trade good the packs name (keys, scarabs, tapers): players' own currency,
/// counted though vendors refuse some.
#[must_use]
pub fn trade_good(w: &World, g: ObjectGuid) -> bool {
    let n = super::name_of(w, g).unwrap_or_default();
    super::packs::BUCKETS
        .iter()
        .any(|b| b.goods.iter().any(|(name, _, _)| *name == n))
}

fn name(w: &World, g: ObjectGuid) -> String {
    let n = super::name_of(w, g).unwrap_or_default();
    match w.objects.get(g).and_then(|o| o.stack_size()) {
        Some(s) if s > 1 => format!("{s} {n}"),
        _ => n,
    }
}

/// Coin AI Player `p` carries: pyreals, and notes' worth.
#[must_use]
pub fn coin_held(w: &World, p: ObjectGuid) -> (u64, u64) {
    let mut out = (0, 0);
    for g in super::carried(w, p) {
        if class(w, g) == PYREAL {
            out.0 += worth(w, g);
        } else if is_coin(w, g) {
            out.1 += worth(w, g);
        }
    }
    out
}

fn level(w: &World, p: ObjectGuid) -> u32 {
    w.objects
        .get(p)
        .and_then(crate::world_objects::world_object::WorldObject::level)
        .and_then(|l| u32::try_from(l).ok())
        .unwrap_or(1)
}

/// Whether AI Player `p` may sell `g`: in its pack, not worn, not a container, able to change
/// hands, worth something, not coin.
#[must_use]
pub fn for_sale(w: &World, p: ObjectGuid, g: ObjectGuid) -> bool {
    container::get_inventory_item(w, p, g).is_some()
        && w.objects.get(g).is_some_and(|o| !o.is_container())
        && !is_coin(w, g)
        && changes_hands(w, g)
        && worth(w, g) > 0
}

/// What AI Player `p` sells, the most valuable first.
#[must_use]
pub fn stock(w: &World, p: ObjectGuid) -> Vec<ObjectGuid> {
    let mut out: Vec<ObjectGuid> = super::carried(w, p)
        .into_iter()
        .filter(|g| for_sale(w, p, *g))
        .collect();
    out.sort_by_key(|g| (std::cmp::Reverse(worth(w, *g)), g.full()));
    out.truncate(STOCK_SHOWN);
    out
}

fn trains(w: &mut World, p: ObjectGuid, skill: Skill) -> bool {
    w.objects
        .get_mut(p)
        .and_then(|o| o.get_creature_skill(skill, false))
        .zip(w.objects.get(p))
        .is_some_and(|(s, o)| s.advancement_class(o) >= SkillAdvancementClass::Trained)
}

/// The slots `g` would fill as an upgrade for AI Player `p`: a weapon of a skill it trains, or
/// something it can wear, whose requirements it meets and that is worth more than what it wears
/// there; never a slot in `taken`.
fn upgrade(w: &mut World, p: ObjectGuid, g: ObjectGuid, taken: u32) -> Option<u32> {
    let o = w.objects.get(g)?;
    let kind = o.item_type();
    let slots = o.valid_locations()?.0;
    if slots == 0 || slots & taken != 0 {
        return None;
    }
    let value = worth(w, g);
    let weapon = ItemType(ItemType::MeleeWeapon.0 | ItemType::MissileWeapon.0);
    let worn = ItemType(ItemType::Armor.0 | ItemType::Clothing.0 | ItemType::Jewelry.0);
    if kind.0 & ItemType::Caster.0 != 0 {
        let any = [
            Skill::WarMagic,
            Skill::VoidMagic,
            Skill::LifeMagic,
            Skill::CreatureEnchantment,
        ]
        .into_iter()
        .any(|s| trains(w, p, s));
        if !any {
            return None;
        }
    } else if kind.0 & weapon.0 != 0 {
        let skill = o.weapon_skill();
        let skill = crate::world_objects::world_object::convert_to_mo_a_skill(w, p, skill);
        if !trains(w, p, skill) {
            return None;
        }
    } else if kind.0 & worn.0 == 0 {
        return None;
    }
    if player_inventory::check_wield_requirements(w, p, g) != WeenieError::None {
        return None;
    }
    let there: u64 = creature_equipment::equipped_objects_values(w, p)
        .into_iter()
        .filter(|e| {
            w.objects
                .get(*e)
                .and_then(|x| x.current_wielded_location())
                .is_some_and(|at| at.0 & slots != 0)
        })
        .map(|e| worth(w, e))
        .sum();
    (value > there).then_some(slots)
}

/// The slots `g` would fill as an upgrade for AI Player `id` now, past what it has bought.
pub fn upgrade_slots(w: &mut World, id: u32, g: ObjectGuid) -> Option<u32> {
    let taken = w
        .ai_players
        .bots
        .get(&id)
        .map_or(0, |b| b.bought.iter().fold(0, |m, s| m | s));
    upgrade(w, ObjectGuid::new(id), g, taken)
}

// ---------------------------------------------------------------- the deal

/// One item in the window: what it is worth, and what it counts for (theirs) or asks (its own).
#[derive(Debug, Clone)]
pub struct Line {
    pub item: ObjectGuid,
    pub name: String,
    pub worth: u64,
    pub value: u64,
    pub coin: bool,
}

/// The server's view of a deal.
#[derive(Debug, Clone, Default)]
pub struct Assessment {
    pub theirs: Vec<Line>,
    pub mine: Vec<Line>,
    pub received: u64,
    pub asked: u64,
    pub can_pay: bool,
    pub room: bool,
    pub passes: bool,
    pub verdict: String,
    pub upgrades: Vec<(ObjectGuid, u32)>,
}

/// `known` first, in its order, then what else `now` holds.
fn ordered(known: &[ObjectGuid], now: &[ObjectGuid]) -> Vec<ObjectGuid> {
    let mut out: Vec<ObjectGuid> = known.iter().copied().filter(|g| now.contains(g)).collect();
    let mut rest: Vec<ObjectGuid> = now.iter().copied().filter(|g| !out.contains(g)).collect();
    rest.sort_by_key(|g| g.full());
    out.extend(rest);
    out
}

/// What AI Player `id` makes of the window it shares with `partner`, as the server holds it now.
pub fn assess(w: &mut World, id: u32, partner: ObjectGuid) -> Assessment {
    let p = ObjectGuid::new(id);
    let rates = rates();
    let (known_theirs, known_mine, bought) = w
        .ai_players
        .bots
        .get(&id)
        .map(|b| {
            let t = b.trade.clone().unwrap_or_default();
            (t.theirs, t.mine, b.bought.clone())
        })
        .unwrap_or_default();
    let theirs_now: Vec<ObjectGuid> = player_trade::items_in_trade_window(w, partner)
        .iter()
        .copied()
        .collect();
    let mine_now: Vec<ObjectGuid> = player_trade::items_in_trade_window(w, p)
        .iter()
        .copied()
        .collect();
    let theirs = ordered(&known_theirs, &theirs_now);
    let mine = ordered(&known_mine, &mine_now);

    let mut a = Assessment::default();
    let mut taken = bought.iter().fold(0, |m, s| m | s);
    let mut worthless = Vec::new();
    for g in theirs {
        let coin = is_coin(w, g);
        let worth = worth(w, g);
        let value = if coin {
            worth
        } else if !changes_hands(w, g) || !(vendor_buys(w, g) || (trade_good(w, g) && worth > 0)) {
            worthless.push(name(w, g));
            0
        } else if let Some(slots) = upgrade(w, p, g, taken) {
            taken |= slots;
            a.upgrades.push((g, slots));
            paid(worth, rates.upgrade)
        } else {
            paid(worth, rates.buy)
        };
        a.received += value;
        a.theirs.push(Line {
            item: g,
            name: name(w, g),
            worth,
            value,
            coin,
        });
    }
    let mut not_for_sale = None;
    for g in mine {
        let coin = is_coin(w, g);
        let worth = worth(w, g);
        if !coin && !for_sale(w, p, g) {
            not_for_sale.get_or_insert_with(|| name(w, g));
        }
        let value = charged(worth, coin, rates.sell);
        a.asked += value;
        a.mine.push(Line {
            item: g,
            name: name(w, g),
            worth,
            value,
            coin,
        });
    }

    // Reserve: coin out never leaves it under a fifth of its allowance.
    let coin_out: u64 = a.mine.iter().filter(|l| l.coin).map(|l| l.worth).sum();
    let coin_in: u64 = a.theirs.iter().filter(|l| l.coin).map(|l| l.worth).sum();
    let (pyreals, notes) = coin_held(w, p);
    a.can_pay = coin_out == 0 || pyreals + notes + coin_in >= coin_out + reserve(level(w, p));
    // Room: goods in never past most of its burden or its last free slots.
    let goods_in = a.theirs.iter().filter(|l| !l.coin).count();
    a.room = goods_in == 0 || {
        let o = w.objects.get(p);
        let capacity = o.map_or(0, |o| {
            i64::from(player_inventory::get_encumbrance_capacity(w, o))
        });
        let now = o.map_or(0, |o| i64::from(o.encumbrance_val().unwrap_or(0)));
        let after = now - a.mine.iter().map(|l| burden(w, l.item)).sum::<i64>()
            + a.theirs.iter().map(|l| burden(w, l.item)).sum::<i64>();
        let free = container::get_free_inventory_slots(w, p, false);
        after * 100 <= capacity * BURDEN_PERCENT
            && i64::from(free) - i64::try_from(goods_in).unwrap_or(i64::MAX)
                >= i64::from(FREE_SLOTS)
    };

    let mut words = Vec::new();
    if a.theirs.is_empty() && a.mine.is_empty() {
        words.push("nothing in the window yet".to_owned());
    }
    if let Some(n) = &not_for_sale {
        words.push(format!("{n} is not mine to sell"));
    }
    for n in &worthless {
        words.push(format!("{n} counts for nothing to me"));
    }
    if !a.room {
        words.push("my pack is full".to_owned());
    }
    if !a.can_pay {
        words.push("I can't pay that much".to_owned());
    }
    if a.received < a.asked {
        words.push(format!("they are short by {}", a.asked - a.received));
    }
    a.passes = !(a.theirs.is_empty() && a.mine.is_empty())
        && not_for_sale.is_none()
        && a.room
        && a.can_pay
        && a.received >= a.asked;
    if words.is_empty() || (a.passes && words.iter().all(|w| w.ends_with("nothing to me"))) {
        words.insert(0, "fair".to_owned());
    }
    a.verdict = words.join("; ");
    a
}

// ---------------------------------------------------------------- its side, as a client

// A client's trade messages are queued to the next tick; its side must see what each step did
// (the stack it split, what is in the window), so it calls the handlers those messages reach.

fn send<M: dereth_protocol::Message>(w: &mut World, id: u32, m: &M) {
    walk::send(w, id, m);
}

fn add(w: &mut World, id: u32, g: ObjectGuid) {
    player_trade::handle_action_add_to_trade(w, ObjectGuid::new(id), g.full(), 0);
}

/// It accepts what is in the window now, which it weighed in this same step.
fn accept(w: &mut World, id: u32) {
    let p = ObjectGuid::new(id);
    let partner = player_trade::trade_partner(w, p);
    let list = |g: ObjectGuid| {
        let items = player_trade::items_in_trade_window(w, g);
        let profile = |item: &ObjectGuid| ContentProfile {
            iid: ObjectId(item.full()),
            container_properties: 0,
        };
        items.iter().map(profile).collect()
    };
    let seen = proto::Trade {
        self_list: list(p),
        partner_list: list(partner),
        partner: ObjectId(partner.full()),
        ..proto::Trade::default()
    };
    player_trade::handle_action_accept_trade(w, p, &seen);
}

fn close(w: &mut World, id: u32) {
    send(w, id, &dereth_protocol::trade::TradeCloseTradeNegotiations);
}

/// Both sides emptied, as `GameActionResetTrade` does.
fn reset(w: &mut World, id: u32) {
    let p = ObjectGuid::new(id);
    let partner = player_trade::trade_partner(w, p);
    player_trade::handle_action_reset_trade(w, p, p);
    if w.objects.get(partner).is_some_and(|o| o.is_player()) {
        player_trade::handle_action_reset_trade(w, partner, p);
    }
}

/// `n` split off stack `g` into AI Player `id`'s main pack, as a client splits one; the new stack.
fn split(w: &mut World, id: u32, g: ObjectGuid, n: i32) -> Option<ObjectGuid> {
    let p = ObjectGuid::new(id);
    let c = class(w, g);
    let before = container::get_inventory_items_of_wcid(w, p, c);
    player_inventory::handle_action_stackable_split_to_container(w, p, g.full(), p.full(), 0, n);
    container::get_inventory_items_of_wcid(w, p, c)
        .into_iter()
        .find(|x| !before.contains(x))
}

/// AI Player `id` puts in up to `amount` pyreals' worth of coin: largest notes first, then
/// pyreals. Answers what it put in.
fn offer_coin(w: &mut World, id: u32, amount: u64) -> u64 {
    let p = ObjectGuid::new(id);
    let window = player_trade::items_in_trade_window(w, p);
    // (face, stack, size) of each coin stack not in the window.
    let mut stacks: Vec<(u64, ObjectGuid, u64)> = super::carried(w, p)
        .into_iter()
        .filter(|g| is_coin(w, *g) && !window.contains(g))
        .filter_map(|g| {
            let o = w.objects.get(g)?;
            let size = u64::try_from(o.stack_size().unwrap_or(1)).ok()?.max(1);
            let face = if o.biota.weenie_class_id == PYREAL {
                1
            } else {
                worth(w, g) / size
            };
            (face > 0).then_some((face, g, size))
        })
        .collect();
    stacks.sort_by_key(|(face, g, size)| {
        (std::cmp::Reverse(*face), std::cmp::Reverse(*size), g.full())
    });
    let mut left = amount;
    let mut put = 0;
    for (face, g, size) in stacks {
        let n = (left / face).min(size);
        if n == 0 {
            continue;
        }
        let item = if n == size {
            Some(g)
        } else {
            split(w, id, g, i32::try_from(n).unwrap_or(i32::MAX))
        };
        let Some(item) = item else { continue };
        add(w, id, item);
        if player_trade::items_in_trade_window(w, p).contains(&item) {
            left -= face * n;
            put += face * n;
        }
    }
    put
}

// ---------------------------------------------------------------- hooks from the trade code

/// Why AI Player `id` can't trade now, if it can't.
fn busy(w: &World, id: u32, p: ObjectGuid) -> bool {
    let Some(b) = w.ai_players.bots.get(&id) else {
        return true;
    };
    let fighting = b.hunt.as_ref().is_some_and(|h| h.target.is_some())
        || b.fellow.as_ref().is_some_and(|f| f.fight.target.is_some());
    b.stage != super::Stage::InWorld
        || !b.placed
        || b.trade.is_some()
        || fighting
        || player_trade::is_trading(w, p)
        || w.objects
            .get(p)
            .is_none_or(crate::world_objects::monster_combat::is_dead)
}

/// `asker` opens a trade with `partner`: when that is an AI Player that can't take part, `asker`
/// is told so and this answers true.
pub fn turned_away(w: &mut World, asker: ObjectGuid, partner: u32) -> bool {
    if !super::is_ai_player(w, partner) {
        return false;
    }
    let p = ObjectGuid::new(partner);
    if !enabled(w) || super::advocates::is(w, p) || super::is_ai_player(w, asker.full()) {
        return super::turn_away(w, asker, partner, "trade");
    }
    if !busy(w, partner, p) {
        return false;
    }
    let name = super::name_of(w, p).unwrap_or_default();
    let session = crate::world_objects::world_object_networking::shims::player_session(w, asker);
    crate::network::chat_packet::send_server_message(
        w,
        session,
        &format!("{name} is busy and can't trade right now."),
        empyrean_entity::enums::ChatMessageType::Broadcast,
    );
    true
}

/// A window opened between `a` and `b`.
pub fn opened(w: &mut World, a: ObjectGuid, b: ObjectGuid) {
    let now = super::now(w);
    for (me, them) in [(a, b), (b, a)] {
        if let Some(bot) = w.ai_players.bots.get_mut(&me.full()) {
            bot.trade = Some(Trade {
                partner: them,
                opened: now,
                dirty: true,
                ..Trade::default()
            });
            bot.hold_until = 0.0;
        }
    }
}

/// `g`'s window closed.
pub fn closed(w: &mut World, g: ObjectGuid) {
    if let Some(b) = w.ai_players.bots.get_mut(&g.full()) {
        b.trade = None;
    }
}

/// Something in `g`'s window changed: its AI Player, or its partner's, looks again.
pub fn changed(w: &mut World, g: ObjectGuid) {
    let partner = player_trade::trade_partner(w, g);
    for x in [g, partner] {
        if let Some(t) = w
            .ai_players
            .bots
            .get_mut(&x.full())
            .and_then(|b| b.trade.as_mut())
        {
            t.dirty = true;
        }
    }
}

/// Both sides have accepted: the AI Player of the two that the deal fails, if one does. Checked
/// as the trade completes, so nothing changed since it accepted gets through.
pub fn refuses(w: &mut World, a: ObjectGuid, b: ObjectGuid) -> Option<ObjectGuid> {
    for (me, them) in [(a, b), (b, a)] {
        if !super::is_ai_player(w, me.full()) {
            continue;
        }
        let ours = w
            .ai_players
            .bots
            .get(&me.full())
            .and_then(|x| x.trade.as_ref())
            .is_some_and(|t| t.partner == them);
        if !ours {
            return Some(me);
        }
        let verdict = assess(w, me.full(), them);
        if let Some(t) = w
            .ai_players
            .bots
            .get_mut(&me.full())
            .and_then(|x| x.trade.as_mut())
        {
            t.upgrades.clone_from(&verdict.upgrades);
            t.verdict.clone_from(&verdict.verdict);
        }
        if !verdict.passes {
            return Some(me);
        }
    }
    None
}

/// What changed hands, in a few words: coin as pyreals, goods by name.
fn told(w: &World, items: &[ObjectGuid]) -> String {
    let coin: u64 = items
        .iter()
        .filter(|g| is_coin(w, **g))
        .map(|g| worth(w, *g))
        .sum();
    let mut parts: Vec<String> = items
        .iter()
        .filter(|g| !is_coin(w, **g))
        .map(|g| name(w, *g))
        .collect();
    if coin > 0 {
        parts.push(format!("{coin} pyreals"));
    }
    if parts.is_empty() {
        "nothing".to_owned()
    } else {
        parts.join(", ")
    }
}

/// A trade completed: `a` got `a_got` and `b` got `b_got`. The AI Player notes it, remembers it
/// for restocking, and wields an upgrade it bought.
pub fn traded(
    w: &mut World,
    a: ObjectGuid,
    b: ObjectGuid,
    a_got: &[ObjectGuid],
    b_got: &[ObjectGuid],
) {
    let now = super::now(w);
    for (me, them, got, gave) in [(a, b, a_got, b_got), (b, a, b_got, a_got)] {
        let id = me.full();
        if !w.ai_players.bots.contains_key(&id) {
            continue;
        }
        let event = Event::Traded {
            whom: journal::who(w, them),
            gave: told(w, gave),
            got: told(w, got),
        };
        journal::note(w, id, event);
        w.ai_players.traded_at.insert(id, now);
        let upgrades = w
            .ai_players
            .bots
            .get_mut(&id)
            .and_then(|x| x.trade.as_mut())
            .map(|t| std::mem::take(&mut t.upgrades))
            .unwrap_or_default();
        for (g, slots) in upgrades.into_iter().filter(|(g, _)| got.contains(g)) {
            if let Some(x) = w.ai_players.bots.get_mut(&id) {
                x.bought.push(slots);
            }
            let at = slot_for(w, me, g, slots);
            player_inventory::handle_action_get_and_wield_item(w, me, g.full(), EquipMask(at));
        }
    }
}

/// The slot to wield `g` in: jewelry one free side of its pair, anything else all it covers.
fn slot_for(w: &World, p: ObjectGuid, g: ObjectGuid, slots: u32) -> u32 {
    let jewel = w
        .objects
        .get(g)
        .is_some_and(|o| o.item_type().0 & ItemType::Jewelry.0 != 0);
    if !jewel || slots.count_ones() < 2 {
        return slots;
    }
    let used = creature_equipment::equipped_objects_values(w, p)
        .into_iter()
        .filter_map(|e| w.objects.get(e).and_then(|x| x.current_wielded_location()))
        .fold(0, |m, at| m | at.0);
    let free = slots & !used;
    let pick = if free == 0 { slots } else { free };
    1 << pick.trailing_zeros()
}

// ---------------------------------------------------------------- each tick

/// AI Player `id` trading: holds still facing its partner, closes the window when it has been
/// open too long, its partner went off or a fight started, and looks again at what changed.
/// Answers whether it is trading.
pub fn live(w: &mut World, id: u32, p: ObjectGuid, now: f64) -> bool {
    let Some(t) = w.ai_players.bots.get(&id).and_then(|b| b.trade.clone()) else {
        return false;
    };
    if !player_trade::is_trading(w, p) || player_trade::trade_partner(w, p) != t.partner {
        closed(w, p);
        return false;
    }
    if player_trade::trade_transfer_in_progress(w, p) {
        return true;
    }
    let apart = w
        .objects
        .get(p)
        .and_then(|o| o.location())
        .zip(w.objects.get(t.partner).and_then(|o| o.location()))
        .and_then(|(a, b)| super::chat::metres(&a, &b));
    let fighting = w.ai_players.bots.get(&id).is_some_and(|b| {
        b.hunt.as_ref().is_some_and(|h| h.target.is_some())
            || b.fellow.as_ref().is_some_and(|f| f.fight.target.is_some())
    }) || crate::world_objects::creature_combat::combat_mode(w, p)
        != CombatMode::NonCombat;
    if now - t.opened > LASTS || apart.is_none_or(|d| d > REACH) || fighting {
        close(w, id);
        closed(w, p);
        return false;
    }
    walk::halt_here(w, id, p);
    if t.dirty {
        if let Some(x) = w
            .ai_players
            .bots
            .get_mut(&id)
            .and_then(|b| b.trade.as_mut())
        {
            x.dirty = false;
        }
        walk::turn_to(w, id, p, t.partner);
        look_again(w, id, t.partner);
    }
    true
}

/// Its partner changed something: an offer of coin for goods it counts, when its own side holds
/// no goods and Claude has not set it; then it accepts when the deal passes and its partner has
/// accepted.
fn look_again(w: &mut World, id: u32, partner: ObjectGuid) {
    let p = ObjectGuid::new(id);
    let mut a = assess(w, id, partner);
    let offered = w
        .ai_players
        .bots
        .get(&id)
        .and_then(|b| b.trade.as_ref())
        .is_some_and(|t| t.offered);
    if !offered && a.mine.iter().all(|l| l.coin) && a.room {
        let goods: u64 = a.theirs.iter().filter(|l| !l.coin).map(|l| l.value).sum();
        let out: u64 = a.mine.iter().map(|l| l.worth).sum();
        let (pyreals, notes) = coin_held(w, p);
        let affordable = pyreals + notes >= goods + reserve(level(w, p));
        if goods > out && affordable {
            offer_coin(w, id, goods - out);
            a = assess(w, id, partner);
        }
    }
    if let Some(t) = w
        .ai_players
        .bots
        .get_mut(&id)
        .and_then(|b| b.trade.as_mut())
    {
        t.theirs = a.theirs.iter().map(|l| l.item).collect();
        t.mine = a.mine.iter().map(|l| l.item).collect();
        t.verdict.clone_from(&a.verdict);
        t.upgrades.clone_from(&a.upgrades);
    }
    if a.passes && player_trade::trade_accepted(w, partner) && !player_trade::trade_accepted(w, p) {
        accept(w, id);
    }
}

// ---------------------------------------------------------------- in conversation

/// Whether AI Player `id` has a window open with `speaker`.
#[must_use]
pub fn with(w: &World, id: u32, speaker: ObjectGuid) -> bool {
    w.ai_players
        .bots
        .get(&id)
        .and_then(|b| b.trade.as_ref())
        .is_some_and(|t| t.partner == speaker)
}

/// Whether a line speaks of trading.
#[must_use]
pub fn speaks_of_trade(said: &str) -> bool {
    let s = said.to_lowercase();
    [
        "buy",
        "sell",
        "trade",
        "price",
        "wares",
        "pyreal",
        "what do you have",
        "for sale",
    ]
    .iter()
    .any(|k| s.contains(k))
        || intent(said).is_some()
}

// ---------------------------------------------------------------- the Trade room

/// Seconds between one player's adverts that are looked at, and between any two.
const AD_EVERY_PLAYER: f64 = 120.0;
const AD_EVERY: f64 = 20.0;

/// Short names players use, and the goods they mean.
const ALIASES: &[(&str, &str)] = &[
    ("sik", "sturdy iron key"),
    ("siks", "sturdy iron key"),
    ("ssk", "sturdy steel key"),
    ("ssks", "sturdy steel key"),
    ("mfk", "mana forge key"),
    ("mfks", "mana forge key"),
    ("mmd", "trade note (250,000)"),
    ("mmds", "trade note (250,000)"),
    ("scarab", "scarab"),
    ("scarabs", "scarab"),
    ("taper", "taper"),
    ("tapers", "taper"),
    ("note", "trade note"),
    ("notes", "trade note"),
];

/// What an advert wants: (to buy, to sell), or `None` for a line with no trade in it.
#[must_use]
pub fn intent(text: &str) -> Option<(bool, bool)> {
    let words: Vec<String> = text
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    let line = format!(" {} ", words.join(" "));
    let has = |k: &str| line.contains(&format!(" {k} "));
    let both = has("wtt") || has("trade") || has("trading") || has("pc");
    let buy = both
        || [
            "wtb",
            "buy",
            "buying",
            "looking for",
            "lf",
            "anyone have",
            "anyone got",
        ]
        .iter()
        .any(|k| has(k));
    let sell = both
        || ["wts", "sell", "selling", "for sale"]
            .iter()
            .any(|k| has(k));
    (buy || sell).then_some((buy, sell))
}

/// The goods an advert names: its words of 4 letters or more, and the aliases it uses.
fn named(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut out = Vec::new();
    for word in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if let Some((_, full)) = ALIASES.iter().find(|(a, _)| *a == word) {
            out.push((*full).to_owned());
        } else if word.len() >= 4
            && ![
                "sell", "selling", "buying", "trade", "trading", "anyone", "looking", "have",
            ]
            .contains(&word)
        {
            out.push(word.trim_end_matches('s').to_owned());
        }
    }
    out
}

/// Everything AI Player `p` sells (not only what `stock` shows), trade notes too.
fn wares(w: &World, p: ObjectGuid) -> Vec<ObjectGuid> {
    super::carried(w, p)
        .into_iter()
        .filter(|g| for_sale(w, p, *g) || (is_coin(w, *g) && class(w, *g) != PYREAL))
        .collect()
}

fn item_name(w: &World, g: ObjectGuid) -> String {
    super::name_of(w, g).unwrap_or_default()
}

/// `p`'s wares an advert's `names` match, by name.
fn matches(w: &World, p: ObjectGuid, names: &[String]) -> Vec<ObjectGuid> {
    wares(w, p)
        .into_iter()
        .filter(|g| {
            let n = item_name(w, *g).to_lowercase();
            names.iter().any(|k| {
                if k.contains(' ') || k.contains('(') {
                    n.contains(k.as_str())
                } else {
                    n.split(|c: char| !c.is_ascii_alphanumeric())
                        .any(|x| x.trim_end_matches('s') == k)
                }
            })
        })
        .collect()
}

/// Metres between two characters by their map coordinates.
fn apart(w: &World, a: ObjectGuid, b: ObjectGuid) -> f64 {
    let at = |g: ObjectGuid| {
        w.objects
            .get(g)
            .and_then(|o| o.location())
            .map(|p| super::map_coords(&p))
    };
    match (at(a), at(b)) {
        (Some(x), Some(y)) => super::distance_m(x, y),
        _ => f64::MAX,
    }
}

fn stack(w: &World, g: ObjectGuid) -> u64 {
    u64::try_from(w.objects.get(g).and_then(|o| o.stack_size()).unwrap_or(1))
        .unwrap_or(1)
        .max(1)
}

/// Real player `speaker` advertised in the Trade room: at most one AI Player that has what they
/// want, or coin for what they sell, is asked whether it answers them by tell. Nothing is asked
/// for a line with no trade in it, too soon after the last, or that no AI Player fits.
pub fn advertised(w: &mut World, speaker: ObjectGuid, text: &str) {
    let on = empyrean_common::config_manager::ConfigManager::try_config()
        .is_none_or(|c| c.ai_chat.trade_channel);
    if !on || !enabled(w) || !super::chat::available(w) || super::is_ai_player(w, speaker.full()) {
        return;
    }
    let Some((buy, sell)) = intent(text) else {
        return;
    };
    let now = super::now(w);
    if w.ai_players.last_ad.is_some_and(|t| now - t < AD_EVERY)
        || w.ai_players
            .ads
            .get(&speaker.full())
            .is_some_and(|t| now - t < AD_EVERY_PLAYER)
    {
        return;
    }
    let candidates: Vec<u32> = w
        .ai_players
        .bots
        .iter()
        .filter(|(_, b)| !b.advocate && b.fellow.is_none())
        .map(|(id, _)| *id)
        .filter(|id| {
            !busy(w, *id, ObjectGuid::new(*id)) && !super::advocates::is(w, ObjectGuid::new(*id))
        })
        .collect();
    let names = named(text);
    let rates = rates();
    let mut pick: Option<(u32, String)> = None;
    if buy {
        // The best match of its wares, the nearest on ties.
        let best = candidates
            .iter()
            .map(|id| (*id, matches(w, ObjectGuid::new(*id), &names)))
            .filter(|(_, m)| !m.is_empty())
            .min_by(|(a, ma), (b, mb)| {
                mb.len().cmp(&ma.len()).then(
                    apart(w, ObjectGuid::new(*a), speaker).total_cmp(&apart(
                        w,
                        ObjectGuid::new(*b),
                        speaker,
                    )),
                )
            });
        if let Some((id, found)) = best {
            let first = item_name(w, found[0]);
            let same: Vec<ObjectGuid> = found
                .iter()
                .copied()
                .filter(|g| item_name(w, *g) == first)
                .collect();
            let count: u64 = same.iter().map(|g| stack(w, *g)).sum();
            let each = (worth(w, same[0]) / stack(w, same[0])).max(1);
            let price = charged(each, is_coin(w, same[0]), rates.sell);
            pick = Some((
                id,
                format!("they want {first}: you have {count}, asking {price} each"),
            ));
        }
    }
    if pick.is_none() && sell {
        let nearest = candidates
            .iter()
            .copied()
            .filter_map(|id| {
                let p = ObjectGuid::new(id);
                let (pyreals, notes) = coin_held(w, p);
                let spare = (pyreals + notes)
                    .checked_sub(reserve(level(w, p)))
                    .filter(|n| *n > 0)?;
                Some((id, spare, apart(w, p, speaker)))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2));
        if let Some((id, spare, _)) = nearest {
            pick = Some((
                id,
                format!(
                    "they are selling (unseen): you pay coin for goods at {}% of worth, {spare} pyreals to spend",
                    rates.buy
                ),
            ));
        }
    }
    let Some((id, reading)) = pick else {
        return;
    };
    w.ai_players.ads.insert(speaker.full(), now);
    w.ai_players.last_ad = Some(now);
    w.ai_players
        .ad_readings
        .insert((id, speaker.full()), reading);
    let asked = super::chat::heard(
        w,
        ObjectGuid::new(id),
        speaker,
        super::chat::Channel::Trade,
        text,
    );
    if !asked {
        w.ai_players.ad_readings.remove(&(id, speaker.full()));
    }
}

/// The `stock` section: what it sells, each with its handle and asking price.
pub fn stock_line(w: &World, p: ObjectGuid, handles: &mut Handles) -> String {
    let sell = rates().sell;
    let items: Vec<String> = stock(w, p)
        .into_iter()
        .map(|g| {
            format!(
                "{} {} asks {}",
                handles.item('s', g),
                name(w, g),
                charged(worth(w, g), false, sell)
            )
        })
        .collect();
    if items.is_empty() {
        "nothing to sell".to_owned()
    } else {
        items.join("; ")
    }
}

/// The `trade` section: each side and the server's verdict.
pub fn trade_line(w: &mut World, id: u32, speaker: ObjectGuid, handles: &mut Handles) -> String {
    let a = assess(w, id, speaker);
    let theirs: Vec<String> = a
        .theirs
        .iter()
        .map(|l| {
            format!(
                "{} {} worth {} counts {}",
                handles.item('t', l.item),
                l.name,
                l.worth,
                l.value
            )
        })
        .collect();
    let mine: Vec<String> = a
        .mine
        .iter()
        .map(|l| {
            if l.coin {
                format!("{} ({} pyreals)", l.name, l.worth)
            } else {
                format!("{} {} asks {}", handles.item('s', l.item), l.name, l.value)
            }
        })
        .collect();
    let side = |v: &[String]| {
        if v.is_empty() {
            "nothing".to_owned()
        } else {
            v.join(", ")
        }
    };
    format!(
        "theirs: {}; mine: {}; they give {} by my count, I ask {}; verdict: {}",
        side(&theirs),
        side(&mine),
        a.received,
        a.asked,
        a.verdict
    )
}

/// What `detail` names: stock handles, and an amount of pyreals.
fn wanted(detail: &str, handles: &Handles) -> (Vec<ObjectGuid>, u64) {
    // Digits grouped with commas are one number.
    let chars: Vec<char> = detail.to_lowercase().chars().collect();
    let mut text = String::new();
    for (i, c) in chars.iter().enumerate() {
        let grouped = *c == ','
            && i > 0
            && chars[i - 1].is_ascii_digit()
            && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if !grouped {
            text.push(*c);
        }
    }
    let mut items = Vec::new();
    let mut coin = 0u64;
    for word in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        if let Some(g) = handles.find_item(word) {
            if !items.contains(&g) {
                items.push(g);
            }
        } else if let Ok(n) = word.parse::<u64>() {
            coin = coin.saturating_add(n);
        }
    }
    (items, coin)
}

/// A trade command from Claude for AI Player `id`, asked by `speaker`.
pub fn command(
    w: &mut World,
    id: u32,
    speaker: ObjectGuid,
    name: &str,
    detail: &str,
    handles: &Handles,
) {
    let p = ObjectGuid::new(id);
    if !enabled(w) || super::advocates::is(w, p) {
        return;
    }
    match name {
        "trade_open" => {
            if busy(w, id, p) || super::is_ai_player(w, speaker.full()) {
                return;
            }
            let Some(lb) = w.objects.get(p).and_then(|o| o.current_landblock) else {
                return;
            };
            let (near, _) = crate::entity::landblock::within_use_radius(w, lb, p, speaker, None);
            if near {
                send(
                    w,
                    id,
                    &dereth_protocol::trade::TradeOpenTradeNegotiations {
                        partner: ObjectId(speaker.full()),
                    },
                );
            }
        }
        _ if !with(w, id, speaker) => {}
        "trade_offer" => {
            let (items, coin) = wanted(detail, handles);
            let items: Vec<ObjectGuid> = items.into_iter().filter(|g| for_sale(w, p, *g)).collect();
            let a = assess(w, id, speaker);
            let goods_now: Vec<ObjectGuid> =
                a.mine.iter().filter(|l| !l.coin).map(|l| l.item).collect();
            let coin_now: u64 = a.mine.iter().filter(|l| l.coin).map(|l| l.worth).sum();
            // The window takes nothing out but by a reset of both sides.
            let keeps = goods_now.iter().all(|g| items.contains(g)) && coin_now <= coin;
            let (add_items, add_coin) = if keeps {
                (
                    items
                        .into_iter()
                        .filter(|g| !goods_now.contains(g))
                        .collect(),
                    coin - coin_now,
                )
            } else {
                reset(w, id);
                (items, coin)
            };
            if let Some(t) = w
                .ai_players
                .bots
                .get_mut(&id)
                .and_then(|b| b.trade.as_mut())
            {
                t.offered = true;
            }
            for g in add_items {
                add(w, id, g);
            }
            if add_coin > 0 {
                offer_coin(w, id, add_coin);
            }
        }
        "trade_accept" => {
            if assess(w, id, speaker).passes {
                accept(w, id);
            }
        }
        "trade_cancel" => {
            close(w, id);
            closed(w, p);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rates = Rates {
        sell: 130,
        buy: 50,
        upgrade: 70,
    };

    #[test]
    fn coin_is_at_face_and_goods_are_marked_up() {
        assert_eq!(charged(1000, true, R.sell), 1000);
        assert_eq!(charged(1000, false, R.sell), 1300);
        assert_eq!(charged(1, false, R.sell), 2, "rounded up");
        assert_eq!(paid(1000, R.buy), 500);
        assert_eq!(paid(1000, R.upgrade), 700);
        assert_eq!(paid(1000, 100), 1000);
        assert_eq!(paid(1, R.buy), 0, "rounded down");
    }

    #[test]
    fn rates_never_pay_what_they_ask() {
        let r = Rates::of(100, 150, 120);
        assert!(r.buy < r.sell && r.upgrade < r.sell && r.buy < 100);
        assert_eq!(Rates::of(130, 50, 70), R);
    }

    /// No value from nothing: for any item, what a bot pays is below what a bot asks, so buying
    /// from one and selling to another always loses.
    #[test]
    fn no_item_pays_what_it_asks() {
        for rates in [R, Rates::of(101, 99, 99), Rates::of(200, 0, 0)] {
            for worth in (1..5000).chain([25_000, 1_000_000, 123_456_789]) {
                for percent in [rates.buy, rates.upgrade] {
                    assert!(
                        paid(worth, percent) < charged(worth, false, rates.sell),
                        "{worth} at {percent}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_reserve_is_a_fifth_of_the_allowance() {
        assert_eq!(reserve(15), 1_200);
        assert_eq!(reserve(110), 252_000);
    }

    #[test]
    fn offers_name_handles_and_pyreals() {
        let mut h = Handles::default();
        let a = h.item('s', ObjectGuid::new(0x8000_0001));
        let b = h.item('s', ObjectGuid::new(0x8000_0002));
        assert_eq!((a.as_str(), b.as_str()), ("s1", "s2"));
        let (items, coin) = wanted("s2, s1 and 1,400 pyreals", &h);
        assert_eq!(
            items,
            vec![ObjectGuid::new(0x8000_0002), ObjectGuid::new(0x8000_0001)]
        );
        assert_eq!(coin, 1400);
        assert_eq!(wanted("s9", &h), (Vec::new(), 0));
        assert!(speaks_of_trade("What do you have for me?"));
        assert_eq!(intent("WTB SIKs, pst"), Some((true, false)));
        assert_eq!(intent("selling scarabs cheap"), Some((false, true)));
        assert_eq!(intent("wtt tapers"), Some((true, true)));
        assert_eq!(intent("anyone got a light?"), Some((true, false)));
        assert_eq!(intent("hello all"), None);
        assert_eq!(
            named("WTB 5 siks and gold scarabs"),
            vec!["sturdy iron key", "gold", "scarab"]
        );
        assert_eq!(intent("WTB SIKs, pst"), Some((true, false)));
        assert_eq!(intent("selling scarabs cheap"), Some((false, true)));
        assert_eq!(intent("wtt tapers"), Some((true, true)));
        assert_eq!(intent("anyone got a light?"), Some((true, false)));
        assert_eq!(intent("hello all"), None);
        assert_eq!(
            named("WTB 5 siks and gold scarabs"),
            vec!["sturdy iron key", "gold", "scarab"]
        );
        assert!(!speaks_of_trade("follow me"));
    }

    #[test]
    fn known_items_keep_their_order() {
        let g = |n: u32| ObjectGuid::new(0x8000_0000 + n);
        assert_eq!(
            ordered(&[g(5), g(2)], &[g(1), g(2), g(5)]),
            vec![g(5), g(2), g(1)]
        );
        assert_eq!(ordered(&[g(5)], &[g(2)]), vec![g(2)]);
    }
}
