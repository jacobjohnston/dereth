//! Not ACE: the art pack the status endpoint serves (`server.art_pack_path`), for clients that draw
//! one over their own (Pyreal). The status document names it as
//! `"art_pack":{"path":"/art-pack","bytes":<size>,"sha256":"<hex>"}` and `GET /art-pack` answers
//! the file as it is. The file is read again when its size or time changes, so a pack rebuilt
//! while the server runs is served without a restart. A retail or Dereth client never asks for it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// The largest pack served: one past this is refused with a warning.
pub const LARGEST: u64 = 512 << 20;

/// The pack's bytes, as last read.
#[derive(Debug, Clone)]
pub struct ArtPackFile {
    pub bytes: Arc<Vec<u8>>,
    /// Its SHA-256, lowercase hex.
    pub sha256: String,
}

#[derive(Debug)]
struct Held {
    len: u64,
    modified: Option<SystemTime>,
    /// `None`: the file at that size and time would not do (logged once).
    file: Option<ArtPackFile>,
}

/// The file `server.art_pack_path` names.
#[derive(Debug)]
pub struct ServedArtPack {
    path: PathBuf,
    held: Mutex<Option<Held>>,
}

impl ServedArtPack {
    #[must_use]
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            held: Mutex::new(None),
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The pack as it is now: read again when its size or time changed; `None` while it is
    /// missing, unreadable or larger than [`LARGEST`].
    pub fn current(&self) -> Option<ArtPackFile> {
        let meta = std::fs::metadata(&self.path).ok();
        let len = meta.as_ref().map_or(0, std::fs::Metadata::len);
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        let mut held = self.held.lock().ok()?;
        if let Some(h) = held
            .as_ref()
            .filter(|h| h.len == len && h.modified == modified)
        {
            return h.file.clone();
        }
        let file = match meta {
            None => {
                log::warn!(
                    "The art pack {} is not there; none is served",
                    self.path.display()
                );
                None
            }
            Some(_) if len > LARGEST => {
                log::warn!(
                    "The art pack {} is {} MB, past the {} MB served; none is served",
                    self.path.display(),
                    len >> 20,
                    LARGEST >> 20
                );
                None
            }
            Some(_) => match std::fs::read(&self.path) {
                Ok(bytes) => {
                    let sha256 = hex(&Sha256::digest(&bytes));
                    log::info!(
                        "The art pack {} ({} bytes, sha256 {}) is served at /art-pack",
                        self.path.display(),
                        bytes.len(),
                        &sha256[..16]
                    );
                    Some(ArtPackFile {
                        bytes: Arc::new(bytes),
                        sha256,
                    })
                }
                Err(e) => {
                    log::warn!("The art pack {} will not read: {e}", self.path.display());
                    None
                }
            },
        };
        *held = Some(Held {
            len,
            modified,
            file: file.clone(),
        });
        file
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The status document's `"art_pack"` value for `file`: `null` without one.
#[must_use]
pub fn status_value(file: Option<&ArtPackFile>) -> String {
    file.map_or_else(
        || "null".to_owned(),
        |f| {
            format!(
                "{{\"path\":\"/art-pack\",\"bytes\":{},\"sha256\":\"{}\"}}",
                f.bytes.len(),
                f.sha256
            )
        },
    )
}

/// `status`, a status document (one JSON object ending in `}` and a newline), with
/// `"art_pack":value` added as its last key.
#[must_use]
pub fn with_art_pack(status: &str, value: &str) -> String {
    let body = status.trim_end();
    match body.strip_suffix('}') {
        Some(head) => {
            let comma = if head.trim_end().ends_with('{') {
                ""
            } else {
                ","
            };
            format!("{head}{comma}\"art_pack\":{value}}}\n")
        }
        None => status.to_owned(),
    }
}
