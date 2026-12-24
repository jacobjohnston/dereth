//! The messages only Pyreal and Empyrean read, all behind one opcode, [`Opcode::PY`]
//! (`0x59500000`), told apart by a 16-bit sub-opcode ([`sub`]) and a 16-bit flags word, then the
//! body. Neither side sends one the other has not asked for: once its account is in, the client
//! sends its [`PyVersion`] and names the extensions it knows in [`DerethExtensions`], and a server
//! that knows them answers with its own version and those of them it has. A retail server drops
//! both unread, and its client then uses none. See `docs/networking/messages/12-admin-and-misc.md`.
//!
//! - [`AI_FELLOWS`]: the server sends [`AiFellows`], the AI Players in the player's fellowship
//!   (or following them) and each one's mode, whenever that changes; the player sets a mode with
//!   the `@aifellow` command, which any client may type.
//! - [`ADVOCATE_OFFERS`]: an Advocate may offer a waypoint or a journal note; the player confirms
//!   in the game's Yes/No dialog, and on yes the server sends [`Waypoint`] or [`JournalEntry`]
//!   (a client without the extension gets the same as a chat line).
//! - [`AUTOMATION_STATUS`]: Pyreal sends [`AutomationStatus`], the automation features running
//!   and whether the player is at the keyboard, when that changes and at most once every 10
//!   seconds.
//! - [`CHARACTER_LOOKS`]: the server sends [`CharacterLooks`], how each listed character looks,
//!   at character select, so a client can show characters it has never seen in the world.
//! - [`HEALTH_BARS`]: the server sends [`Healths`], the health share of the creatures the client
//!   knows, when they change; the client may stop them with [`HealthWatch`].
//! - [`DAMAGE_DEALT`]: the server sends [`DamageDealt`], one record per hit the player dealt, took
//!   or their combat pet dealt or took, once a world tick, so a client can put each number on the
//!   right body.
//! - [`LOOT_ALL`]: the client sends [`LootAll`] to take everything it may from an open corpse or
//!   chest in one walk and one pickup, and the server answers with [`LootAllResult`].

use crate::archive::{Reader, Writer};
use crate::error::MessageError;
use crate::opcodes::Opcode;
use crate::Message;

/// The Py protocol this build speaks, raised whenever a Py message changes in a way an older
/// reader can't skip.
pub const PY_VERSION: u32 = 1;
/// The oldest Py protocol this build still speaks.
pub const PY_OLDEST: u32 = 1;

/// The sub-opcodes after [`Opcode::PY`].
pub mod sub {
    /// [`super::PyVersion`], both directions.
    pub const VERSION: u16 = 0x0000;
    /// [`super::DerethExtensions`], both directions.
    pub const EXTENSIONS: u16 = 0x0001;
    /// [`super::AiFellows`], server to client.
    pub const AI_FELLOWS: u16 = 0x0002;
    /// [`super::Waypoint`], server to client.
    pub const WAYPOINT: u16 = 0x0003;
    /// [`super::JournalEntry`], server to client.
    pub const JOURNAL_ENTRY: u16 = 0x0004;
    /// Quest timers, server to client (Pyreal reads it; Empyrean does not send it yet).
    pub const QUEST_TIMERS: u16 = 0x0005;
    /// Automation status, client to server.
    pub const AUTOMATION_STATUS: u16 = 0x0006;
    /// Character looks, server to client.
    pub const CHARACTER_LOOKS: u16 = 0x0007;
    /// [`super::Healths`], server to client.
    pub const HEALTHS: u16 = 0x0008;
    /// [`super::HealthWatch`], client to server.
    pub const HEALTH_WATCH: u16 = 0x0009;
    /// [`super::DamageDealt`], server to client.
    pub const DAMAGE_DEALT: u16 = 0x000A;
    /// [`super::LootAll`], client to server.
    pub const LOOT_ALL: u16 = 0x000B;
    /// [`super::LootAllResult`], server to client.
    pub const LOOT_ALL_RESULT: u16 = 0x000C;
}

/// A message behind [`Opcode::PY`]: its sub-opcode and its body after the flags word.
pub trait PyMessage: Sized {
    const SUB: u16;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError>;
    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError>;
}

/// The sub-opcode of a Py message's body (the bytes after its opcode), if it has one.
#[must_use]
pub fn sub_opcode(body: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes(body.get(..2)?.try_into().ok()?))
}

macro_rules! py_messages {
    ($($t:ty),* $(,)?) => {$(
        impl Message for $t {
            const OPCODE: Opcode = Opcode::PY;

            fn read(r: &mut Reader<'_>) -> Result<Self, MessageError> {
                let sub = r.u16()?;
                if sub != <$t as PyMessage>::SUB {
                    return Err(MessageError::InvalidValue {
                        field: "sub-opcode",
                        value: u64::from(sub),
                    });
                }
                // Flags: none yet, and a reader ignores those it doesn't know.
                let _flags = r.u16()?;
                <$t as PyMessage>::read_py(r)
            }

            fn write(&self, w: &mut Writer) -> Result<(), MessageError> {
                w.u16(<$t as PyMessage>::SUB);
                w.u16(0);
                self.write_py(w)
            }
        }
    )*};
}

