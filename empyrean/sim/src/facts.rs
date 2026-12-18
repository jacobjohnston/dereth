//! What the server knows that a client may not: the character's vitals and place each second,
//! its deaths, every trap (pressure plate) that fires in its landblock, and a count of the
//! creatures alive there. Each is one JSON object with the virtual time `t` and a `kind`.
//!
//! Read from the world after each tick; nothing here changes it.

use std::collections::BTreeMap;

use empyrean_entity::enums::{PositionType, PropertyInt, PropertyString};
use empyrean_entity::ObjectGuid;
use empyrean_world::world_objects::kinds::KindData;
use empyrean_world::world_objects::monster_combat;
use empyrean_world::World;
use serde_json::json;

/// How often the vitals and the census are written, in virtual seconds.
const VITALS_EVERY: f64 = 1.0;
const CENSUS_EVERY: f64 = 10.0;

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
        }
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
        if t >= self.next_vitals {
            self.next_vitals = t + VITALS_EVERY;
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
                out.push(
                    json!({
                        "t": t, "kind": "trap", "plate": plate,
                        "class": o.weenie_class_id(), "name": Self::name(w, g),
                        "cell": at.as_ref().map(empyrean_entity::Position::cell),
                        "x": at.as_ref().map(|p| p.position_x),
                        "y": at.as_ref().map(|p| p.position_y),
                    })
                    .to_string(),
                );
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
