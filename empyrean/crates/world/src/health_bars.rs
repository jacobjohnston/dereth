//! Not ACE: health bars (Py sub-opcodes `0x0008` Healths and `0x0009` HealthWatch, the
//! `health_bars` extension). A client that agreed to it is sent the health share of every live
//! creature, player and pet it knows, as selecting one shows it (UpdateHealth `0x01C0`, which has
//! no skill check): a full snapshot when it starts watching, then each change of at least 1%,
//! about twice a second. It never carries current or most health, which only an assess gives.

use std::collections::{HashMap, HashSet};

use dereth_protocol::extensions::{Health, HealthWatch, Healths, HEALTH_BARS};
use empyrean_entity::ObjectGuid;
use empyrean_net::{SessionId, SessionState};

use crate::network::managers::inbound_message_manager::{HandlerResult, Payload};
use crate::physics::{object_maint, phys_ext};
use crate::world_objects::entity::creature_attribute::StatCtx;
use crate::World;

/// Seconds between flushes.
pub const FLUSH_EVERY: f64 = 0.5;
/// The least change in share that is sent; a change to full is always sent.
pub const LEAST_CHANGE: f32 = 0.01;

/// The world's health bars: the creatures changed since the last flush and each watching session.
#[derive(Debug, Default)]
pub struct HealthBarsState {
    dirty: HashSet<u32>,
    watchers: HashMap<SessionId, Watcher>,
    next_flush: f64,
}

/// One session with the extension.
#[derive(Debug)]
struct Watcher {
    /// The player it watches for; another character starts afresh.
    player: Option<ObjectGuid>,
    on: bool,
    snapshot_due: bool,
    /// The share each creature was last sent at; one not here is full to the client.
    sent: HashMap<u32, f32>,
}

impl Watcher {
    fn new(player: Option<ObjectGuid>, on: bool) -> Self {
        Self {
            player,
            on,
            snapshot_due: on,
            sent: HashMap::new(),
        }
    }
}

fn agreed(w: &World, session: SessionId) -> bool {
    w.sessions
        .get(session)
        .is_some_and(|s| s.extensions.contains(&HEALTH_BARS))
}

/// From `on_health_update`: `this`'s health changed.
pub fn changed(w: &mut World, this: ObjectGuid) {
    if !w.health_bars.watchers.is_empty() {
        w.health_bars.dirty.insert(this.full());
    }
}

/// From `track_object`: `session`'s client was just sent `this`, which it takes to be at full
/// health, so its share goes at the next flush unless it is full.
pub fn tracked(w: &mut World, session: SessionId, this: ObjectGuid) {
    if let Some(watch) = w.health_bars.watchers.get_mut(&session) {
        watch.sent.remove(&this.full());
        w.health_bars.dirty.insert(this.full());
    }
}

/// Py HealthWatch from a client: 0 stops the traffic, anything else starts it with a snapshot.
/// Dropped unread from a client that did not agree to the extension.
pub fn handle(w: &mut World, message: &mut Payload<'_>, session: SessionId) -> HandlerResult {
    let rest = message.read_bytes(message.remaining());
    if !agreed(w, session) {
        return Ok(());
    }
    let Ok(m) = dereth_protocol::read_body::<HealthWatch>(&rest) else {
        return Ok(());
    };
    let player = w.sessions.player(session);
    let on = m.on != 0;
    let watch = w
        .health_bars
        .watchers
        .entry(session)
        .or_insert_with(|| Watcher::new(player, on));
    if on && !watch.on {
        watch.snapshot_due = true;
    }
    if !on {
        watch.snapshot_due = false;
        watch.sent.clear();
    }
    watch.on = on;
    Ok(())
}

/// `this`'s health as a share of its most, when it is a live creature the client may select.
fn share(w: &mut World, this: ObjectGuid) -> Option<f32> {
    let o = w.objects.get(this)?;
    if !o.is_creature() || o.visibility() {
        return None;
    }
    let health = o.health();
    let current = health.current(o);
    if current == 0 {
        return None;
    }
    let most = health.max_value(&mut StatCtx::in_world(w, this));
    if most == 0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    Some(current as f32 / most as f32)
}