py_messages!(
    PyVersion,
    DerethExtensions,
    AiFellows,
    Waypoint,
    JournalEntry,
    AutomationStatus,
    CharacterLooks,
    Healths,
    HealthWatch,
    DamageDealt,
    LootAll,
    LootAllResult
);

/// Py `0x0000` Version (both directions): the newest Py protocol the sender speaks and the oldest
/// it still speaks. A reader ignores bytes after them, so later fields go there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PyVersion {
    pub version: u32,
    pub oldest: u32,
}

impl PyVersion {
    /// This build's.
    pub const OURS: Self = Self {
        version: PY_VERSION,
        oldest: PY_OLDEST,
    };

    /// The version both speak, or `None` when either is too old for the other.
    #[must_use]
    pub fn agreed(self, other: Self) -> Option<u32> {
        let v = self.version.min(other.version);
        (v >= self.oldest && v >= other.oldest).then_some(v)
    }
}

impl PyMessage for PyVersion {
    const SUB: u16 = sub::VERSION;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        let version = r.u32()?;
        let oldest = r.u32()?;
        let _later = r.rest();
        Ok(Self { version, oldest })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.u32(self.version);
        w.u32(self.oldest);
        Ok(())
    }
}

/// The AI fellows extension.
pub const AI_FELLOWS: &str = "ai_fellows";
/// The Advocate offers extension.
pub const ADVOCATE_OFFERS: &str = "advocate_offers";
/// The automation status extension.
pub const AUTOMATION_STATUS: &str = "automation_status";
/// The character looks extension.
pub const CHARACTER_LOOKS: &str = "character_looks";
/// The health bars extension.
pub const HEALTH_BARS: &str = "health_bars";
/// The damage dealt extension.
pub const DAMAGE_DEALT: &str = "damage_dealt";
/// The Loot All extension.
pub const LOOT_ALL: &str = "loot_all";

/// Py `0x0001` Extensions (both directions): extensions by name. From the client, those it
/// knows; from the server, those of them it has.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DerethExtensions {
    pub names: Vec<String>,
}

impl PyMessage for DerethExtensions {
    const SUB: u16 = sub::EXTENSIONS;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        Ok(Self {
            names: r.packed_list(Reader::pstring)?,
        })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.packed_list(&self.names, |w, n| w.pstring(n))
    }
}

/// One AI Player in [`AiFellows`]: its id and name, its mode (`aggressive`, `defensive`,
/// `assist`, `heal` or `passive`), and whether it is in the player's fellowship (else it only
/// follows them).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AiFellow {
    pub guid: u32,
    pub name: String,
    pub mode: String,
    pub in_fellowship: bool,
}

/// Py `0x0002` AiFellows (server to client): the AI Players in the player's company and their
/// modes, all of them each time; an empty list when none is left.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AiFellows {
    pub fellows: Vec<AiFellow>,
}

impl PyMessage for AiFellows {
    const SUB: u16 = sub::AI_FELLOWS;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        Ok(Self {
            fellows: r.packed_list(|r| {
                Ok(AiFellow {
                    guid: r.u32()?,
                    name: r.pstring()?,
                    mode: r.pstring()?,
                    in_fellowship: r.u32()? != 0,
                })
            })?,
        })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.packed_list(&self.fellows, |w, f| {
            w.u32(f.guid);
            w.pstring(&f.name)?;
            w.pstring(&f.mode)?;
            w.u32(u32::from(f.in_fellowship));
            Ok(())
        })
    }
}

/// Py `0x0003` Waypoint (server to client): a waypoint an Advocate offered and the player
/// accepted: who offered it, a label, and the spot (a cell and the place in its landblock).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Waypoint {
    pub from: u32,
    pub from_name: String,
    pub label: String,
    pub cell: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl PyMessage for Waypoint {
    const SUB: u16 = sub::WAYPOINT;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        Ok(Self {
            from: r.u32()?,
            from_name: r.pstring()?,
            label: r.pstring()?,
            cell: r.u32()?,
            x: r.f32()?,
            y: r.f32()?,
            z: r.f32()?,
        })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.u32(self.from);
        w.pstring(&self.from_name)?;
        w.pstring(&self.label)?;
        w.u32(self.cell);
        w.f32(self.x);
        w.f32(self.y);
        w.f32(self.z);
        Ok(())
    }
}

