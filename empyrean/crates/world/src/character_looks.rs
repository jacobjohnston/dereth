//! Not ACE: how each listed character looks, sent at character select (Py `0x0007`, the
//! `character_looks` extension) so a client can show characters it has never seen in the world.
//! Retail's character list names the characters only. Each look is the object description the
//! character would enter the world with: its wielded items are read off the world thread, then a
//! detached player is built, described and taken out again within one world action.

use dereth_protocol::extensions::{CharacterLook, CharacterLooks, CHARACTER_LOOKS};
use empyrean_entity::enums::WeenieType;
use empyrean_entity::ObjectGuid;
use empyrean_net::SessionId;

use crate::dispatch::Class;
use crate::entity::actions::i_action::Action;
use crate::sessions::CharacterSummary;
use crate::World;

/// Sends `session` its characters' looks, when its client agreed to them: after the handshake and
/// after each later character list.
pub fn send(w: &mut World, session: SessionId) {
    let Some(s) = w.sessions.get(session) else {
        return;
    };
    if !s.extensions.contains(&CHARACTER_LOOKS) || s.characters.is_empty() {
        return;
    }
    let characters = s.characters.clone();
    let ids = characters.iter().map(|c| c.id).collect();
    w.shard.get_wielded_items_of(
        ids,
        Some(Box::new(
            move |w: &mut World, wielded: Vec<(u32, Vec<empyrean_store::models::shard::Biota>)>| {
                crate::managers::world_manager::enqueue_action(
                    w,
                    Action::delegate(move |w: &mut World| {
                        if !at_character_select(w, session) {
                            return;
                        }
                        let looks = characters
                            .into_iter()
                            .zip(wielded)
                            .filter_map(|(c, (_, items))| look(w, c, items))
                            .collect();
                        crate::py::send(w, session, &CharacterLooks { looks });
                    }),
                );
            },
        )),
    );
}

/// The session is still there, not hanging up, and has no character in the world.
fn at_character_select(w: &World, session: SessionId) -> bool {
    let hanging_up = w
        .net
        .session(session)
        .is_some_and(|s| s.core.pending_termination.is_some());
    !hanging_up && w.sessions.get(session).is_some_and(|s| s.player.is_none())
}

/// `character`'s look: from its live object when it stands in the world, else from a detached
/// player wearing `wielded`. `None` for a character the server has no record of.
fn look(
    w: &mut World,
    character: CharacterSummary,
    wielded: Vec<empyrean_store::models::shard::Biota>,
) -> Option<CharacterLook> {
    let guid = ObjectGuid::new(character.id);
    if w.objects.contains(guid) {
        return Some(describe(w, guid));
    }
    let biota = crate::managers::player_manager::get_offline_player(w, character.id)?
        .biota
        .clone();
    let item_guids: Vec<ObjectGuid> = wielded.iter().map(|b| ObjectGuid::new(b.id)).collect();
    if item_guids.iter().any(|g| w.objects.contains(*g)) {
        return None;
    }
    let class = match biota.weenie_type {
        WeenieType::Admin => Class::Admin,
        WeenieType::Sentinel => Class::Sentinel,
        _ => Class::Player,
    };
    let player = crate::world_objects::world_object::CtorEnv::with_world(w, |env| {
        crate::world_objects::player::player_from_biota_with_character(
            env,
            class,
            biota,
            Vec::new(),
            wielded,
            character,
            None,
        )
    });
    if w.objects.insert(player).is_err() {
        return None;
    }
    crate::world_objects::player::player_ctor_load_possessions(w, guid);
    let look = describe(w, guid);
    for g in item_guids {
        w.objects.remove(g);
    }
    w.objects.remove(guid);
    Some(look)
}

/// The look of `guid`, a player in the object store.
fn describe(w: &mut World, guid: ObjectGuid) -> CharacterLook {
    let desc = crate::dispatch::calculate_obj_desc::calculate_obj_desc(w, guid);
    let o = w.objects.get(guid).expect("described above");
    CharacterLook {
        guid: guid.full(),
        setup: o.setup_table_id(),
        motion_table: o.motion_table_id(),
        heritage: o
            .heritage()
            .and_then(|h| u32::try_from(h).ok())
            .unwrap_or(0),
        level: o.level().and_then(|l| u32::try_from(l).ok()).unwrap_or(0),
        scale: o.obj_scale().unwrap_or(1.0),
        desc: crate::world_objects::world_object_networking::obj_desc_record(&desc, guid),
    }
}
