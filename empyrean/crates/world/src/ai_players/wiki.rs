//! The wiki knowledge base (`[ai_chat] wiki_dir`, built by the export's `tools/build_kb.py`):
//! passages the server finds for an Advocate's question, each town's quests and dungeons, and
//! every quest by level with where it starts, for `find_quests`.
//! Loaded on its own thread at first need; until then it is as if off.

use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::Path;
use std::sync::{mpsc, Arc};

use dereth_primitives::era::EraId;
use dereth_primitives::num::math as m;
use serde::Deserialize;

use crate::World;

/// Passages added to one question, and their characters in all.
pub const MOST_PASSAGES: usize = 3;
pub const MOST_CHARS: usize = 2200;
/// How much a title or alias term counts over a body term.
const TITLE_WEIGHT: u16 = 3;
/// The most words of a title looked for in a question.
const MOST_TITLE_WORDS: usize = 6;
/// BM25 constants.
const K1: f64 = 1.2;
const B: f64 = 0.75;
/// The lowest score kept, and the share of the best one.
const FLOOR: f64 = 6.0;
const OF_BEST: f64 = 0.35;
/// Passages in a full knowledge base, which `FLOOR` is set for.
const FULL_SIZE: f64 = 90_000.0;
/// Entries kept per town list.
const MOST_QUESTS: usize = 30;
const MOST_DUNGEONS: usize = 20;
/// Quests `find_quests` names.
const MOST_FOUND: usize = 12;
/// Kilometres away that count as much against a quest as being far below the level, and
/// kilometres in a map unit.
const FAR_KM: f64 = 20.0;
const KM_PER_UNIT: f64 = 0.24;

const STOP: &[&str] = &[
    "a", "about", "an", "and", "any", "are", "as", "at", "be", "can", "could", "do", "does", "for",
    "from", "get", "go", "have", "how", "i", "if", "in", "into", "is", "it", "its", "know", "me",
    "my", "of", "on", "or", "please", "should", "so", "some", "tell", "that", "the", "there",
    "this", "to", "was", "what", "when", "where", "which", "who", "why", "will", "with", "would",
    "you", "your",
];

/// One passage of the knowledge base.
#[derive(Debug)]
pub struct Passage {
    pub id: u32,
    pub title: Arc<str>,
    pub section: Box<str>,
    pub text: Box<str>,
}

/// A quest that starts in a town.
#[derive(Debug, Clone, Deserialize)]
pub struct Quest {
    pub title: String,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub max_xp: Option<i64>,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub era: String,
}

/// A dungeon near a town.
#[derive(Debug, Clone, Deserialize)]
pub struct Dungeon {
    pub title: String,
    #[serde(default)]
    pub coordinates: String,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub era: String,
}

/// A quest in the level index: the town it starts in, where that is (map coordinates, north and
/// east) and the least level it asks, when known.
#[derive(Debug, Clone)]
pub struct Listed {
    pub quest: Quest,
    pub town: String,
    pub at: Option<(f64, f64)>,
    pub min: Option<i32>,
}

/// A town's lists in `towns.json`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Town {
    #[serde(default)]
    pub quests: Vec<Quest>,
    #[serde(default)]
    pub dungeons: Vec<Dungeon>,
}

#[derive(Deserialize)]
struct Line {
    #[serde(default)]
    id: u32,
    title: String,
    #[serde(default)]
    section: String,
    #[serde(default)]
    era: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    aliases: Vec<String>,
    text: String,
}

/// The passages of the world's era and their BM25 index.
pub struct Index {
    pub passages: Vec<Passage>,
    terms: HashMap<Box<str>, Vec<(u32, u16)>>,
    lengths: Vec<u32>,
    average: f64,
    pub towns: HashMap<String, Town>,
    /// Every quest of the era, by least level (those with none last).
    pub by_level: Vec<Listed>,
    /// Every page's title and alias, as its tokens joined by spaces.
    titles: HashSet<Box<str>>,
    /// Bytes held, roughly.
    pub bytes: usize,
}

impl std::fmt::Debug for Index {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Index({} passages)", self.passages.len())
    }
}

/// Where the knowledge base stands.
#[derive(Debug, Default)]
pub enum Wiki {
    #[default]
    Idle,
    Loading(mpsc::Receiver<Result<Index, String>>),
    Ready(Arc<Index>),
    Off,
}

