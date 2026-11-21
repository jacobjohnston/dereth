//! Not ACE: the world content as `dereth-world-places` reads a world's places from it
//! ([`ServerContent`]): its landblock instances, its weenies, its events, its points of
//! interest and its sendings. The server's portal table and places are built from it, and so are
//! the towns the AI Players and the `telepoi` command know.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dereth_world_places::{
    Encounter, GameEvent, Landmark, Placement, Sending, Spawn, Spot, WorldSource,
};

use crate::models::world::{LandblockInstance, Weenie};
use crate::WorldDatabase;

/// The server's loaded content, as the places are read from it. Each weenie is read from the
/// content once.
pub struct ServerContent<'a> {
    content: &'a dyn WorldDatabase,
    weenies: Mutex<HashMap<u32, Option<Arc<dereth_world_places::Weenie>>>>,
}

impl std::fmt::Debug for ServerContent<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerContent").finish_non_exhaustive()
    }
}

impl<'a> ServerContent<'a> {
    /// The places' view of `content`.
    #[must_use]
    pub fn new(content: &'a dyn WorldDatabase) -> Self {
        Self {
            content,
            weenies: Mutex::new(HashMap::new()),
        }
    }
}

impl WorldSource for ServerContent<'_> {
    fn placements(&self) -> Vec<Placement> {
        self.content
            .get_all_landblock_instances()
            .iter()
            .map(placement)
            .collect()
    }

    fn weenie(&self, wcid: u32) -> Option<Arc<dereth_world_places::Weenie>> {
        let mut weenies = self
            .weenies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        weenies
            .entry(wcid)
            .or_insert_with(|| self.content.get_weenie(wcid).map(|w| Arc::new(weenie(&w))))
            .clone()
    }

    fn events(&self) -> Vec<GameEvent> {
        self.content
            .get_all_events()
            .iter()
            .map(|e| GameEvent {
                name: e.name.clone(),
                state: e.state,
                start: i64::from(e.start_time),
                end: i64::from(e.end_time),
            })
            .collect()
    }

    fn landmarks(&self) -> Vec<Landmark> {
        self.content.cache_all_points_of_interest();
        self.content
            .get_points_of_interest_cache()
            .into_iter()
            .filter_map(|(_, p)| {
                p.map(|p| Landmark {
                    name: p.name.clone(),
                    wcid: p.weenie_class_id,
                })
            })
            .collect()
    }

    fn sendings(&self) -> Vec<Sending> {
        self.content
            .get_all_spell_names()
            .keys()
            .filter_map(|&id| {
                let s = self.content.get_cached_spell(id)?;
                let cell = s.position_obj_cell_id.filter(|c| *c != 0)?;
                let f = |v: Option<f32>| v.unwrap_or(0.0);
                Some(Sending {
                    spell: id,
                    name: s.name.clone(),
                    to: Spot {
                        cell,
                        origin: [
                            f(s.position_origin_x),
                            f(s.position_origin_y),
                            f(s.position_origin_z),
                        ],
                        rotation: [
                            s.position_angles_w.unwrap_or(1.0),
                            f(s.position_angles_x),
                            f(s.position_angles_y),
                            f(s.position_angles_z),
                        ],
                    },
                })
            })
            .collect()
    }

    fn encounters(&self) -> Vec<Encounter> {
        let mut out = Vec::new();
        for block in 0..=0xFFFF_u16 {
            out.extend(
                self.content
                    .get_cached_encounters_by_landblock(block)
                    .iter()
                    .map(|e| Encounter {
                        landblock: u32::from(block),
                        wcid: e.weenie_class_id,
                    }),
            );
        }
        out
    }
}

fn placement(i: &LandblockInstance) -> Placement {
    Placement {
        guid: i.guid,
        wcid: i.weenie_class_id,
        at: Spot {
            cell: i.obj_cell_id,
            origin: [i.origin_x, i.origin_y, i.origin_z],
            rotation: [i.angles_w, i.angles_x, i.angles_y, i.angles_z],
        },
        links: i
            .landblock_instance_link
            .iter()
            .map(|l| l.child_guid)
            .collect(),
    }
}

#[allow(clippy::cast_sign_loss)]
fn weenie(w: &Weenie) -> dereth_world_places::Weenie {
    dereth_world_places::Weenie {
        class_id: w.class_id,
        class_name: w.class_name.clone(),
        weenie_type: w.r#type as u32,
        ints: w
            .weenie_properties_int
            .iter()
            .map(|p| (u32::from(p.r#type), p.value))
            .collect(),
        bools: w
            .weenie_properties_bool
            .iter()
            .map(|p| (u32::from(p.r#type), p.value))
            .collect(),
        floats: w
            .weenie_properties_float
            .iter()
            .map(|p| (u32::from(p.r#type), p.value))
            .collect(),
        strings: w
            .weenie_properties_string
            .iter()
            .map(|p| (u32::from(p.r#type), p.value.clone()))
            .collect(),
        dids: w
            .weenie_properties_did
            .iter()
            .map(|p| (u32::from(p.r#type), p.value))
            .collect(),
        positions: w
            .weenie_properties_position
            .iter()
            .map(|p| {
                (
                    u32::from(p.position_type),
                    Spot {
                        cell: p.obj_cell_id,
                        origin: [p.origin_x, p.origin_y, p.origin_z],
                        rotation: [p.angles_w, p.angles_x, p.angles_y, p.angles_z],
                    },
                )
            })
            .collect(),
        spawns: w
            .weenie_properties_generator
            .iter()
            .map(|g| Spawn {
                wcid: g.weenie_class_id,
                probability: g.probability,
                init_create: g.init_create,
                max_create: g.max_create,
                when_create: g.when_create,
                where_create: g.where_create,
                at: Spot {
                    cell: g.obj_cell_id.unwrap_or(0),
                    origin: [
                        g.origin_x.unwrap_or(0.0),
                        g.origin_y.unwrap_or(0.0),
                        g.origin_z.unwrap_or(0.0),
                    ],
                    rotation: [
                        g.angles_w.unwrap_or(1.0),
                        g.angles_x.unwrap_or(0.0),
                        g.angles_y.unwrap_or(0.0),
                        g.angles_z.unwrap_or(0.0),
                    ],
                },
            })
            .collect(),
        emotes: w
            .weenie_properties_emote
            .iter()
            .map(|e| e.category)
            .collect(),
    }
}
