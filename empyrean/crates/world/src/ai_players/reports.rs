//! Problems AI Players pass on to the administrators: a player's bug, error or abuse report, filed
//! through an AI Player's `report` command, and the server's own (the Claude key refused, the day's
//! tokens spent, the API failing). Kept in a queue of the last 200 and appended to
//! `ai-reports.jsonl`, so they outlive a restart; admins online are told of each at once.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;

use empyrean_entity::enums::{AccessLevel, ChatMessageType};
use empyrean_entity::ObjectGuid;

use super::journal::{self, Event};
use crate::World;

/// Reports kept.
const KEEP: usize = 200;
/// Characters of a report's text kept.
const LONGEST: usize = 300;
/// Reports one player may file in [`PER_WINDOW`] seconds.
const PER_PLAYER: usize = 3;
const PER_WINDOW: f64 = 600.0;
/// Seconds the same text from the same player is not filed again.
const REPEAT_AFTER: f64 = 3600.0;
/// The file they are appended to, in the server's working directory.
const FILE: &str = "ai-reports.jsonl";

/// One report.
#[derive(Debug, Clone)]
pub struct Report {
    /// Unix seconds.
    pub at: f64,
    pub bot: String,
    /// The real player's name, or `server`.
    pub player: String,
    pub place: String,
    pub text: String,
    pub read: bool,
}

/// The reports filed, newest last.
#[derive(Debug, Default)]
pub struct Reports {
    loaded: bool,
    pub queue: VecDeque<Report>,
    /// Filed lately: by whom, when, what (for the limits).
    recent: Vec<(String, f64, String)>,
    /// The day (UTC) each server cause was last filed.
    server_days: HashMap<&'static str, u64>,
    /// Where they are appended, over [`FILE`] (tests).
    pub file: Option<PathBuf>,
}

impl Reports {
    fn path(&self) -> PathBuf {
        self.file.clone().unwrap_or_else(|| PathBuf::from(FILE))
    }

    /// Reads the last 200 from the file, once.
    fn load(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Ok(text) = std::fs::read_to_string(self.path()) else {
            return;
        };
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if let Some(until) = v["read_until"].as_f64() {
                for r in self.queue.iter_mut().filter(|r| r.at <= until) {
                    r.read = true;
                }
                continue;
            }
            if let Some(until) = v["cleared_until"].as_f64() {
                self.queue.retain(|r| r.at > until);
                continue;
            }
            let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
            self.queue.push_back(Report {
                at: v["at"].as_f64().unwrap_or(0.0),
                bot: s("bot"),
                player: s("player"),
                place: s("place"),
                text: s("text"),
                read: false,
            });
            if self.queue.len() > KEEP {
                self.queue.pop_front();
            }
        }
    }

    fn append(&self, line: &serde_json::Value) {
        let path = self.path();
        let wrote = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut f| writeln!(f, "{line}"));
        if let Err(e) = wrote {
            log::warn!("AI Players: could not write {}: {e}", path.display());
        }
    }

    /// How many are unread.
    #[must_use]
    pub fn unread(&mut self) -> usize {
        self.load();
        self.queue.iter().filter(|r| !r.read).count()
    }

    /// The unread ones (or the last ones, with `all`), at most 20, newest last; marked read.
    pub fn take(&mut self, all: bool) -> Vec<Report> {
        self.load();
        let picked: Vec<Report> = self
            .queue
            .iter()
            .filter(|r| all || !r.read)
            .cloned()
            .collect();
        let shown = picked[picked.len().saturating_sub(20)..].to_vec();
        if let Some(newest) = self.queue.back().map(|r| r.at) {
            if self.queue.iter().any(|r| !r.read) {
                for r in &mut self.queue {
                    r.read = true;
                }
                self.append(&serde_json::json!({ "read_until": newest }));
            }
        }
        shown
    }

    /// Empties the queue (the file keeps them).
    pub fn clear(&mut self) {
        self.load();
        if let Some(newest) = self.queue.back().map(|r| r.at) {
            self.append(&serde_json::json!({ "cleared_until": newest }));
        }
        self.queue.clear();
    }
}

/// One line of a report, for admins.
#[must_use]
pub fn line(r: &Report) -> String {
    format!(
        "{} at {}: {} via {}: {}",
        stamp(r.at),
        r.place,
        r.player,
        r.bot,
        r.text
    )
}