/// Whether a passage of era `era` belongs in a world of era `world`.
#[must_use]
pub fn allowed(era: &str, world: EraId) -> bool {
    match era {
        "launch" | "any" | "" => true,
        "2005" => world >= EraId::Infiltration,
        _ => world >= EraId::Eor,
    }
}

/// Lowercase alphanumeric words, apostrophes kept inside them, a trailing `'s` dropped, stop
/// words dropped.
#[must_use]
/// A plural word as its singular, so "scarabs" finds "Scarab": `-ies` as `-y`, a last `s` dropped
/// (not from `-ss`, `-us` or `-is`, nor a word of three letters).
fn singular(w: &str) -> String {
    if w.len() > 4 && w.ends_with("ies") {
        return format!("{}y", &w[..w.len() - 3]);
    }
    if w.len() > 3 && w.ends_with('s') && !["ss", "us", "is"].iter().any(|e| w.ends_with(e)) {
        return w[..w.len() - 1].to_owned();
    }
    w.to_owned()
}

pub fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut push = |cur: &mut String| {
        let w = cur.trim_matches('\'');
        let w = w.strip_suffix("'s").unwrap_or(w);
        if !w.is_empty() && !STOP.contains(&w) {
            out.push(singular(w));
        }
        cur.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() {
            cur.extend(c.to_lowercase());
        } else if (c == '\'' || c == '\u{2019}') && !cur.is_empty() {
            cur.push('\'');
        } else {
            push(&mut cur);
        }
    }
    push(&mut cur);
    out
}

impl Index {
    /// Builds the index from `passages.jsonl` lines, keeping those of era `world`.
    pub fn build(lines: impl BufRead, towns: HashMap<String, Town>, world: EraId) -> Self {
        let mut passages = Vec::new();
        let mut terms: HashMap<Box<str>, Vec<(u32, u16)>> = HashMap::new();
        let mut lengths = Vec::new();
        let mut title: Arc<str> = Arc::from("");
        let mut title_terms: Vec<String> = Vec::new();
        let mut titles: HashSet<Box<str>> = HashSet::new();
        let mut bytes = 0;
        let mut town_at: HashMap<String, (f64, f64)> = HashMap::new();
        for line in lines.lines().map_while(Result::ok) {
            let Ok(p) = serde_json::from_str::<Line>(&line) else {
                continue;
            };
            if !allowed(&p.era, world) {
                continue;
            }
            if p.kind == "town" && towns.contains_key(&p.title) && !town_at.contains_key(&p.title) {
                if let Some(c) = town_coordinates(&p.title, &p.section, &p.text) {
                    town_at.insert(p.title.clone(), c);
                }
            }
            if *title != *p.title {
                title = Arc::from(p.title.as_str());
                bytes += title.len();
                for t in std::iter::once(&p.title).chain(&p.aliases) {
                    let words = tokens(t);
                    if !words.is_empty() {
                        titles.insert(words.join(" ").into_boxed_str());
                    }
                }
                let mut seen = HashSet::new();
                title_terms = std::iter::once(&p.title)
                    .chain(&p.aliases)
                    .flat_map(|t| tokens(t))
                    .filter(|t| seen.insert(t.clone()))
                    .collect();
            }
            #[allow(clippy::cast_possible_truncation)]
            let doc = passages.len() as u32;
            let mut counts: HashMap<String, u16> = HashMap::new();
            let body = tokens(&format!("{} {}", p.section, p.text));
            let mut length = body.len();
            for t in body {
                let n = counts.entry(t).or_insert(0);
                *n = n.saturating_add(1);
            }
            for t in &title_terms {
                let n = counts.entry(t.clone()).or_insert(0);
                *n = n.saturating_add(TITLE_WEIGHT);
                length += usize::from(TITLE_WEIGHT);
            }
            for (t, n) in counts {
                if let Some(list) = terms.get_mut(t.as_str()) {
                    list.push((doc, n));
                } else {
                    bytes += t.len() + 48;
                    terms.insert(t.into_boxed_str(), vec![(doc, n)]);
                }
                bytes += 8;
            }
            #[allow(clippy::cast_possible_truncation)]
            lengths.push(length as u32);
            bytes += p.section.len() + p.text.len() + 48;
            passages.push(Passage {
                id: p.id,
                title: Arc::clone(&title),
                section: p.section.into_boxed_str(),
                text: p.text.into_boxed_str(),
            });
        }
        #[allow(clippy::cast_precision_loss)]
        let average = if lengths.is_empty() {
            1.0
        } else {
            lengths.iter().map(|l| f64::from(*l)).sum::<f64>() / lengths.len() as f64
        };
        let towns: HashMap<String, Town> = towns
            .into_iter()
            .map(|(name, t)| {
                let quests = t
                    .quests
                    .into_iter()
                    .filter(|q| allowed(&q.era, world))
                    .collect();
                let dungeons = t
                    .dungeons
                    .into_iter()
                    .filter(|d| allowed(&d.era, world))
                    .collect();
                (name, Town { quests, dungeons })
            })
            .collect();
        let mut by_level: Vec<Listed> = towns
            .iter()
            .flat_map(|(name, t)| {
                let at = super::towns::TOWNS
                    .iter()
                    .find(|x| x.name.eq_ignore_ascii_case(name))
                    .map(|x| (x.ns, x.ew))
                    .or_else(|| town_at.get(name).copied());
                t.quests.iter().map(move |q| Listed {
                    quest: q.clone(),
                    town: name.clone(),
                    at,
                    min: min_level(&q.level),
                })
            })
            .collect();
        by_level.sort_by(|a, b| {
            a.min
                .unwrap_or(i32::MAX)
                .cmp(&b.min.unwrap_or(i32::MAX))
                .then_with(|| a.quest.title.cmp(&b.quest.title))
        });
        Self {
            passages,
            terms,
            lengths,
            average,
            towns,
            by_level,
            titles,
            bytes,
        }
    }

