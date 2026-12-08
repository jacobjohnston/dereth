//! The LFG room: when a real player says they are looking for a group, one AI Player not in a group,
//! near their level, hears it and may answer by tell, offering to come along. The player invites it
//! to their fellowship if they want it.

use empyrean_entity::ObjectGuid;

use crate::World;

/// Seconds between LFG lines answered at all, and from one player.
const EVERY: f64 = 20.0;
const EVERY_PLAYER: f64 = 90.0;
/// Levels apart an AI Player may be from the one looking.
const LEVELS: i32 = 10;

/// Real player `speaker` said `text` in the LFG room.
pub fn said(w: &mut World, speaker: ObjectGuid, text: &str) {
    if !super::enabled(w) || !super::chat::available(w) || super::is_ai_player(w, speaker.full()) {
        return;
    }
    let now = super::now(w);
    if w.ai_players.last_lfg.is_some_and(|t| now - t < EVERY)
        || w.ai_players
            .lfg
            .get(&speaker.full())
            .is_some_and(|t| now - t < EVERY_PLAYER)
    {
        return;
    }
    let Some(level) = w.objects.get(speaker).and_then(|o| o.level()) else {
        return;
    };
    // Free: in the world, not an Advocate, following no one, in no fellowship.
    let free: Vec<u32> = w
        .ai_players
        .bots
        .iter()
        .filter(|(_, b)| {
            b.stage == super::Stage::InWorld && b.placed && !b.advocate && b.fellow.is_none()
        })
        .map(|(id, _)| *id)
        .filter(|id| {
            let p = ObjectGuid::new(*id);
            !super::advocates::is(w, p)
                && crate::world_objects::player_fellowship::fellowship(w, p).is_none()
        })
        .collect();
    // Nearest in level, then nearest in place.
    let pick = free
        .into_iter()
        .filter_map(|id| {
            let o = w.objects.get(ObjectGuid::new(id))?;
            let gap = (o.level()? - level).abs();
            (gap <= LEVELS).then_some((gap, id))
        })
        .min_by_key(|(gap, id)| (*gap, *id))
        .map(|(_, id)| id);
    let Some(id) = pick else {
        return;
    };
    w.ai_players.lfg.insert(speaker.full(), now);
    w.ai_players.last_lfg = Some(now);
    w.ai_players.ad_readings.insert(
        (id, speaker.full()),
        "they are looking for a group: if it suits you, offer by tell to come along (they invite \
         you to their fellowship); if not, say nothing"
            .to_owned(),
    );
    let asked = super::chat::heard(
        w,
        ObjectGuid::new(id),
        speaker,
        super::chat::Channel::Lfg,
        text,
    );
    if !asked {
        w.ai_players.ad_readings.remove(&(id, speaker.full()));
    }
}
