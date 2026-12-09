//! Not ACE: Loot All (Py `0x000B` and `0x000C`, the `loot_all` extension). One request takes what
//! the player may take from the corpse or chest they have open: one walk, one pickup and one
//! return to stance. Each item goes through the steps a single take or stack merge runs
//! (`player_inventory`), fresh, so burden, pack slots and unique counts include the items taken
//! before it, and sends what a single take sends. A client without the extension takes items one
//! by one.

use dereth_protocol::extensions::{
    LootAll, LootAllEnd, LootAllResult, LootRefused, LootTaken, LOOT_ALL,
};
use empyrean_entity::enums::Sound;
use empyrean_entity::ObjectGuid;
use empyrean_net::SessionId;

use crate::entity::actions::i_actor::Actor;
use crate::managers::player_manager::player_session;
use crate::network::managers::inbound_message_manager::{HandlerResult, Payload};
use crate::network::motion::move_to_parameters::RetailMoveTo;
use crate::world_objects::player_inventory::{self as pi, Refusal};
use crate::world_objects::{container, player_move, world_object::WorldObject};
use crate::World;

/// Whether `session`'s client agreed to the extension in its handshake.
#[must_use]
pub fn agreed(w: &World, session: SessionId) -> bool {
    w.sessions
        .get(session)
        .is_some_and(|s| s.extensions.contains(&LOOT_ALL))
}

/// Py LootAll from a client: dropped unless it agreed to the extension.
pub fn handle(w: &mut World, message: &mut Payload<'_>, session: SessionId) -> HandlerResult {
    let rest = message.read_bytes(message.remaining());
    let Ok(request) = dereth_protocol::read_body::<LootAll>(&rest) else {
        return Ok(());
    };
    if !agreed(w, session) {
        return Ok(());
    }
    let Some(player) = w.sessions.player(session) else {
        return Ok(());
    };
    start(w, player, request);
    Ok(())
}

/// What one Loot All has done so far.
#[derive(Debug, Default)]
struct Outcome {
    taken: Vec<LootTaken>,
    refused: Vec<LootRefused>,
    pack_full: bool,
    overloaded: bool,
    closed: bool,
}

fn answer(w: &mut World, this: ObjectGuid, request: &LootAll, end: LootAllEnd, o: Outcome) {
    let Some(session) = player_session(w, this) else {
        return;
    };
    let result = LootAllResult {
        request_id: request.request_id,
        container: request.container,
        end,
        taken: o.taken,
        refused: o.refused,
    };
    crate::py::send(w, session, &result);
}

/// Whether `container` is a corpse or chest `this` has open now. Opening it checked the corpse's
/// looting rights.
fn open_to(w: &World, this: ObjectGuid, container: ObjectGuid) -> bool {
    pi::last_opened_container_id(w, this) == container
        && w.objects.get(container).is_some_and(|c| {
            c.is_container()
                && !c.is_vendor()
                && c.is_open()
                && c.viewer() == this.full()
                && c.current_landblock.is_some()
        })
}

/// The items to take: those listed that sit in `container`, or all of them; loose items first,
/// then packs, each in the container's order.
fn items_to_take(w: &World, container: ObjectGuid, listed: &[u32]) -> Vec<ObjectGuid> {
    let mut items: Vec<ObjectGuid> = container::inventory_values(w, container)
        .into_iter()
        .filter(|g| listed.is_empty() || listed.contains(&g.full()))
        .collect();
    items.sort_by_key(|&g| {
        let o = w.objects.get(g);
        (
            o.is_some_and(WorldObject::is_container),
            o.and_then(WorldObject::placement_position),
        )
    });
    items
}

/// Refuses at once when the player is busy or hasn't the container open; otherwise walks to it,
/// plays one pickup, takes each item, returns to stance and answers.
pub fn start(w: &mut World, this: ObjectGuid, request: LootAll) {
    let container = ObjectGuid::new(request.container);
    if pi::is_busy(w, this) {
        answer(w, this, &request, LootAllEnd::BUSY, Outcome::default());
        return;
    }
    if !open_to(w, this, container) {
        answer(w, this, &request, LootAllEnd::CLOSED, Outcome::default());
        return;
    }
    let items = items_to_take(w, container, &request.items);
    if items.is_empty() {
        answer(w, this, &request, LootAllEnd::DONE, Outcome::default());
        return;
    }

    player_move::create_move_to_chain_as(
        w,
        this,
        container,
        Box::new(move |w: &mut World, success: bool| {
            let here = w
                .objects
                .get(this)
                .is_some_and(|p| p.current_landblock.is_some());
            if !here || !success {
                answer(w, this, &request, LootAllEnd::CANCELLED, Outcome::default());
                return;
            }
            if pi::is_busy(w, this) {
                answer(w, this, &request, LootAllEnd::BUSY, Outcome::default());
                return;
            }
            if !open_to(w, this, container) {
                answer(w, this, &request, LootAllEnd::CLOSED, Outcome::default());
                return;
            }

            pi::start_pickup(w, this);
            let pickup_motion = pi::get_pickup_motion(w, this, container);
            let mut chain = pi::add_pickup_chain_to_move_to_chain(w, this, pickup_motion);
            chain.add_action(Actor::Object(this), move |w: &mut World| {
                let o = take_all(w, this, container, &items);
                if !o.taken.is_empty() {
                    pi::broadcast_sound(w, this, Sound::PickUpItem);
                }
                pi::enqueue_pickup_done(w, this, pickup_motion);
                let end = if o.closed {
                    LootAllEnd::CLOSED
                } else if o.pack_full {
                    LootAllEnd::PACK_FULL
                } else if o.overloaded {
                    LootAllEnd::OVERLOADED
                } else {
                    LootAllEnd::DONE
                };
                answer(w, this, &request, end, o);
            });
            chain.enqueue_chain(w);
        }),
        None,
        false, // if player is within UseRadius of moveToTarget, do not perform rotation
        RetailMoveTo::Plain,
    );
}