    /// Whether `text` names a page: its title or an alias, words in a row.
    #[must_use]
    pub fn names_a_page(&self, text: &str) -> bool {
        let words = tokens(text);
        (1..=MOST_TITLE_WORDS).any(|n| {
            words
                .windows(n)
                .any(|run| self.titles.contains(run.join(" ").as_str()))
        })
    }

    /// The best passages for `query`, at most `k`, above the score floor, best first.
    #[must_use]
    pub fn search(&self, query: &str, k: usize) -> Vec<(&Passage, f64)> {
        let mut words = tokens(query);
        words.sort();
        words.dedup();
        #[allow(clippy::cast_precision_loss)]
        let n = self.passages.len() as f64;
        let mut scores: HashMap<u32, f64> = HashMap::new();
        for w in &words {
            let Some(list) = self.terms.get(w.as_str()) else {
                continue;
            };
            #[allow(clippy::cast_precision_loss)]
            let df = list.len() as f64;
            let idf = m::log(1.0 + (n - df + 0.5) / (df + 0.5));
            for &(doc, tf) in list {
                let tf = f64::from(tf);
                let len = f64::from(self.lengths[doc as usize]);
                let s = idf * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * len / self.average));
                *scores.entry(doc).or_insert(0.0) += s;
            }
        }
        let mut best: Vec<(u32, f64)> = scores.into_iter().collect();
        best.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        best.truncate(64);
        // A page the question names in full counts more, its facts line most.
        for (doc, s) in &mut best {
            let p = &self.passages[*doc as usize];
            let title = tokens(&p.title);
            if !title.is_empty() && title.iter().all(|t| words.contains(t)) {
                *s *= if p.section.is_empty() { 1.6 } else { 1.4 };
            }
        }
        best.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let top = best.first().map_or(0.0, |b| b.1);
        // The floor is for a full-sized base; a small one's idf runs lower.
        let floor = FLOOR * m::log(1.0 + n) / m::log(1.0 + FULL_SIZE);
        best.into_iter()
            .take_while(|(_, s)| *s >= floor && *s >= top * OF_BEST)
            .take(k)
            .map(|(doc, s)| (&self.passages[doc as usize], s))
            .collect()
    }

    /// Where town `name` is (map coordinates, north and east), matched without regard to case.
    #[must_use]
    pub fn town_at(&self, name: &str) -> Option<(f64, f64)> {
        let name = name.trim();
        super::towns::TOWNS
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
            .map(|t| (t.ns, t.ew))
            .or_else(|| {
                self.by_level
                    .iter()
                    .find(|q| q.town.eq_ignore_ascii_case(name))
                    .and_then(|q| q.at)
            })
    }

    /// The quests for a character of `level` at `at`, leaving out those `done` says it has done:
    /// only those it is level for, the best fit first (near its level and near it), each with
    /// how many kilometres off it starts.
    #[must_use]
    pub fn quests_for(
        &self,
        level: i32,
        at: Option<(f64, f64)>,
        done: impl Fn(&str) -> bool,
        k: usize,
    ) -> Vec<(&Listed, Option<f64>)> {
        let mut fits: Vec<(&Listed, Option<f64>, f64)> = self
            .by_level
            .iter()
            .filter(|q| q.min.is_none_or(|m| m <= level) && !done(&q.quest.title))
            .map(|q| {
                let km = at
                    .zip(q.at)
                    .map(|(a, b)| m::hypot(a.0 - b.0, a.1 - b.1) * KM_PER_UNIT);
                let below = q
                    .min
                    .map_or(0.6, |m| f64::from(level - m) / f64::from(level.max(10)));
                let far = km.map_or(1.0, |d| d / FAR_KM);
                (q, km, below + far)
            })
            .collect();
        fits.sort_by(|a, b| a.2.total_cmp(&b.2));
        fits.into_iter().take(k).map(|(q, km, _)| (q, km)).collect()
    }

    /// Town `name`'s lists, matched without regard to case.
    #[must_use]
    pub fn town(&self, name: &str) -> Option<&Town> {
        self.towns.get(name).or_else(|| {
            self.towns
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, t)| t)
        })
    }
}