/// Py `0x0004` JournalEntry (server to client): a note an Advocate offered and the player
/// accepted, for the client's journal: who offered it, a title and the text, and perhaps a place.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JournalEntry {
    pub from: u32,
    pub from_name: String,
    pub title: String,
    pub text: String,
    /// The page's location as the journal stores it (north, east in map coordinates): a trailing
    /// `u32` flag and two `f32`s, left off when there is none and read only if bytes remain.
    pub location: Option<(f32, f32)>,
}

impl PyMessage for JournalEntry {
    const SUB: u16 = sub::JOURNAL_ENTRY;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        Ok(Self {
            from: r.u32()?,
            from_name: r.pstring()?,
            title: r.pstring()?,
            text: r.pstring()?,
            // An older sender ends at the text (with under four bytes of padding).
            location: if r.remaining() >= 4 && r.u32()? != 0 {
                Some((r.f32()?, r.f32()?))
            } else {
                None
            },
        })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.u32(self.from);
        w.pstring(&self.from_name)?;
        w.pstring(&self.title)?;
        w.pstring(&self.text)?;
        if let Some((ns, ew)) = self.location {
            w.u32(1);
            w.f32(ns);
            w.f32(ew);
        }
        Ok(())
    }
}

/// Py `0x0006` AutomationStatus (client to server): the automation features running now, by
/// their `[bots]` policy keys, and whether the player is at the keyboard. A reader ignores flag
/// bits and bytes after the list it doesn't know, so later fields go after it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AutomationStatus {
    pub at_keyboard: bool,
    pub features: Vec<String>,
}

impl AutomationStatus {
    /// The most features one message names.
    pub const MOST: usize = 32;
    /// The longest feature key, in bytes.
    pub const LONGEST: usize = 32;
    /// The flag bit for [`Self::at_keyboard`].
    pub const AT_KEYBOARD: u32 = 1;

    /// Why the message is not one an honest client sends: too many features, a key that is
    /// empty, too long or not lower-case letters, digits and underscores, or a key named twice.
    ///
    /// # Errors
    /// The reason, as a short phrase.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.features.len() > Self::MOST {
            return Err("too many features");
        }
        for (i, f) in self.features.iter().enumerate() {
            if f.is_empty() || f.len() > Self::LONGEST {
                return Err("a feature key of the wrong length");
            }
            if !f
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                return Err("a feature key with a character a key never has");
            }
            if self.features[..i].contains(f) {
                return Err("a feature named twice");
            }
        }
        Ok(())
    }
}

impl PyMessage for AutomationStatus {
    const SUB: u16 = sub::AUTOMATION_STATUS;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        let flags = r.u32()?;
        let features = r.packed_list(Reader::pstring)?;
        let _later = r.rest();
        Ok(Self {
            at_keyboard: flags & Self::AT_KEYBOARD != 0,
            features,
        })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.u32(if self.at_keyboard {
            Self::AT_KEYBOARD
        } else {
            0
        });
        w.packed_list(&self.features, |w, f| w.pstring(f))
    }
}

/// One character in [`CharacterLooks`]: its id, as in the character list, and how it looks as it
/// last stood in the world.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CharacterLook {
    pub guid: u32,
    /// The setup it is built from (a full `0x02` id).
    pub setup: u32,
    /// Its motion table (a full `0x09` id); 0 when none.
    pub motion_table: u32,
    /// Its heritage group.
    pub heritage: u32,
    pub level: u32,
    pub scale: f32,
    /// What it wears and how it is coloured, packed as in `0xF745`.
    pub desc: crate::types::ObjDesc,
}

/// Py `0x0007` CharacterLooks (server to client): the looks of the characters in the list,
/// sent at character select. A character the server cannot describe is left out. A reader
/// ignores bytes after the list, so later fields go after it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CharacterLooks {
    pub looks: Vec<CharacterLook>,
}

impl PyMessage for CharacterLooks {
    const SUB: u16 = sub::CHARACTER_LOOKS;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        let looks = r.packed_list(|r| {
            Ok(CharacterLook {
                guid: r.u32()?,
                setup: r.u32()?,
                motion_table: r.u32()?,
                heritage: r.u32()?,
                level: r.u32()?,
                scale: r.f32()?,
                desc: crate::types::ObjDesc::read(r)?,
            })
        })?;
        let _later = r.rest();
        Ok(Self { looks })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.packed_list(&self.looks, |w, l| {
            w.u32(l.guid);
            w.u32(l.setup);
            w.u32(l.motion_table);
            w.u32(l.heritage);
            w.u32(l.level);
            w.f32(l.scale);
            l.desc.write(w)
        })
    }
}

/// One creature in [`Healths`]: its id and its health as a share of its most, from 0 to 1, as
/// UpdateHealth `0x01C0` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Health {
    pub guid: u32,
    pub share: f32,
}