/// Takes each item in turn, going on past a refusal, until the container closes or the player
/// has neither burden nor a slot left.
fn take_all(
    w: &mut World,
    this: ObjectGuid,
    container: ObjectGuid,
    items: &[ObjectGuid],
) -> Outcome {
    let mut o = Outcome::default();
    for &item in items {
        if !open_to(w, this, container) {
            o.closed = true;
            break;
        }
        if container::get_inventory_item(w, container, item).is_none() {
            continue;
        }
        if let Err(r) = take_one(w, this, container, item, &mut o) {
            o.overloaded |= r.is_burden();
            let (weenie_error, text) = r.reason(w, this);
            o.refused.push(LootRefused {
                item: item.full(),
                weenie_error,
                text,
            });
        }
        if exhausted(w, this) {
            break;
        }
    }
    o
}

/// Whether `this` can carry nothing more: no burden and no slot left.
fn exhausted(w: &World, this: ObjectGuid) -> bool {
    w.objects
        .get(this)
        .is_some_and(|p| pi::get_available_burden(w, p) <= 0)
        && container::get_free_inventory_slots(w, this, true) <= 0
        && container::get_free_container_slots(w, this) <= 0
}

/// The pack an item goes into: the main pack while it has room, then the side packs in order. A
/// pack goes only in the main pack.
fn pack_for(w: &World, this: ObjectGuid, item: ObjectGuid) -> Option<ObjectGuid> {
    if w.objects.get(item)?.use_backpack_slot() {
        return (container::get_free_container_slots(w, this) > 0).then_some(this);
    }
    if container::get_free_inventory_slots(w, this, false) > 0 {
        return Some(this);
    }
    let mut side_packs: Vec<ObjectGuid> = container::inventory_values(w, this)
        .into_iter()
        .filter(|&g| w.objects.get(g).is_some_and(WorldObject::is_container))
        .collect();
    side_packs.sort_by_key(|&g| w.objects.get(g).and_then(WorldObject::placement_position));
    side_packs
        .into_iter()
        .find(|&g| container::get_free_inventory_slots(w, g, false) > 0)
}

fn amount_of(w: &World, item: ObjectGuid) -> u32 {
    w.objects
        .get(item)
        .and_then(WorldObject::stack_size)
        .and_then(|s| u32::try_from(s).ok())
        .unwrap_or(1)
}

/// One item: a stack first fills the player's stacks of its kind, then what is left takes a
/// slot, each part through a single merge's or take's steps.
fn take_one(
    w: &mut World,
    this: ObjectGuid,
    container: ObjectGuid,
    item: ObjectGuid,
    o: &mut Outcome,
) -> Result<(), Refusal> {
    let (stackable, wcid) = w
        .objects
        .get(item)
        .map_or((false, 0), |i| (i.is_stackable(), i.biota.weenie_class_id));
    if stackable {
        for target in container::get_inventory_items_of_wcid(w, this, wcid) {
            let Some(t) = w.objects.get(target) else {
                continue;
            };
            let room = t
                .max_stack_size()
                .map_or(0, i32::from)
                .saturating_sub(t.stack_size().unwrap_or(0));
            let size = w
                .objects
                .get(item)
                .and_then(WorldObject::stack_size)
                .unwrap_or(0);
            let amount = room.min(size);
            if amount <= 0 {
                continue;
            }
            let m = pi::merge_verify(w, this, item.full(), target.full(), amount)?;
            pi::merge_unique_check(w, this, &m)?;
            let weenie_type = pi::weenie_type(w, item);
            pi::merge_after_pickup(w, this, m, amount, weenie_type, false)?;
            o.taken.push(LootTaken {
                item: item.full(),
                into: target.full(),
                amount: amount.unsigned_abs(),
            });
            if container::get_inventory_item(w, container, item).is_none() {
                return Ok(());
            }
        }
    }

    let Some(pack) = pack_for(w, this, item) else {
        o.pack_full = true;
        return Err(pi::no_room(w, item));
    };
    let v = pi::put_verify(w, this, item.full(), pack.full())?;
    pi::pickup_checks(w, this, &v)?;
    let item_as_container = w
        .objects
        .get(item)
        .is_some_and(WorldObject::is_container)
        .then_some(item);
    let amount = amount_of(w, item);
    pi::put_after_pickup(w, this, v, item_as_container, 0, false)?;
    o.taken.push(LootTaken {
        item: item.full(),
        into: pack.full(),
        amount,
    });
    Ok(())
}
