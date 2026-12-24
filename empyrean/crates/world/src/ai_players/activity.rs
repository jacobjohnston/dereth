//! The AI Players' verbose log (`[verbose_log] ai_players`), for analysis: what each one is doing,
//! a line when that changes and one for every AI Player each minute, and its conversations (what
//! it heard, what Claude was asked and answered, what it said and did). Written only to its own
//! file, never the console, by the file's own thread; off unless [`open`]ed.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::OnceLock;

use empyrean_common::clock::{Clock, SystemClock};
use empyrean_common::log_file::{LogFile, LogFileOptions};
use empyrean_entity::ObjectGuid;

use super::{Bot, Stage};
use crate::World;

/// Seconds between looks at what each AI Player is doing, and between snapshots of them all.
const LOOK_EVERY: f64 = 1.0;
const SNAPSHOT_EVERY: f64 = 60.0;

static FILE: OnceLock<LogFile> = OnceLock::new();

/// Where the log is between looks: each AI Player's last activity, and when to look next.
#[derive(Debug, Default)]
pub struct Watch {
    last: HashMap<u32, String>,
    next_look: f64,
    next_snapshot: f64,
}

/// Starts the log at `path`, appending (its folder made if missing), kept as `options` says.
///
/// # Errors
/// When the file cannot be opened.
pub fn open(path: &Path, options: LogFileOptions) -> std::io::Result<()> {
    let file = LogFile::open(path, options)?;
    let _ = FILE.set(file);
    Ok(())
}

/// Whether the log is on.
#[must_use]
pub fn on() -> bool {
    FILE.get().is_some()
}

/// Waits until every line so far is in the file.
pub fn flush() {
    if let Some(file) = FILE.get() {
        file.flush();
    }
}

/// Writes every line so far and stops the log's thread (at shutdown).
pub fn close() {
    if let Some(file) = FILE.get() {
        file.close();
    }
}

fn write(line: &str) {
    if let Some(file) = FILE.get() {
        let time = SystemClock::new()
            .utc_now()
            .format("yyyy-MM-dd HH:mm:ss.fff");
        file.write_line(format!("{time} {line}"));
    }
}

/// AI Player `id`'s name and id, as each line starts.
fn who(w: &World, id: u32) -> String {
    let name = super::name_of(w, ObjectGuid::new(id))
        .unwrap_or_default()
        .trim_start_matches(super::MARKER)
        .to_owned();
    format!("{name} [{id:#x}]")
}

/// A line about AI Player `id`: `what` happened, `text` its detail. Several lines of `text` are
/// indented under the first.
pub fn note(w: &World, id: u32, what: &str, text: &str) {
    if !on() {
        return;
    }
    let text = text.trim_end().replace('\n', "\n    ");
    write(&format!("{} {what}: {text}", who(w, id)));
}

/// What AI Player `b` is doing, without its counts (so a fight's every swing is not a change).
fn doing(w: &World, b: &Bot) -> String {
    let name = |g: ObjectGuid| super::name_of(w, g).unwrap_or_else(|| format!("{g}"));
    match b.stage {
        Stage::Entering { .. } => return "logging in".to_owned(),
        Stage::Teleporting { .. } => return "in portal space".to_owned(),
        Stage::LoggingOut => return "logging out".to_owned(),
        Stage::InWorld => {}
    }
    let mut out: Vec<String> = Vec::new();
    if b.advocate {
        out.push(format!("Advocate of {}", super::towns::get(w, b.town).name));
    }
    if let Some(f) = &b.fellow {
        out.push(format!(
            "following {} ({})",
            name(f.follow),
            f.stance.as_str()
        ));
        if let Some(t) = f.fight.target {
            out.push(format!("fighting {}", name(t)));
        }
    }
    if let Some(h) = &b.hunt {
        let (ns, ew) = super::hunt::map_centre(h.ground);
        out.push(format!(
            "hunting at {:.1}{} {:.1}{}",
            ns.abs(),
            if ns < 0.0 { 'S' } else { 'N' },
            ew.abs(),
            if ew < 0.0 { 'W' } else { 'E' }
        ));
        if let Some(t) = h.target {
            out.push(format!("fighting {}", name(t)));
        }
    }
    if b.selfbuff.is_some() {
        out.push("buffing itself".to_owned());
    }
    if let Some(x) = &b.buffing {
        out.push(format!("buffing {}", name(x.target)));
    }
    if b.trade.is_some() {
        out.push("trading".to_owned());
    }
    if let Some(e) = &b.errand {
        out.push(format!("on an errand ({e:?})"));
    }
    if b.sitting {
        out.push("sitting".to_owned());
    }
    if b.walk.is_some() {
        out.push("walking".to_owned());
    }
    if out.is_empty() {
        out.push(format!("idle in {}", super::towns::get(w, b.town).name));
    }
    out.join(", ")
}

/// AI Player `id`'s level, place and vitals, for a snapshot.
fn state(w: &mut World, id: u32) -> String {
    let g = ObjectGuid::new(id);
    let mut out = String::new();
    if let Some(o) = w.objects.get(g) {
        let _ = write!(out, "level {}", o.level().unwrap_or(0));
        if let Some(at) = o.location() {
            let (ns, ew) = super::map_coords(&at);
            let _ = write!(
                out,
                ", at {:.1}{} {:.1}{} ({:#010x}{})",
                ns.abs(),
                if ns < 0.0 { 'S' } else { 'N' },
                ew.abs(),
                if ew < 0.0 { 'W' } else { 'E' },
                at.landblock_id().raw(),
                if at.indoors() { ", indoors" } else { "" }
            );
        }
    }
    let [health, stamina, mana] = super::situation::vitals(w, g);
    let _ = write!(out, ", health {health}%, stamina {stamina}%, mana {mana}%");
    out
}

/// Each second, a line for each AI Player whose activity changed; each minute, every AI Player's.
pub fn tick(w: &mut World, now: f64) {
    if !on() || now < w.ai_players.activity.next_look {
        return;
    }
    w.ai_players.activity.next_look = now + LOOK_EVERY;
    let snapshot = now >= w.ai_players.activity.next_snapshot;
    if snapshot {
        w.ai_players.activity.next_snapshot = now + SNAPSHOT_EVERY;
    }
    let now_doing: Vec<(u32, String)> = w
        .ai_players
        .bots
        .iter()
        .map(|(id, b)| (*id, doing(w, b)))
        .collect();
    if snapshot {
        write(&format!("snapshot: {} AI Players", now_doing.len()));
    }
    for (id, d) in &now_doing {
        let changed = w.ai_players.activity.last.get(id) != Some(d);
        if snapshot {
            let s = state(w, *id);
            note(w, *id, "now", &format!("{d} | {s}"));
        } else if changed {
            note(w, *id, "doing", d);
        }
        if changed {
            w.ai_players.activity.last.insert(*id, d.clone());
        }
    }
    w.ai_players
        .activity
        .last
        .retain(|id, _| now_doing.iter().any(|(i, _)| i == id));
}
