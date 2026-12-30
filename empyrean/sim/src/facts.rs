//! What the server knows that a client may not: the character's vitals and place each second;
//! every blow it takes (its damage history: who, what kind, how much, its health after); its
//! deaths; the creatures it kills (those it damaged that die); what enters its packs; every trap
//! (pressure plate) that fires in its landblock, with where the character stood (its location and
//! its body) over the seconds before; and a count of the creatures alive there. Each is one JSON
//! object with the virtual time `t` and a `kind`.
//!
//! Read from the world after each tick; nothing here changes it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use empyrean_entity::enums::{PositionType, PropertyInt, PropertyString};
use empyrean_entity::ObjectGuid;
use empyrean_world::entity::damage_history;
use empyrean_world::world_objects::kinds::KindData;
use empyrean_world::world_objects::{monster_combat, player_inventory};
use empyrean_world::World;
use serde_json::json;

/// How often the vitals and the census are written, in virtual seconds.
const VITALS_EVERY: f64 = 1.0;
const CENSUS_EVERY: f64 = 10.0;
/// How far back a trap's firing tells where the character stood, in virtual seconds.
const TRAIL_SECS: f64 = 3.0;

fn xyz(p: &empyrean_entity::Position) -> [f32; 3] {
    [p.position_x, p.position_y, p.position_z]
}

/// A what-if: every pressure plate in the character's landblock waits to reset for ever, so none
/// fires (a plate that has not reset does nothing but say its failure line, which these have
/// none of). This changes the world, which nothing else in the sim server does; a run that asks
/// for it says so in its results, and the tap tells a plate stepped on as disarmed.
pub fn disarm_plates(w: &mut World, player: u32) {
    let Some(lb) = w
        .objects
        .get(ObjectGuid::new(player))
        .and_then(|o| o.current_landblock)
    else {
        return;
    };
    let Some(objects) =
        w.landblock_manager.landblocks.get(lb).map(
            empyrean_world::entity::landblock::Landblock::get_all_world_objects_for_diagnostics,
        )
    else {
        return;
    };
    let never = w.now.unix_time + 1.0e9;
    for g in objects {
        if let Some(o) = w.objects.get_mut(g) {
            if matches!(o.kind, KindData::PressurePlate(_))
                && o.reset_timestamp().is_none_or(|t| t < never)
            {
                o.set_reset_timestamp(Some(never));
            }
        }
    }
}

/// The tap on one character.
#[derive(Debug)]
pub struct Tap {
    player: ObjectGuid,
    next_vitals: f64,
    next_census: f64,
    deaths: Option<i32>,
    /// The landblock whose plates are watched, and each plate's last firing (ticks).
    landblock: Option<u32>,
    plates: BTreeMap<u32, i64>,
    /// The newest blow already told (its time, in ticks), and the creatures whose deaths have
    /// been looked at.
    last_blow: i64,
    dead_seen: BTreeSet<u32>,
    /// What it carried when last looked at, each item's stack; `None` before the first look.
    carried: Option<BTreeMap<u32, i32>>,
    /// Where the character stood after each tick of the last [`TRAIL_SECS`]: time, the location's x,
    /// y, z, then the body's.
    trail: VecDeque<[f64; 7]>,
    /// The character's spell projectiles in flight, when followed (`debug-spells`).
    spells: Option<BTreeMap<u32, Flight>>,
}

/// A spell projectile followed from its launch: its target, where it started, where it is and
/// how high it rose, and whether its end was told.
#[derive(Debug)]
struct Flight {
    target: Option<ObjectGuid>,
    from: [f32; 3],
    at: [f32; 3],
    top: f32,
    cell: u32,
    told: bool,
}

impl Tap {
    #[must_use]
    pub fn new(player: u32) -> Self {
        Self {
            player: ObjectGuid::new(player),
            next_vitals: 0.0,
            next_census: 0.0,
            deaths: None,
            landblock: None,
            plates: BTreeMap::new(),
            last_blow: i64::MIN,
            dead_seen: BTreeSet::new(),
            carried: None,
            trail: VecDeque::new(),
            spells: None,
        }
    }

    /// Tells where each of the character's spell projectiles stopped, and how far from its
    /// target (`spell_end` facts).
    pub fn follow_spells(&mut self) {
        self.spells = Some(BTreeMap::new());
    }

    /// The character's object id.
    #[must_use]
    pub fn player(&self) -> u32 {
        self.player.full()
    }

    fn name(w: &World, g: ObjectGuid) -> String {
        w.objects
            .get(g)
            .and_then(|o| o.biota.get_property(PropertyString::Name))
            .unwrap_or_default()
    }