/// Whether a share of `now` is worth sending to a client that has `before`.
fn worth_sending(before: f32, now: f32) -> bool {
    // A hair under 1%, so 99 of 100 counts as a 1% change.
    (now - before).abs() >= LEAST_CHANGE - 1e-5 || (now >= 1.0 && before < 1.0)
}

/// Each watching session is sent its snapshot or the changes since it was last told, every
/// [`FLUSH_EVERY`] seconds.
pub fn tick(w: &mut World) {
    let now = w.now.monotonic.as_secs_f64();
    if now < w.health_bars.next_flush {
        return;
    }
    w.health_bars.next_flush = now + FLUSH_EVERY;
    // A watch outlasts a trip to character select; it is sent to only in the world.
    let agreed: Vec<(SessionId, Option<ObjectGuid>)> = w
        .sessions
        .iter()
        .filter(|(_, s)| s.extensions.contains(&HEALTH_BARS))
        .map(|(id, s)| {
            (
                id,
                s.player.filter(|_| s.state == SessionState::WorldConnected),
            )
        })
        .collect();
    let sessions: Vec<(SessionId, ObjectGuid)> = agreed
        .iter()
        .filter_map(|(id, p)| Some((*id, (*p)?)))
        .collect();
    let hb = &mut w.health_bars;
    hb.watchers
        .retain(|id, _| agreed.iter().any(|(s, _)| s == id));
    // Each entry to the world starts afresh, with a snapshot.
    for (id, player) in &agreed {
        let watch = hb
            .watchers
            .entry(*id)
            .or_insert_with(|| Watcher::new(*player, true));
        if watch.player != *player {
            *watch = Watcher::new(*player, watch.on);
        }
    }
    let mut dirty: Vec<u32> = std::mem::take(&mut hb.dirty).into_iter().collect();
    dirty.sort_unstable();
    let mut shares: HashMap<u32, Option<f32>> = HashMap::new();
    for (session, player) in sessions {
        let (on, snapshot) = {
            let watch = &w.health_bars.watchers[&session];
            (watch.on, watch.snapshot_due)
        };
        let Some(me) = phys_ext::physics_obj(w, player) else {
            continue;
        };
        if !on || !snapshot && dirty.is_empty() {
            continue;
        }
        let candidates: Vec<u32> = if snapshot {
            let mut known: Vec<u32> =
                crate::world_objects::player_tracking::get_known_objects(w, player)
                    .into_iter()
                    .map(ObjectGuid::full)
                    .collect();
            known.sort_unstable();
            known
        } else {
            dirty
                .iter()
                .copied()
                .filter(|g| object_maint::known_objects_contains_key(w, me, *g))
                .collect()
        };
        let mut healths = Vec::new();
        for g in candidates {
            if g == player.full() {
                continue;
            }
            let Some(s) = *shares
                .entry(g)
                .or_insert_with(|| share(w, ObjectGuid::new(g)))
            else {
                continue;
            };
            healths.push(Health { guid: g, share: s });
        }
        let watch = w
            .health_bars
            .watchers
            .get_mut(&session)
            .expect("made above");
        if snapshot {
            watch.snapshot_due = false;
            watch.sent = healths.iter().map(|h| (h.guid, h.share)).collect();
        } else {
            healths.retain(|h| {
                let before = watch.sent.get(&h.guid).copied().unwrap_or(1.0);
                worth_sending(before, h.share)
            });
            if healths.is_empty() {
                continue;
            }
            for h in &healths {
                watch.sent.insert(h.guid, h.share);
            }
        }
        crate::py::send(
            w,
            session,
            &Healths {
                full: snapshot,
                healths,
            },
        );
    }
    // Forget creatures gone from the world.
    let objects = &w.objects;
    for watch in w.health_bars.watchers.values_mut() {
        watch
            .sent
            .retain(|g, _| objects.get(ObjectGuid::new(*g)).is_some());
    }
}
