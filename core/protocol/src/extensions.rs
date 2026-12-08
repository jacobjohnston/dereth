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
    JournalEntry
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
