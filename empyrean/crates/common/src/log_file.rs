//! Not ACE: a log file written on its own thread, kept under a size cap.
//!
//! [`LogFile::write_line`] only hands the line to the file's writer thread, so the thread that logs
//! never waits on the disk. The writer buffers lines and writes them out when its buffer fills and
//! within [`FLUSH_EVERY`] of the first line it holds; [`LogFile::flush`] and [`LogFile::close`]
//! wait until every line handed over is written.
//!
//! The file keeps one name. When it reaches its cap it is trimmed to its newest half (from the
//! first whole line), written to a sibling `<name>.trim` and renamed over the file, so the file is
//! never more than the cap and never seen half-trimmed.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The longest a line waits in the buffer before it is written.
pub const FLUSH_EVERY: Duration = Duration::from_secs(1);

/// The longest [`LogFile::flush`] and [`LogFile::close`] wait for the writer.
const WAIT_AT_MOST: Duration = Duration::from_secs(5);

/// How a log file is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogFileOptions {
    /// The largest the file grows before it is trimmed to its newest half; 0 for no cap.
    pub max_bytes: u64,
    /// The writer's buffer: lines are written out when it fills (or a second after the first).
    pub buffer_bytes: usize,
}

impl LogFileOptions {
    /// A cap of `max_megabytes` MB (0: none) and a buffer of `buffer_kilobytes` KB, as the
    /// configuration gives them.
    #[must_use]
    pub fn from_config(max_megabytes: u64, buffer_kilobytes: usize) -> Self {
        Self {
            max_bytes: max_megabytes.saturating_mul(1024 * 1024),
            buffer_bytes: buffer_kilobytes.saturating_mul(1024),
        }
    }
}

enum Msg {
    Line(String),
    Flush(Sender<()>),
    Close(Sender<()>),
}

/// A log file and its writer thread. Lines handed over after [`Self::close`] are dropped.
#[derive(Debug)]
pub struct LogFile {
    path: PathBuf,
    tx: Sender<Msg>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl LogFile {
    /// Opens `path` for appending (its folder made if missing), trims it if it is already past
    /// the cap, and starts its writer.
    ///
    /// # Errors
    /// When the folder or file cannot be made or opened.
    pub fn open(path: &Path, options: LogFileOptions) -> io::Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let file = open_append(path)?;
        let size = file.metadata()?.len();
        let mut writer = Writer {
            path: path.to_owned(),
            out: BufWriter::with_capacity(options.buffer_bytes.max(1), file),
            size,
            options,
        };
        if options.max_bytes > 0 && size >= options.max_bytes {
            writer.trim();
        }
        let (tx, rx) = mpsc::channel();
        let name = path
            .file_name()
            .map_or_else(|| "log".to_owned(), |n| n.to_string_lossy().into_owned());
        let thread = std::thread::Builder::new()
            .name(format!("log {name}"))
            .spawn(move || writer.run(&rx))?;
        Ok(Self {
            path: path.to_owned(),
            tx,
            thread: Mutex::new(Some(thread)),
        })
    }

    /// The file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Hands `line` (without its line end) to the writer; never waits on the disk.
    pub fn write_line(&self, line: String) {
        let _ = self.tx.send(Msg::Line(line));
    }

    /// Waits until every line handed over so far is written.
    pub fn flush(&self) {
        let (ack, done) = mpsc::channel();
        if self.tx.send(Msg::Flush(ack)).is_ok() {
            let _ = done.recv_timeout(WAIT_AT_MOST);
        }
    }

    /// Writes every line handed over so far and ends the writer.
    pub fn close(&self) {
        let (ack, done) = mpsc::channel();
        let closed =
            self.tx.send(Msg::Close(ack)).is_ok() && done.recv_timeout(WAIT_AT_MOST).is_ok();
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        // A writer stuck on the disk is left behind rather than waited for.
        if let Some(thread) = thread.filter(|_| closed) {
            let _ = thread.join();
        }
    }
}

impl Drop for LogFile {
    fn drop(&mut self) {
        self.close();
    }
}

fn open_append(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

struct Writer {
    path: PathBuf,
    out: BufWriter<File>,
    /// The file's size with what is buffered.
    size: u64,
    options: LogFileOptions,
}

impl Writer {
    fn run(mut self, rx: &Receiver<Msg>) {
        // When the oldest line not yet written arrived.
        let mut held_since: Option<Instant> = None;
        loop {
            let msg = match held_since {
                Some(t) => rx.recv_timeout(FLUSH_EVERY.saturating_sub(t.elapsed())),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match msg {
                Ok(Msg::Line(line)) => {
                    self.line(&line);
                    held_since.get_or_insert_with(Instant::now);
                    if held_since.is_some_and(|t| t.elapsed() >= FLUSH_EVERY) {
                        let _ = self.out.flush();
                        held_since = None;
                    }
                }
                Ok(Msg::Flush(ack)) => {
                    let _ = self.out.flush();
                    held_since = None;
                    let _ = ack.send(());
                }
                Ok(Msg::Close(ack)) => {
                    let _ = self.out.flush();
                    let _ = ack.send(());
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.out.flush();
                    held_since = None;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = self.out.flush();
                    return;
                }
            }
        }
    }

    fn line(&mut self, line: &str) {
        if self
            .out
            .write_all(line.as_bytes())
            .and_then(|()| self.out.write_all(b"\n"))
            .is_ok()
        {
            self.size += line.len() as u64 + 1;
        }
        if self.options.max_bytes > 0 && self.size >= self.options.max_bytes {
            self.trim();
        }
    }

    /// Cuts the file to its newest half. On failure it goes on appending and tries again after
    /// another half.
    fn trim(&mut self) {
        let _ = self.out.flush();
        match trim_file(&self.path, self.options.max_bytes / 2) {
            Ok((file, size)) => {
                self.out = BufWriter::with_capacity(self.options.buffer_bytes.max(1), file);
                self.size = size;
            }
            Err(_) => self.size = self.options.max_bytes / 2,
        }
    }
}

/// Keeps the last `keep` bytes of `path` from the first whole line in them, and returns the file
/// opened for appending with its new size.
fn trim_file(path: &Path, keep: u64) -> io::Result<(File, u64)> {
    let mut src = File::open(path)?;
    let len = src.metadata()?.len();
    src.seek(SeekFrom::Start(len.saturating_sub(keep)))?;
    let mut src = BufReader::new(src);
    if len > keep {
        src.read_until(b'\n', &mut Vec::new())?;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".trim");
    let tmp = path.with_file_name(name);
    let kept = {
        let mut out = BufWriter::new(File::create(&tmp)?);
        let kept = io::copy(&mut src, &mut out)?;
        out.flush()?;
        kept
    };
    std::fs::rename(&tmp, path)?;
    Ok((open_append(path)?, kept))
}
