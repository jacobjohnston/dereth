//! Not ACE: the world's weenie list, published by the status endpoint as `GET /weenies` when
//! `server.publish_weenies` is on.
//!
//! ACE publishes nothing like it. An administrator's client that spawns by name needs every weenie
//! the world can make, with the class id and class name `@create` and `@ci` take; this is that
//! list, read from the world content the server loaded, one weenie at a time and none cached, so the
//! era's own content is what a client searches.
//!
//! The document is tab-separated text with LF line endings (`→` marks a tab):
//!
//! ```text
//! dereth-weenie-list→1
//! world→<world name>
//! weenie→<wcid>→<class name>→<weenie type>→<item type>→<creature type>→<level>→<icon>→<name>
//! ```
//!
//! There is one `weenie` line per weenie, in class id order. The weenie type is the number of its
//! `WeenieType`; the item type (`ItemType`), creature type (`CreatureType`) and level (`Level`) are
//! numbers, `-` when it has none; the icon is its `Icon` as `0x` and eight hex digits, `-` when it
//! has none. The name is the weenie's `Name`, else its class name; a text field has each tab, line
//! feed and carriage return replaced by a space, and each backslash doubled.

use std::sync::{Arc, OnceLock};

use empyrean_content::models::world::Weenie;
use empyrean_content::WorldDatabase;
use empyrean_entity::enums::{PropertyDataId, PropertyInt, PropertyString};

/// The format's first line.
pub const HEADER: &str = "dereth-weenie-list\t1\n";

/// The list for one world, built once, on a thread of its own, from the moment it is made, so
/// `/status` and `/health` never wait on it.
#[derive(Debug)]
pub struct WeenieList {
    document: Arc<OnceLock<String>>,
}

impl WeenieList {
    /// The list of `content`'s weenies for the world named `world_name`, its building begun.
    #[must_use]
    pub fn new(world_name: &str, content: Arc<dyn WorldDatabase>) -> Self {
        let world_name = world_name.to_owned();
        Self::building(move || document(&world_name, &*content))
    }

    /// The list `build` makes, its building begun on a thread of its own (or, should no thread
    /// start, here and now).
    #[must_use]
    pub fn building(build: impl FnOnce() -> String + Send + 'static) -> Self {
        let document = Arc::new(OnceLock::new());
        let cell = Arc::clone(&document);
        let build = std::sync::Mutex::new(Some(build));
        let run = move || {
            if let Some(f) = build.lock().ok().and_then(|mut b| b.take()) {
                let _ = cell.set(f());
            }
        };
        let run = Arc::new(run);
        let on_thread = Arc::clone(&run);
        let spawned = std::thread::Builder::new()
            .name("Weenie List".to_owned())
            .spawn(move || on_thread());
        if let Err(e) = spawned {
            log::warn!("The weenie list is built in place: no thread started ({e})");
            run();
        }
        Self { document }
    }

    /// The document once it is built; `None` while it is being built.
    #[must_use]
    pub fn ready(&self) -> Option<&str> {
        self.document.get().map(String::as_str)
    }

    /// The document, waiting for it to be built.
    #[must_use]
    pub fn document(&self) -> &str {
        self.document.wait()
    }
}

/// The weenie list of `content` for the world named `world_name`.
#[must_use]
pub fn document(world_name: &str, content: &dyn WorldDatabase) -> String {
    let mut out = String::from(HEADER);
    out.push_str("world\t");
    out.push_str(&field(world_name));
    out.push('\n');
    content.for_each_weenie(&mut |w| out.push_str(&weenie_line(w)));
    out
}

/// One weenie's line.
fn weenie_line(w: &Weenie) -> String {
    let int = |p: PropertyInt| {
        w.weenie_properties_int
            .iter()
            .find(|r| r.r#type == p.0)
            .map_or_else(|| "-".to_owned(), |r| r.value.to_string())
    };
    let icon = w
        .weenie_properties_did
        .iter()
        .find(|r| r.r#type == PropertyDataId::Icon.0)
        .map_or_else(|| "-".to_owned(), |r| format!("0x{:08X}", r.value));
    let name = w
        .weenie_properties_string
        .iter()
        .find(|p| p.r#type == PropertyString::Name.0)
        .map_or(w.class_name.as_str(), |p| p.value.as_str());
    format!(
        "weenie\t{}\t{}\t{}\t{}\t{}\t{}\t{icon}\t{}\n",
        w.class_id,
        field(&w.class_name),
        w.r#type,
        int(PropertyInt::ItemType),
        int(PropertyInt::CreatureType),
        int(PropertyInt::Level),
        field(name),
    )
}

/// A text field: tab, line feed and carriage return become spaces; a backslash is doubled.
fn field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\t' | '\n' | '\r' => out.push(' '),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out
}