/// Py `0x0008` Healths (server to client): the health share of creatures the client knows. A full
/// snapshot lists every one the server counts; otherwise only those that changed. A reader ignores
/// flag bits and bytes after the list it doesn't know, so later fields go after it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Healths {
    pub full: bool,
    pub healths: Vec<Health>,
}

impl Healths {
    /// The flag bit for [`Self::full`].
    pub const FULL: u32 = 1;
}

impl PyMessage for Healths {
    const SUB: u16 = sub::HEALTHS;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        let flags = r.u32()?;
        let healths = r.packed_list(|r| {
            Ok(Health {
                guid: r.u32()?,
                share: r.f32()?,
            })
        })?;
        let _later = r.rest();
        Ok(Self {
            full: flags & Self::FULL != 0,
            healths,
        })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.u32(if self.full { Self::FULL } else { 0 });
        w.packed_list(&self.healths, |w, h| {
            w.u32(h.guid);
            w.f32(h.share);
            Ok(())
        })
    }
}

/// Py `0x0009` HealthWatch (client to server): whether the client wants [`Healths`]; on until it
/// says otherwise. A reader ignores bytes after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HealthWatch {
    /// 0 for off; anything else for on.
    pub on: u32,
}

impl PyMessage for HealthWatch {
    const SUB: u16 = sub::HEALTH_WATCH;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        let on = r.u32()?;
        let _later = r.rest();
        Ok(Self { on })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.u32(self.on);
        Ok(())
    }
}

/// One hit in [`DamageDealt`], 24 bytes on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DamageHit {
    /// Who dealt it; 0 when none.
    pub attacker: u32,
    pub target: u32,
    /// One of [`DamageHit::HEALTH`], [`DamageHit::STAMINA`] or [`DamageHit::MANA`].
    pub vital: u8,
    /// One of the `SOURCE_` values.
    pub source: u8,
    /// The `FLAG_` bits.
    pub flags: u16,
    /// The amount the vital actually went down by.
    pub amount: u32,
    /// The damage type, as retail numbers it (`DamageType`).
    pub damage_type: u32,
    /// The spell; 0 when none.
    pub spell_id: u32,
}

impl DamageHit {
    pub const HEALTH: u8 = 1;
    pub const STAMINA: u8 = 2;
    pub const MANA: u8 = 3;

    pub const SOURCE_OTHER: u8 = 0;
    pub const SOURCE_MELEE: u8 = 1;
    pub const SOURCE_MISSILE: u8 = 2;
    pub const SOURCE_SPELL: u8 = 3;
    pub const SOURCE_DRAIN: u8 = 4;
    pub const SOURCE_DOT: u8 = 5;
    pub const SOURCE_NETHER_DOT: u8 = 6;

    pub const FLAG_CRIT: u16 = 0x0001;
    /// The target's health was 0 after the hit.
    pub const FLAG_KILLING_BLOW: u16 = 0x0002;
    pub const FLAG_SNEAK: u16 = 0x0004;
    pub const FLAG_OVERPOWER: u16 = 0x0008;
    /// A damage over time tick.
    pub const FLAG_PERIODIC: u16 = 0x0010;
}

/// Py `0x000A` DamageDealt (server to client): the hits since the last one, at most
/// [`DamageDealt::MOST`]. A reader ignores bytes after the list, so later fields go after it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DamageDealt {
    pub hits: Vec<DamageHit>,
}

impl DamageDealt {
    /// The most hits one message carries.
    pub const MOST: usize = 64;
}

impl PyMessage for DamageDealt {
    const SUB: u16 = sub::DAMAGE_DEALT;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        let hits = r.packed_list(|r| {
            Ok(DamageHit {
                attacker: r.u32()?,
                target: r.u32()?,
                vital: r.u8()?,
                source: r.u8()?,
                flags: r.u16()?,
                amount: r.u32()?,
                damage_type: r.u32()?,
                spell_id: r.u32()?,
            })
        })?;
        let _later = r.rest();
        Ok(Self { hits })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.packed_list(&self.hits, |w, h| {
            w.u32(h.attacker);
            w.u32(h.target);
            w.u8(h.vital);
            w.u8(h.source);
            w.u16(h.flags);
            w.u32(h.amount);
            w.u32(h.damage_type);
            w.u32(h.spell_id);
            Ok(())
        })
    }
}

/// Py `0x000B` LootAll (client to server): take from `container`, an open corpse or chest, the
/// listed items, or everything when the list is empty. `flags` has no bits yet. A reader ignores
/// bytes after the list, so later fields go after it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LootAll {
    pub request_id: u32,
    pub container: u32,
    pub flags: u32,
    pub items: Vec<u32>,
}

impl PyMessage for LootAll {
    const SUB: u16 = sub::LOOT_ALL;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        let request_id = r.u32()?;
        let container = r.u32()?;
        let flags = r.u32()?;
        let items = r.packed_list(Reader::u32)?;
        let _later = r.rest();
        Ok(Self {
            request_id,
            container,
            flags,
            items,
        })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.u32(self.request_id);
        w.u32(self.container);
        w.u32(self.flags);
        w.packed_list(&self.items, |w, i| {
            w.u32(*i);
            Ok(())
        })
    }
}