    /// The facts the last tick made, appended to `out` as JSON lines.
    pub fn after_tick(&mut self, w: &World, t: f64, out: &mut Vec<String>) {
        let Some(me) = w.objects.get(self.player) else {
            return;
        };
        let here = me.get_position(PositionType::Location);
        if let Some(p) = &here {
            // The body's own place beside the location, which is synced from it in steps.
            let body = me
                .phys
                .and_then(|h| empyrean_world::physics::phys_ext::position(w, h))
                .map_or([f64::NAN; 3], |b| {
                    [
                        f64::from(b.frame.origin.x),
                        f64::from(b.frame.origin.y),
                        f64::from(b.frame.origin.z),
                    ]
                });
            self.trail.push_back([
                t,
                f64::from(p.position_x),
                f64::from(p.position_y),
                f64::from(p.position_z),
                body[0],
                body[1],
                body[2],
            ]);
            while self.trail.front().is_some_and(|f| t - f[0] > TRAIL_SECS) {
                self.trail.pop_front();
            }
        }
        let deaths = me.biota.get_property(PropertyInt::NumDeaths).unwrap_or(0);
        match self.deaths {
            Some(before) if deaths > before => out.push(
                json!({
                    "t": t, "kind": "died", "deaths": deaths,
                    "cell": here.as_ref().map(empyrean_entity::Position::cell),
                })
                .to_string(),
            ),
            _ => {}
        }
        self.deaths = Some(deaths);
        if me.is_creature() {
            for e in &damage_history::of(w, self.player).log {
                let at = e.time.ticks();
                if at <= self.last_blow {
                    continue;
                }
                self.last_blow = at;
                out.push(
                    json!({
                        "t": t, "kind": "blow", "by": Self::name(w, e.attacker),
                        "by_id": e.attacker.full(), "damage_type": e.damage_type.0,
                        "amount": e.amount, "health": e.current_health, "max": e.max_health,
                    })
                    .to_string(),
                );
            }
        }
        if t >= self.next_vitals {
            self.next_vitals = t + VITALS_EVERY;
            let now: BTreeMap<u32, i32> = player_inventory::get_all_possessions(w, self.player)
                .into_iter()
                .map(|g| {
                    let stack = w
                        .objects
                        .get(g)
                        .and_then(|o| o.biota.get_property(PropertyInt::StackSize))
                        .unwrap_or(1);
                    (g.full(), stack)
                })
                .collect();
            if let Some(before) = &self.carried {
                for (g, stack) in &now {
                    // A new item, or more on a stack it had (a coin or a pea joining its own).
                    let more = stack - before.get(g).copied().unwrap_or(0);
                    if more <= 0 {
                        continue;
                    }
                    let o = w.objects.get(ObjectGuid::new(*g));
                    let value = o.and_then(|o| o.biota.get_property(PropertyInt::Value));
                    let each = value.map(|v| v / (*stack).max(1));
                    out.push(
                        json!({
                            "t": t, "kind": "got", "item": g,
                            "name": Self::name(w, ObjectGuid::new(*g)),
                            "class": o.map(empyrean_world::world_objects::world_object::WorldObject::weenie_class_id),
                            "count": more,
                            "value": each.map(|e| e * more),
                        })
                        .to_string(),
                    );
                }
            }
            self.carried = Some(now);
            let v =
                |vital: empyrean_world::world_objects::entity::creature_vital::CreatureVital| {
                    vital.current(me)
                };
            let (h, s, m) = if me.is_creature() {
                (v(me.health()), v(me.stamina()), v(me.mana()))
            } else {
                (0, 0, 0)
            };
            out.push(
                json!({
                    "t": t, "kind": "vitals", "health": h, "stamina": s, "mana": m,
                    "cell": here.as_ref().map(empyrean_entity::Position::cell),
                    "x": here.as_ref().map(|p| p.position_x),
                    "y": here.as_ref().map(|p| p.position_y),
                    "z": here.as_ref().map(|p| p.position_z),
                })
                .to_string(),
            );
        }
        let Some(lb) = me.current_landblock else {
            return;
        };
        let Some(block) = w.landblock_manager.landblocks.get(lb) else {
            return;
        };
        let objects = block.get_all_world_objects_for_diagnostics();
        if self.landblock != Some(lb.raw()) {
            self.landblock = Some(lb.raw());
            self.plates.clear();
            for g in &objects {
                if let Some(o) = w.objects.get(*g) {
                    if let KindData::PressurePlate(d) = &o.kind {
                        self.plates
                            .insert(g.full(), d.pressure_plate.last_use_time.ticks());
                    }
                }
            }
        }
        for (plate, last) in &mut self.plates {
            let g = ObjectGuid::new(*plate);
            let Some(o) = w.objects.get(g) else { continue };
            let KindData::PressurePlate(d) = &o.kind else {
                continue;
            };
            let now = d.pressure_plate.last_use_time.ticks();
            if now != *last {
                *last = now;
                let at = o.get_position(PositionType::Location);
                let disarmed = o
                    .reset_timestamp()
                    .is_some_and(|r| r > w.now.unix_time + 1.0e8);
                out.push(
                    json!({
                        "t": t, "kind": if disarmed { "trap_disarmed" } else { "trap" }, "plate": plate,
                        "class": o.weenie_class_id(), "name": Self::name(w, g),
                        "cell": at.as_ref().map(empyrean_entity::Position::cell),
                        "x": at.as_ref().map(|p| p.position_x),
                        "y": at.as_ref().map(|p| p.position_y),
                        "z": at.as_ref().map(|p| p.position_z),
                        "trail": self.trail.iter().collect::<Vec<_>>(),
                    })
                    .to_string(),
                );
            }
        }
        self.spell_ends(w, t, &objects, out);
        for g in &objects {
            let Some(o) = w.objects.get(*g) else { continue };
            if !o.is_creature() || o.is_player() {
                continue;
            }
            if monster_combat::is_dead(o) {
                if !self.dead_seen.insert(g.full()) {
                    continue;
                }
                let history = damage_history::of(w, *g);
                if history.has_damager(self.player, true) {
                    out.push(
                        json!({
                            "t": t, "kind": "kill", "name": Self::name(w, *g),
                            "class": o.weenie_class_id(),
                            "last_blow": history.last_damager().is_some_and(|d| d.guid == self.player),
                        })
                        .to_string(),
                    );
                }
            }
        }
        if t >= self.next_census {
            self.next_census = t + CENSUS_EVERY;
            let mut alive: BTreeMap<String, u32> = BTreeMap::new();
            for g in &objects {
                let Some(o) = w.objects.get(*g) else { continue };
                if o.is_creature() && !o.is_player() && !monster_combat::is_dead(o) {
                    *alive.entry(Self::name(w, *g)).or_default() += 1;
                }
            }
            out.push(
                json!({
                    "t": t, "kind": "census", "landblock": format!("{:04X}", lb.raw() >> 16),
                    "creatures": alive, "plates": self.plates.len(),
                })
                .to_string(),
            );
        }
    }
}