/// Unix seconds as `YYYY-MM-DD HH:MM UTC`.
#[must_use]
pub fn stamp(unix: f64) -> String {
    #[allow(clippy::cast_possible_truncation)]
    let secs = unix.max(0.0) as i64;
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil from days (H. Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rest / 3600,
        rest % 3600 / 60
    )
}

/// Where `whom` stands: map coordinates outdoors, the cell indoors.
fn place(w: &World, whom: ObjectGuid) -> String {
    let Some(at) = w.objects.get(whom).and_then(|o| o.location()) else {
        return "unknown".to_owned();
    };
    if at.indoors() {
        return format!("cell {:#010X}", at.landblock_id().raw());
    }
    let (ns, ew) = super::map_coords(&at);
    let (n, e) = (
        if ns >= 0.0 { 'N' } else { 'S' },
        if ew >= 0.0 { 'E' } else { 'W' },
    );
    format!("{:.1}{n} {:.1}{e}", ns.abs(), ew.abs())
}

/// Files a report; answers whether it was kept (not past a limit or a repeat).
fn file(w: &mut World, bot: String, player: String, place: String, text: &str) -> bool {
    let text: String = super::chat::clean_speech(text)
        .chars()
        .take(LONGEST)
        .collect();
    if text.is_empty() {
        return false;
    }
    let at = w.now.unix_time;
    let r = &mut w.ai_players.reports;
    r.load();
    r.recent.retain(|(_, t, _)| at - *t < REPEAT_AFTER);
    let mine: Vec<&(String, f64, String)> =
        r.recent.iter().filter(|(p, _, _)| *p == player).collect();
    let repeat = mine.iter().any(|(_, _, t)| *t == text);
    let many = mine.iter().filter(|(_, t, _)| at - *t < PER_WINDOW).count() >= PER_PLAYER;
    if repeat || (many && player != "server") {
        return false;
    }
    r.recent.push((player.clone(), at, text.clone()));
    let report = Report {
        at,
        bot,
        player,
        place,
        text,
        read: false,
    };
    r.append(&serde_json::json!({
        "at": report.at,
        "bot": report.bot,
        "player": report.player,
        "place": report.place,
        "text": report.text,
    }));
    let notice = format!(
        "[AI Player report] {} via {}: {}",
        report.player, report.bot, report.text
    );
    r.queue.push_back(report);
    while r.queue.len() > KEEP {
        r.queue.pop_front();
    }
    tell_admins(w, &notice);
    true
}

/// Every admin online gets `text` as a system line.
fn tell_admins(w: &mut World, text: &str) {
    let admins: Vec<_> = crate::managers::player_manager::get_all_online(w)
        .into_iter()
        .filter_map(|g| crate::managers::player_manager::player_session(w, g))
        .filter(|s| {
            w.sessions
                .get(*s)
                .is_some_and(|d| d.access_level == AccessLevel::Admin)
        })
        .collect();
    for s in admins {
        crate::network::chat_packet::send_server_message(w, Some(s), text, ChatMessageType::System);
    }
}

/// AI Player `id` files `text` for real player `player`.
pub fn by_player(w: &mut World, id: u32, player: ObjectGuid, text: &str) {
    let bot = crate::world_objects::player::player_name(w, ObjectGuid::new(id)).unwrap_or_default();
    let whom = crate::world_objects::player::player_name(w, player).unwrap_or_default();
    let place = place(w, player);
    if file(w, bot, whom, place, text) {
        let whom = journal::who(w, player);
        journal::note(w, id, Event::Reported { whom });
    }
}

/// The server files `text` for `cause`, once a UTC day.
pub fn by_server(w: &mut World, cause: &'static str, text: &str) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let today = (w.now.unix_time / 86_400.0) as u64;
    if w.ai_players.reports.server_days.get(cause) == Some(&today) {
        return;
    }
    w.ai_players.reports.server_days.insert(cause, today);
    file(
        w,
        "the server".to_owned(),
        "server".to_owned(),
        "-".to_owned(),
        text,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_is_a_utc_date_and_time() {
        assert_eq!(stamp(0.0), "1970-01-01 00:00 UTC");
        assert_eq!(stamp(1_763_215_380.0), "2025-11-15 14:03 UTC");
    }
}