/// Why a Loot All ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LootAllEnd(pub u32);

impl LootAllEnd {
    /// Everything that could be taken was.
    pub const DONE: Self = Self(0);
    /// An item had no room in the packs.
    pub const PACK_FULL: Self = Self(1);
    /// An item was too heavy to carry.
    pub const OVERLOADED: Self = Self(2);
    /// The container was not open to this player, or closed partway.
    pub const CLOSED: Self = Self(3);
    /// The player was busy, so nothing was taken.
    pub const BUSY: Self = Self(4);
    /// The walk or the pickup was cut short.
    pub const CANCELLED: Self = Self(5);
}

/// One item a Loot All took: what moved, where to, and how many (a merge names the stack it
/// joined and the amount it gave).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LootTaken {
    pub item: u32,
    pub into: u32,
    pub amount: u32,
}

/// One item a Loot All left: the `WeenieError` a single take would have given and its text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LootRefused {
    pub item: u32,
    pub weenie_error: u32,
    pub text: String,
}

/// Py `0x000C` LootAllResult (server to client): the answer to one [`LootAll`]. A reader ignores
/// bytes after the refused list, so later fields go after it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LootAllResult {
    pub request_id: u32,
    pub container: u32,
    pub end: LootAllEnd,
    pub taken: Vec<LootTaken>,
    pub refused: Vec<LootRefused>,
}

impl PyMessage for LootAllResult {
    const SUB: u16 = sub::LOOT_ALL_RESULT;

    fn read_py(r: &mut Reader<'_>) -> Result<Self, MessageError> {
        let request_id = r.u32()?;
        let container = r.u32()?;
        let end = LootAllEnd(r.u32()?);
        let taken = r.packed_list(|r| {
            Ok(LootTaken {
                item: r.u32()?,
                into: r.u32()?,
                amount: r.u32()?,
            })
        })?;
        let refused = r.packed_list(|r| {
            Ok(LootRefused {
                item: r.u32()?,
                weenie_error: r.u32()?,
                text: r.pstring()?,
            })
        })?;
        let _later = r.rest();
        Ok(Self {
            request_id,
            container,
            end,
            taken,
            refused,
        })
    }