/// Reads `passages.jsonl` and `towns.json` in `dir` for a world of era `world`.
pub fn load(dir: &Path, world: EraId) -> Result<Index, String> {
    let file = std::fs::File::open(dir.join("passages.jsonl"))
        .map_err(|e| format!("{}: {e}", dir.join("passages.jsonl").display()))?;
    let towns = std::fs::read_to_string(dir.join("towns.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Ok(Index::build(std::io::BufReader::new(file), towns, world))
}

fn dir(w: &World) -> String {
    w.ai_players.wiki_dir_override.clone().unwrap_or_else(|| {
        empyrean_common::config_manager::ConfigManager::try_config()
            .map(|c| c.ai_chat.wiki_dir.clone())
            .unwrap_or_default()
    })
}

/// The knowledge base if already loaded; never starts loading it.
#[must_use]
pub fn ready(w: &World) -> Option<Arc<Index>> {
    match &w.ai_players.wiki {
        Wiki::Ready(i) => Some(Arc::clone(i)),
        _ => None,
    }
}

/// The knowledge base once loaded; the first call starts loading it.
pub fn get(w: &mut World) -> Option<Arc<Index>> {
    match &w.ai_players.wiki {
        Wiki::Ready(i) => return Some(Arc::clone(i)),
        Wiki::Off => return None,
        Wiki::Loading(rx) => {
            return match rx.try_recv() {
                Ok(Ok(i)) => {
                    let i = Arc::new(i);
                    w.ai_players.wiki = Wiki::Ready(Arc::clone(&i));
                    Some(i)
                }
                Ok(Err(why)) => {
                    log::warn!("AI chat: the wiki knowledge base did not load: {why}");
                    w.ai_players.wiki = Wiki::Off;
                    None
                }
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    w.ai_players.wiki = Wiki::Off;
                    None
                }
            };
        }
        Wiki::Idle => {}
    }
    let dir = dir(w);
    if dir.trim().is_empty() {
        w.ai_players.wiki = Wiki::Off;
        return None;
    }
    let era = w.era.id;
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("ai-wiki".to_owned())
        .spawn(move || {
            let started = std::time::Instant::now();
            let index = load(Path::new(&dir), era);
            if let Ok(i) = &index {
                log::info!(
                    "AI chat: wiki knowledge base: {} passages, about {} MB, loaded in {:.1} s",
                    i.passages.len(),
                    i.bytes / 1_000_000,
                    started.elapsed().as_secs_f64()
                );
            }
            let _ = tx.send(index);
        });
    w.ai_players.wiki = if spawned.is_ok() {
        Wiki::Loading(rx)
    } else {
        Wiki::Off
    };
    None
}

/// Waits up to `limit` for the knowledge base (tests).
pub fn wait(w: &mut World, limit: std::time::Duration) -> bool {
    let started = std::time::Instant::now();
    loop {
        if get(w).is_some() {
            return true;
        }
        if matches!(w.ai_players.wiki, Wiki::Off) || started.elapsed() > limit {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Whether `said` asks something: three words or more, or a question mark.
#[must_use]
pub fn is_question(said: &str) -> bool {
    said.contains('?') || said.split_whitespace().count() >= 3
}

/// The `wiki` section for question `said` (`before`, the speaker's previous line, helps a short
/// one), leaving out passages `sent`: the text and the passages' ids. Only for a question naming
/// a page; Claude looks up the rest itself (`look_up`).
pub fn section(
    w: &mut World,
    said: &str,
    before: Option<&str>,
    sent: &[u32],
) -> Option<(String, Vec<u32>)> {
    if !is_question(said) {
        return None;
    }
    let index = get(w)?;
    let query = match before {
        Some(b) if said.split_whitespace().count() < 5 => format!("{b} {said}"),
        _ => said.to_owned(),
    };
    if !index.names_a_page(&query) {
        return None;
    }
    found(&index, &query, sent)
}

/// The passages for `query` not among `sent`, as the `wiki` section's text, and their ids.
#[must_use]
pub fn found(index: &Index, query: &str, sent: &[u32]) -> Option<(String, Vec<u32>)> {
    let mut out = Vec::new();
    let mut ids = Vec::new();
    let mut used = 0;
    for (p, _) in index.search(query, 12) {
        if out.len() >= MOST_PASSAGES {
            break;
        }
        if sent.contains(&p.id) {
            continue;
        }
        let head = if p.section.is_empty() {
            format!("[{}]", p.title)
        } else {
            format!("[{} - {}]", p.title, p.section)
        };
        let entry = format!("{head} {}", p.text.replace('\n', " / "));
        let n = entry.chars().count();
        if used + n > MOST_CHARS {
            continue;
        }
        used += n + 1;
        out.push(entry);
        ids.push(p.id);
    }
    (!out.is_empty()).then(|| (out.join(" "), ids))
}

/// The `find_quests` answer: the quests for `level` at `at` (`place` says where), `done` left out.
#[must_use]
pub fn quests_text(
    index: &Index,
    level: i32,
    at: Option<(f64, f64)>,
    place: &str,
    done: impl Fn(&str) -> bool,
) -> String {
    let found = index.quests_for(level, at, done, MOST_FOUND);
    if found.is_empty() {
        return format!("quests for level {level} {place}: none known");
    }
    let lines: Vec<String> = found
        .iter()
        .map(|(q, km)| {
            let mut bits = vec![match km {
                Some(d) if *d < 1.0 => format!("from {}, under 1 km", q.town),
                Some(d) => format!("from {}, {d:.0} km", q.town),
                None => format!("from {}", q.town),
            }];
            if !q.quest.level.is_empty() {
                bits.push(format!("level {}", q.quest.level));
            }
            if let Some(xp) = q.quest.max_xp.filter(|x| *x > 0) {
                bits.push(format!("{} xp", grouped(xp)));
            }
            if !q.quest.kind.is_empty() {
                bits.push(q.quest.kind.clone());
            }
            format!("{} ({})", q.quest.title, bits.join("; "))
        })
        .collect();
    format!(
        "quests for level {level} {place}, best fit first (near the level and near): {}",
        lines.join("; ")
    )
}

/// The least level in a quest's `level` text: its first number, 1 for `None`.
fn min_level(text: &str) -> Option<i32> {
    let t = text.trim();
    if t.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("none")) {
        return Some(1);
    }
    let digits: String = t
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Every map coordinate in `text` (`42.1N, 33.6E`), as where it starts and north and east.
fn coordinates(text: &str) -> Vec<(usize, (f64, f64))> {
    fn number(s: &str) -> Option<(f64, usize)> {
        let n = s
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(s.len());
        Some((s[..n].parse().ok()?, n))
    }
    fn half(s: &str, signs: [char; 2]) -> Option<(f64, usize)> {
        let (v, n) = number(s)?;
        let rest = &s[n..];
        let gap = rest.len() - rest.trim_start().len();
        let mut chars = rest[gap..].chars();
        let c = chars.next()?;
        if chars.next().is_some_and(char::is_alphanumeric) {
            return None;
        }
        let sign = if c == signs[0] {
            1.0
        } else if c == signs[1] {
            -1.0
        } else {
            return None;
        };
        Some((sign * v, n + gap + 1))
    }
    let mut out = Vec::new();
    for (i, c) in text.char_indices() {
        let starts = c.is_ascii_digit()
            && !text[..i]
                .chars()
                .next_back()
                .is_some_and(|b| b.is_ascii_digit() || b == '.');
        if !starts {
            continue;
        }
        let Some((ns, n)) = half(&text[i..], ['N', 'S']) else {
            continue;
        };
        let rest = &text[i + n..];
        let skip = rest.len() - rest.trim_start_matches([',', ';', ' ']).len();
        if let Some((ew, _)) = half(&rest[skip..], ['E', 'W']) {
            out.push((i, (ns, ew)));
        }
    }
    out
}

/// Where town `name`'s page puts it: coordinates opening the page or after its own name,
/// `Coordinates:`, `located ... at`, `town at` or `around`, or in its Lifestones section.
fn town_coordinates(name: &str, section: &str, text: &str) -> Option<(f64, f64)> {
    let name = name.to_lowercase();
    coordinates(text).into_iter().find_map(|(i, c)| {
        let mut from = i.saturating_sub(90);
        while !text.is_char_boundary(from) {
            from += 1;
        }
        let before = text[from..i].to_lowercase();
        let b = before.trim_end();
        let tied = text[..i].trim().is_empty()
            || b.trim_end_matches([',', ':']).ends_with(&name)
            || b.ends_with("coordinates:")
            || b.ends_with("town at")
            || b.ends_with("around")
            || (b.ends_with(" at") && b.contains("located"))
            || section.contains("Lifestones");
        tied.then_some(c)
    })
}

/// Town `name`'s quests and dungeons for its Advocate's briefing; empty when the knowledge base
/// has none.
#[must_use]
pub fn town_text(index: &Index, name: &str) -> String {
    use std::fmt::Write as _;
    let Some(t) = index.town(name) else {
        return String::new();
    };
    let mut s = String::new();
    if !t.quests.is_empty() {
        s.push_str("\n## Quests that start here, by level (level, most experience, type)\n");
        let mut quests: Vec<&Quest> = t.quests.iter().collect();
        quests.sort_by_key(|q| (min_level(&q.level).unwrap_or(i32::MAX), q.title.clone()));
        for q in quests.into_iter().take(MOST_QUESTS) {
            let mut bits = Vec::new();
            if !q.level.is_empty() {
                bits.push(format!("level {}", q.level));
            }
            if let Some(xp) = q.max_xp.filter(|x| *x > 0) {
                bits.push(format!("{} xp", grouped(xp)));
            }
            if !q.kind.is_empty() {
                bits.push(q.kind.clone());
            }
            let _ = writeln!(s, "- {}: {}", q.title, bits.join("; "));
        }
    }
    if !t.dungeons.is_empty() {
        s.push_str("\n## Dungeons near here (coordinates, level limits)\n");
        for d in t.dungeons.iter().take(MOST_DUNGEONS) {
            let mut bits = vec![d.coordinates.clone()];
            if !d.level.is_empty() {
                bits.push(format!("levels {}", d.level));
            }
            let _ = writeln!(s, "- {}: {}", d.title, bits.join("; "));
        }
    }
    s
}

fn grouped(n: i64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"{"id":0,"title":"Holtburg Redoubt","section":"","kind":"dungeon","era":"launch","aliases":["Redoubt"],"text":"Dungeon. Coordinates: 40.4N, 34.4E; Nearest Town: Holtburg; Level Restrictions: 1 - 20"}
{"id":1,"title":"Holtburg","section":"History","kind":"town","era":"launch","aliases":[],"text":"Holtburg was one of the first Aluvian villages. A redoubt was raised to the west against drudges."}
{"id":2,"title":"Sturdy Iron Key","section":"","kind":"item","era":"2005","aliases":[],"text":"Key. Dropped by most mid-level creatures; opens many chests."}
{"id":3,"title":"Olthoi Spire","section":"","kind":"dungeon","era":"eor","aliases":[],"text":"Dungeon. A later Olthoi hive with many drudges about."}
"#;

    fn index(era: EraId) -> Index {
        Index::build(FIXTURE.as_bytes(), HashMap::new(), era)
    }

    fn quest(title: &str, level: &str) -> Quest {
        Quest {
            title: title.into(),
            level: level.into(),
            max_xp: Some(1000),
            kind: "Solo".into(),
            era: "launch".into(),
        }
    }

    #[test]
    fn a_quest_s_least_level_is_its_first_number() {
        assert_eq!(min_level("40+"), Some(40));
        assert_eq!(min_level("Minor Stone: 40+; Major Stone: 70+"), Some(40));
        assert_eq!(min_level("1 - 19; 20 - 39"), Some(1));
        assert_eq!(min_level("None; (Aerlinthe: 40+)"), Some(1));
        assert_eq!(min_level("Varies"), None);
        assert_eq!(min_level(""), None);
    }

    #[test]
    fn a_town_s_coordinates_are_those_its_page_ties_to_it() {
        let c = |name, section, text| town_coordinates(name, section, text);
        assert_eq!(
            c(
                "Ayan Baqur",
                "",
                "Table Rows: Rossu Morta, 69.7N, 62.3W; Ayan Baqur, 59.9S, 87.9W"
            ),
            Some((-59.9, -87.9))
        );
        assert_eq!(
            c("Bluespire", "", "Rows: Holtburg, 39.5N, 75.3W. Bluespire is located on the south of Marae Lassel at 39.4N 75.4W"),
            Some((39.4, -75.4))
        );
        assert_eq!(c("Kor-Gursha", "", "67.4N, 30.5E"), Some((67.4, 30.5)));
        assert_eq!(
            c(
                "Neydisa Castle",
                "Points of Interest > Lifestones",
                "69.6N 17.6E"
            ),
            Some((69.6, 17.6))
        );
        assert_eq!(
            c(
                "Neydisa Castle",
                "",
                "a Gift Box on the floor at 69.7N, 17.6E"
            ),
            None
        );
        assert!(coordinates("40.4N4 or 12N 3Easy").is_empty());
    }

    #[test]
    fn quests_are_found_by_level_then_distance() {
        let lines = format!(
            "{FIXTURE}{}\n",
            r#"{"id":9,"title":"Stonehold","section":"","kind":"town","era":"launch","aliases":[],"text":"Table Rows: Town Network, Aluvian (North), Stonehold, 68.7N, 21.8W"}"#
        );
        let towns = HashMap::from([
            (
                "Holtburg".to_owned(),
                Town {
                    quests: vec![
                        quest("Near And Right", "40+"),
                        quest("Near And Easy", "5+"),
                        quest("Too Hard", "80+"),
                        quest("Done Already", "40+"),
                        quest("Unknown Level", ""),
                    ],
                    dungeons: Vec::new(),
                },
            ),
            (
                "Stonehold".to_owned(),
                Town {
                    quests: vec![quest("Far And Right", "40+")],
                    dungeons: Vec::new(),
                },
            ),
        ]);
        let i = Index::build(lines.as_bytes(), towns, EraId::Eor);
        let levels: Vec<Option<i32>> = i.by_level.iter().map(|q| q.min).collect();
        assert_eq!(
            levels,
            [Some(5), Some(40), Some(40), Some(40), Some(80), None]
        );
        assert_eq!(i.town_at("stonehold"), Some((68.7, -21.8)));

        let holtburg = i.town_at("Holtburg");
        let found = i.quests_for(45, holtburg, |t| t == "Done Already", 10);
        let titles: Vec<&str> = found.iter().map(|(q, _)| q.quest.title.as_str()).collect();
        assert_eq!(titles.first(), Some(&"Near And Right"));
        assert!(!titles.contains(&"Too Hard") && !titles.contains(&"Done Already"));
        let pos = |t: &str| titles.iter().position(|x| *x == t).expect(t);
        assert!(
            pos("Near And Right") < pos("Near And Easy"),
            "nearer the level"
        );
        assert!(pos("Near And Right") < pos("Far And Right"), "nearer");
        assert!(found.iter().all(|(_, km)| km.is_some()));

        let text = quests_text(&i, 45, holtburg, "near Holtburg", |_| false);
        assert!(
            text.starts_with("quests for level 45 near Holtburg"),
            "{text}"
        );
        assert!(
            text.contains("Near And Right (from Holtburg, under 1 km; level 40+; 1,000 xp; Solo)"),
            "{text}"
        );
    }

    #[test]
    fn tokens_keep_inner_apostrophes_and_drop_stop_words() {
        assert_eq!(
            tokens("Where is Worcer's Missing-Heirlooms? 'quoted' 40.4N"),
            ["worcer", "missing", "heirloom", "quoted", "40", "4n"]
        );
        assert_eq!(tokens("o'neil's"), ["o'neil"]);
        assert!(tokens("what is the").is_empty());
    }

    #[test]
    fn a_possessive_finds_the_bare_word() {
        assert_eq!(tokens("Worcer's"), tokens("worcer"));
        assert_eq!(tokens("Worcer\u{2019}s house"), ["worcer", "house"]);
    }

    #[test]
    fn a_plural_finds_the_singular() {
        assert_eq!(
            tokens("scarabs bodies glass lugians bus"),
            ["scarab", "body", "glass", "lugian", "bus"]
        );
        let i = index(EraId::Eor);
        assert_eq!(
            &*i.search("sturdy iron keys", 5)[0].0.title,
            "Sturdy Iron Key"
        );
    }

    #[test]
    fn only_a_question_naming_a_page_names_one() {
        let i = index(EraId::Eor);
        assert!(i.names_a_page("what is the Holtburg Redoubt?"));
        assert!(i.names_a_page("is the redoubt far?"), "an alias");
        assert!(!i.names_a_page("hey, what's up?"));
        assert!(!i.names_a_page("is it underground?"));
    }

    #[test]
    fn a_title_match_beats_a_body_match() {
        let i = index(EraId::Eor);
        let found = i.search("holtburg redoubt", 5);
        assert_eq!(&*found[0].0.title, "Holtburg Redoubt", "{found:?}");
        assert!(found[0].1 > found.get(1).map_or(0.0, |f| f.1));
        let found = i.search("sturdy iron key", 5);
        assert_eq!(&*found[0].0.title, "Sturdy Iron Key");
        assert!(i.search("nothing matches this", 5).is_empty());
    }

    #[test]
    fn a_later_era_s_passages_are_left_out() {
        let titles = |e| -> Vec<String> {
            index(e)
                .passages
                .iter()
                .map(|p| p.title.to_string())
                .collect()
        };
        assert_eq!(titles(EraId::Launch), ["Holtburg Redoubt", "Holtburg"]);
        assert_eq!(titles(EraId::Infiltration).len(), 3);
        assert_eq!(titles(EraId::Eor).len(), 4);
        assert!(index(EraId::Launch).search("sturdy iron key", 5).is_empty());
    }

    #[test]
    fn a_question_is_three_words_or_a_question_mark() {
        assert!(!is_question("hi"));
        assert!(!is_question("hello there"));
        assert!(is_question("redoubt?"));
        assert!(is_question("where is it"));
    }

    /// The real knowledge base from `EMPYREAN_WIKI_KB` (the export's `kb` directory).
    #[test]
    #[ignore = "needs the real knowledge base"]
    fn the_real_knowledge_base_finds_pages_by_name() {
        let dir = std::env::var("EMPYREAN_WIKI_KB").expect("EMPYREAN_WIKI_KB");
        let started = std::time::Instant::now();
        let i = load(Path::new(&dir), EraId::Eor).expect("loads");
        println!(
            "{} passages, about {} MB, loaded in {:.2} s",
            i.passages.len(),
            i.bytes / 1_000_000,
            started.elapsed().as_secs_f64()
        );
        for (q, title) in [
            ("sturdy iron key", "Sturdy Iron Key"),
            ("where is the holtburg redoubt?", "Holtburg Redoubt"),
            ("drudge skulker", "Drudge Skulker"),
        ] {
            let t = std::time::Instant::now();
            let found = i.search(q, 3);
            println!(
                "{q} in {:?}: {:?}",
                t.elapsed(),
                found
                    .iter()
                    .map(|(p, s)| (&*p.title, &*p.section, format!("{s:.1}")))
                    .collect::<Vec<_>>()
            );
            assert!(found.iter().any(|(p, _)| &*p.title == title), "{q}");
        }
        let (text, _) = found(&i, "where is the holtburg redoubt?", &[]).expect("found");
        println!("wiki: {text}");
        let near = i.town_at("Holtburg");
        println!("{}", quests_text(&i, 40, near, "near Holtburg", |_| false));
        let unplaced: Vec<&str> = i
            .by_level
            .iter()
            .filter(|q| q.at.is_none())
            .map(|q| q.town.as_str())
            .collect();
        println!(
            "{} quests, towns with no place: {unplaced:?}",
            i.by_level.len()
        );
        let town = town_text(&i, "Holtburg");
        println!("Holtburg adds {} characters:{town}", town.chars().count());
    }
}