impl Tap {
    /// The character's spell projectiles that stopped this tick: still where they were, or gone.
    fn spell_ends(&mut self, w: &World, t: f64, objects: &[ObjectGuid], out: &mut Vec<String>) {
        let Some(spells) = &mut self.spells else {
            return;
        };
        let mut seen = BTreeSet::new();
        for g in objects {
            let Some(o) = w.objects.get(*g) else { continue };
            let links = o.projectile.unwrap_or_default();
            if !matches!(o.kind, KindData::SpellProjectile(_)) || links.source != Some(self.player)
            {
                continue;
            }
            let Some(p) = o.get_position(PositionType::Location) else {
                continue;
            };
            seen.insert(g.full());
            let f = spells.entry(g.full()).or_insert_with(|| Flight {
                target: links.target,
                from: xyz(&p),
                at: xyz(&p),
                top: p.position_z,
                cell: p.cell(),
                told: false,
            });
            if f.told {
                continue;
            }
            f.at = xyz(&p);
            f.top = f.top.max(p.position_z);
            f.cell = p.cell();
            let moving = o.phys.is_some_and(|h| {
                let v = empyrean_world::physics::phys_ext::velocity(w, h);
                v.x != 0.0 || v.y != 0.0 || v.z != 0.0
            });
            if !moving && f.at != f.from {
                f.told = true;
                out.push(Self::spell_end(w, t, f, &Self::name(w, *g)));
            }
        }
        spells.retain(|g, f| {
            let here = seen.contains(g);
            if !here && !f.told {
                out.push(Self::spell_end(w, t, f, ""));
            }
            here
        });
    }

    fn spell_end(w: &World, t: f64, f: &Flight, name: &str) -> String {
        let target = f
            .target
            .and_then(|g| w.objects.get(g))
            .and_then(|o| o.get_position(PositionType::Location));
        json!({
            "t": t, "kind": "spell_end", "name": name,
            "target": f.target.map(|g| Self::name(w, g)),
            "cell": f.cell, "from": f.from, "at": f.at, "top": f.top,
            "target_cell": target.as_ref().map(empyrean_entity::Position::cell),
            "target_at": target.as_ref().map(xyz),
        })
        .to_string()
    }
}