    fn write_py(&self, w: &mut Writer) -> Result<(), MessageError> {
        w.u32(self.request_id);
        w.u32(self.container);
        w.u32(self.end.0);
        w.packed_list(&self.taken, |w, t| {
            w.u32(t.item);
            w.u32(t.into);
            w.u32(t.amount);
            Ok(())
        })?;
        w.packed_list(&self.refused, |w, f| {
            w.u32(f.item);
            w.u32(f.weenie_error);
            w.pstring(&f.text)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{read_body, write_blob};

    fn round_trip<M: Message + PartialEq + std::fmt::Debug>(m: &M, sub: u16) {
        let blob = write_blob(m).unwrap();
        assert_eq!(&blob[0..4], &0x5950_0000u32.to_le_bytes());
        assert_eq!(
            &blob[4..8],
            &[sub.to_le_bytes()[0], sub.to_le_bytes()[1], 0, 0]
        );
        assert_eq!(sub_opcode(&blob[4..]), Some(sub));
        assert_eq!(&read_body::<M>(&blob[4..]).unwrap(), m);
    }

    #[test]
    fn each_message_reads_back_as_written() {
        round_trip(
            &DerethExtensions {
                names: vec![AI_FELLOWS.to_owned(), ADVOCATE_OFFERS.to_owned()],
            },
            sub::EXTENSIONS,
        );
        round_trip(
            &AiFellows {
                fellows: vec![AiFellow {
                    guid: 0x5000_0002,
                    name: "Aerin".to_owned(),
                    mode: "heal".to_owned(),
                    in_fellowship: true,
                }],
            },
            sub::AI_FELLOWS,
        );
        round_trip(
            &Waypoint {
                from: 0x5000_0003,
                from_name: "Advocate Tamsin".to_owned(),
                label: "Holtburg square".to_owned(),
                cell: 0xA9B4_0031,
                x: 84.0,
                y: 7.5,
                z: 94.0,
            },
            sub::WAYPOINT,
        );
        round_trip(
            &JournalEntry {
                from: 0x5000_0003,
                from_name: "Advocate Tamsin".to_owned(),
                title: "Drudges".to_owned(),
                text: "South of town.".to_owned(),
                location: None,
            },
            sub::JOURNAL_ENTRY,
        );
        round_trip(
            &CharacterLooks {
                looks: vec![CharacterLook {
                    guid: 0x5000_0001,
                    setup: 0x0200_0001,
                    motion_table: 0x0900_0001,
                    heritage: 1,
                    level: 42,
                    scale: 1.0,
                    desc: crate::types::ObjDesc {
                        palette_id: 0x0400_007E,
                        subpalettes: vec![crate::types::objdesc::Subpalette {
                            sub_id: 0x0400_1234,
                            offset: 3,
                            num_colors: 2,
                        }],
                        texture_changes: vec![crate::types::objdesc::TextureMapChange {
                            part_index: 16,
                            old_tex_id: 0x0500_0001,
                            new_tex_id: 0x0500_0002,
                        }],
                        anim_part_changes: vec![crate::types::objdesc::AnimPartChange {
                            part_index: 16,
                            part_id: 0x0100_0003,
                        }],
                    },
                }],
            },
            sub::CHARACTER_LOOKS,
        );
        round_trip(
            &Healths {
                full: true,
                healths: vec![
                    Health {
                        guid: 0x8000_0100,
                        share: 0.25,
                    },
                    Health {
                        guid: 0x5000_0002,
                        share: 1.0,
                    },
                ],
            },
            sub::HEALTHS,
        );
        round_trip(&HealthWatch { on: 0 }, sub::HEALTH_WATCH);
        let hit = DamageHit {
            attacker: 0x5000_0001,
            target: 0x8000_1234,
            vital: DamageHit::HEALTH,
            source: DamageHit::SOURCE_SPELL,
            flags: DamageHit::FLAG_CRIT | DamageHit::FLAG_KILLING_BLOW,
            amount: 180,
            damage_type: 0x10,
            spell_id: 4433,
        };
        round_trip(&DamageDealt { hits: vec![hit; 2] }, sub::DAMAGE_DEALT);
        let blob = write_blob(&DamageDealt { hits: vec![hit] }).unwrap();
        assert_eq!(blob.len(), 12 + 24, "24 bytes a hit");
    }

    /// One line of the byte fixture both Pyreal and Empyrean test against.
    struct Case {
        ok: bool,
        name: String,
        at_keyboard: bool,
        features: Vec<String>,
        bytes: Vec<u8>,
    }

    fn fixture() -> Vec<Case> {
        include_str!("../tests/fixtures/automation_status.txt")
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .map(|l| {
                let c: Vec<&str> = l.split('\t').collect();
                assert_eq!(c.len(), 5, "five columns: {l}");
                let bytes = (0..c[4].len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&c[4][i..i + 2], 16).expect("hex"))
                    .collect();
                Case {
                    ok: c[0] == "ok",
                    name: c[1].to_owned(),
                    at_keyboard: c[2] == "1",
                    features: if c[3] == "-" {
                        Vec::new()
                    } else {
                        c[3].split(',').map(str::to_owned).collect()
                    },
                    bytes,
                }
            })
            .collect()
    }

    #[test]
    fn the_automation_status_fixture_is_what_the_encoder_writes_and_the_decoder_reads() {
        let cases = fixture();
        assert!(cases.iter().filter(|c| c.ok).count() >= 5);
        assert!(cases.iter().filter(|c| !c.ok).count() >= 6);
        for c in cases.iter().filter(|c| c.ok) {
            assert_eq!(&c.bytes[..8], &[0, 0, 0x50, 0x59, 6, 0, 0, 0], "{}", c.name);
            let m: AutomationStatus = read_body(&c.bytes[4..]).unwrap_or_else(|e| {
                panic!("{}: {e}", c.name);
            });
            assert_eq!(m.at_keyboard, c.at_keyboard, "{}", c.name);
            assert_eq!(m.features, c.features, "{}", c.name);
            assert_eq!(m.check(), Ok(()), "{}", c.name);
            // A later client's extra flag bit and field are read past; every other case is
            // byte for byte what this client writes.
            if !c.name.starts_with("a_later_client") {
                assert_eq!(write_blob(&m).unwrap(), c.bytes, "{}", c.name);
            }
        }
    }

    #[test]
    fn every_bad_automation_status_in_the_fixture_is_refused() {
        for c in fixture().into_iter().filter(|c| !c.ok) {
            let refused =
                read_body::<AutomationStatus>(&c.bytes[4..]).map_or(true, |m| m.check().is_err());
            assert!(refused, "{} was taken", c.name);
        }
    }

    #[test]
    fn every_feature_key_passes_the_check() {
        let m = AutomationStatus {
            at_keyboard: true,
            features: [
                "self_buff",
                "vitals",
                "loot",
                "vendor_trip",
                "follow",
                "macros",
                "buff_bot",
                "buff_bot_ai",
                "buff_bot_advertise",
                "shop",
                "shop_ai",
                "shop_advertise",
                "multi_client",
                "combat",
                "combat_route",
                "combat_roam",
                "combat_unattended",
            ]
            .map(str::to_owned)
            .to_vec(),
        };
        assert_eq!(m.check(), Ok(()));
        round_trip(&m, sub::AUTOMATION_STATUS);
        assert_eq!(AutomationStatus::OPCODE, Opcode::PY);
        assert!(Opcode::PY.info().is_none(), "no retail message");
    }

    #[test]
    fn the_version_reads_back_and_says_which_both_speak() {
        round_trip(&PyVersion::OURS, sub::VERSION);
        let v = |version, oldest| PyVersion { version, oldest };
        assert_eq!(v(1, 1).agreed(v(1, 1)), Some(1));
        assert_eq!(v(3, 2).agreed(v(2, 1)), Some(2));
        assert_eq!(v(3, 3).agreed(v(2, 1)), None, "the other is too old");
        assert_eq!(v(1, 1).agreed(v(4, 2)), None, "this one is too old");
    }

    #[test]
    fn a_py_message_under_another_sub_opcode_is_refused() {
        let blob = write_blob(&PyVersion::OURS).unwrap();
        assert!(matches!(
            read_body::<DerethExtensions>(&blob[4..]),
            Err(MessageError::InvalidValue {
                field: "sub-opcode",
                value: 0
            })
        ));
    }

    /// A fixture number, decimal or `0x` hex.
    fn num(s: &str) -> u32 {
        s.strip_prefix("0x").map_or_else(
            || s.parse().unwrap(),
            |h| u32::from_str_radix(h, 16).unwrap(),
        )
    }

    /// A fixture list joined by `sep`, `-` when empty.
    fn list(s: &str, sep: char) -> Vec<&str> {
        if s == "-" {
            Vec::new()
        } else {
            s.split(sep).collect()
        }
    }

    #[test]
    fn loot_all_and_its_result_read_back_as_written() {
        round_trip(
            &LootAll {
                request_id: 3,
                container: 0x8000_0100,
                flags: 0,
                items: vec![0x8000_0101],
            },
            sub::LOOT_ALL,
        );
        round_trip(
            &LootAllResult {
                request_id: 3,
                container: 0x8000_0100,
                end: LootAllEnd::OVERLOADED,
                taken: vec![LootTaken {
                    item: 0x8000_0101,
                    into: 0x5000_0001,
                    amount: 1,
                }],
                refused: vec![LootRefused {
                    item: 0x8000_0102,
                    weenie_error: 0,
                    text: "You are too encumbered to carry that!".to_owned(),
                }],
            },
            sub::LOOT_ALL_RESULT,
        );
    }

    /// `tests/fixtures/py_messages.txt`, the bytes both repositories test against.
    #[test]
    fn the_shared_fixture_reads_and_writes_as_its_lines_say() {
        for line in include_str!("../tests/fixtures/py_messages.txt").lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            let [verdict, name, kind, fields, hex] = cols[..] else {
                panic!("a fixture line of five columns: {line}");
            };
            let blob: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            let body = &blob[4..];
            let ok = verdict == "ok";
            match kind {
                "version" => {
                    let got = read_body::<PyVersion>(body);
                    assert_eq!(got.is_ok(), ok, "{name}");
                    if let Ok(v) = got {
                        let (a, b) = fields.split_once(',').unwrap();
                        assert_eq!(
                            (v.version, v.oldest),
                            (a.parse().unwrap(), b.parse().unwrap()),
                            "{name}"
                        );
                        if blob.len() == 16 && blob[6..8] == [0, 0] {
                            assert_eq!(write_blob(&v).unwrap(), blob, "{name}");
                        }
                    }
                }
                "extensions" => {
                    let got = read_body::<DerethExtensions>(body);
                    assert_eq!(got.is_ok(), ok, "{name}");
                    if let Ok(e) = got {
                        let want: Vec<String> = if fields == "-" {
                            Vec::new()
                        } else {
                            fields.split(',').map(str::to_owned).collect()
                        };
                        assert_eq!(e.names, want, "{name}");
                        assert_eq!(write_blob(&e).unwrap(), blob, "{name}");
                    }
                }
                "healths" => {
                    let got = read_body::<Healths>(body);
                    assert_eq!(got.is_ok(), ok, "{name}");
                    if let Ok(h) = got {
                        let (full, list) = fields.split_once(';').unwrap();
                        assert_eq!(h.full, full == "full", "{name}");
                        let want: Vec<Health> = if list == "-" {
                            Vec::new()
                        } else {
                            list.split(',')
                                .map(|e| {
                                    let (g, s) = e.split_once('=').unwrap();
                                    Health {
                                        guid: u32::from_str_radix(g, 16).unwrap(),
                                        share: s.parse().unwrap(),
                                    }
                                })
                                .collect()
                        };
                        assert_eq!(h.healths, want, "{name}");
                        if !name.starts_with("a_later") {
                            assert_eq!(write_blob(&h).unwrap(), blob, "{name}");
                        }
                    }
                }
                "health_watch" => {
                    let got = read_body::<HealthWatch>(body);
                    assert_eq!(got.is_ok(), ok, "{name}");
                    if let Ok(h) = got {
                        assert_eq!(h.on, fields.parse::<u32>().unwrap(), "{name}");
                        if !name.starts_with("a_later") {
                            assert_eq!(write_blob(&h).unwrap(), blob, "{name}");
                        }
                    }
                }
                "damage" => {
                    let got = read_body::<DamageDealt>(body);
                    assert_eq!(got.is_ok(), ok, "{name}");
                    if let Ok(d) = got {
                        let num = |v: &str| {
                            v.strip_prefix("0x").map_or_else(
                                || v.parse::<u32>().unwrap(),
                                |h| u32::from_str_radix(h, 16).unwrap(),
                            )
                        };
                        let want: Vec<DamageHit> = if fields == "-" {
                            Vec::new()
                        } else {
                            fields
                                .split(';')
                                .map(|h| {
                                    let v: Vec<u32> = h.split(',').map(num).collect();
                                    DamageHit {
                                        attacker: v[0],
                                        target: v[1],
                                        vital: v[2].try_into().unwrap(),
                                        source: v[3].try_into().unwrap(),
                                        flags: v[4].try_into().unwrap(),
                                        amount: v[5],
                                        damage_type: v[6],
                                        spell_id: v[7],
                                    }
                                })
                                .collect()
                        };
                        assert_eq!(d.hits, want, "{name}");
                        let plain = blob[6..8] == [0, 0] && blob.len() == 12 + 24 * want.len();
                        if plain {
                            assert_eq!(write_blob(&d).unwrap(), blob, "{name}");
                        }
                    }
                }
                "loot_all" => {
                    let got = read_body::<LootAll>(body);
                    assert_eq!(got.is_ok(), ok, "{name}");
                    if let Ok(m) = got {
                        let f: Vec<&str> = fields.split(',').collect();
                        let want = LootAll {
                            request_id: num(f[0]),
                            container: num(f[1]),
                            flags: num(f[2]),
                            items: list(f[3], '+').iter().map(|i| num(i)).collect(),
                        };
                        assert_eq!(m, want, "{name}");
                        if !name.starts_with("a_later") {
                            assert_eq!(write_blob(&m).unwrap(), blob, "{name}");
                        }
                    }
                }
                "loot_all_result" => {
                    let got = read_body::<LootAllResult>(body);
                    assert_eq!(got.is_ok(), ok, "{name}");
                    if let Ok(m) = got {
                        let parts: Vec<&str> = fields.split(';').collect();
                        let f: Vec<&str> = parts[0].split(',').collect();
                        let want = LootAllResult {
                            request_id: num(f[0]),
                            container: num(f[1]),
                            end: LootAllEnd(num(f[2])),
                            taken: list(parts[1], '|')
                                .iter()
                                .map(|t| {
                                    let t: Vec<&str> = t.split('/').collect();
                                    LootTaken {
                                        item: num(t[0]),
                                        into: num(t[1]),
                                        amount: num(t[2]),
                                    }
                                })
                                .collect(),
                            refused: list(parts[2], '|')
                                .iter()
                                .map(|r| {
                                    let r: Vec<&str> = r.splitn(3, '/').collect();
                                    LootRefused {
                                        item: num(r[0]),
                                        weenie_error: num(r[1]),
                                        text: r[2].to_owned(),
                                    }
                                })
                                .collect(),
                        };
                        assert_eq!(m, want, "{name}");
                        if !name.starts_with("a_later") {
                            assert_eq!(write_blob(&m).unwrap(), blob, "{name}");
                        }
                    }
                }
                other => panic!("unknown kind {other}"),
            }
        }
    }

    #[test]
    fn a_journal_entry_s_location_reads_back_and_older_ends_tolerate_it() {
        let plain = JournalEntry {
            from: 0x5000_0003,
            from_name: "Advocate Tamsin".to_owned(),
            title: "To Fort Tethana (1/2)".to_owned(),
            text: "Step to the Portal to Town Network.".to_owned(),
            location: None,
        };
        let placed = JournalEntry {
            location: Some((42.3, -33.3)),
            ..plain.clone()
        };
        round_trip(&placed, sub::JOURNAL_ENTRY);
        // Without a location it is the old message; with one, the old message and then more.
        let (old, new) = (write_blob(&plain).unwrap(), write_blob(&placed).unwrap());
        assert_eq!(&new[..old.len()], &old[..]);
        assert_eq!(new.len(), old.len() + 12);
        // An older sender's entry, padded, has no location.
        let mut padded = old[4..].to_vec();
        padded.extend([0; 3]);
        assert_eq!(
            crate::read_body_padded::<JournalEntry>(&padded).unwrap(),
            plain
        );
    }
}
