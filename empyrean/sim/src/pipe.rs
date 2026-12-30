//! The pipe between the simulation server and the client that steps it. Little-endian frames:
//!
//! - From the client, `S`: the server ticks to run (`u32`), the client's datagrams since the
//!   last step (`u32` count, each a port byte, 0 for the server's port and 1 for the port after
//!   it, then `u32` length and bytes), and console lines to run first (`u32` count, each `u32`
//!   length and text). `Q` ends the run.
//! - From the server, `H` once at the start: `u32` length and a JSON object naming the account,
//!   password, character and address to log in with. After each step `R`: the server's virtual
//!   seconds (`f64`), its datagrams to the client (as the client's, the port byte naming the port
//!   it left by), and the facts it noticed (`u32` count, each `u32` length and a JSON object).
//!   `E` with a `u32` length and text when it cannot go on; `B` after `Q`.

use std::io::{self, Read, Write};

/// A server port: 0 the one logins go to, 1 the one after it.
pub type Port = u8;

/// One request from the client.
#[derive(Debug)]
pub enum Request {
    Step {
        ticks: u32,
        datagrams: Vec<(Port, Vec<u8>)>,
        console: Vec<String>,
    },
    Quit,
}

fn read_u8(r: &mut impl Read) -> io::Result<u8> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_bytes(r: &mut impl Read) -> io::Result<Vec<u8>> {
    let n = read_u32(r)? as usize;
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    Ok(b)
}

/// The next request, or `None` when the client has closed the pipe.
///
/// # Errors
/// A frame that does not read.
pub fn read_request(r: &mut impl Read) -> io::Result<Option<Request>> {
    let tag = match read_u8(r) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    };
    match tag {
        b'S' => {
            let ticks = read_u32(r)?;
            let n = read_u32(r)?;
            let mut datagrams = Vec::with_capacity(n as usize);
            for _ in 0..n {
                let port = read_u8(r)?;
                datagrams.push((port, read_bytes(r)?));
            }
            let n = read_u32(r)?;
            let mut console = Vec::with_capacity(n as usize);
            for _ in 0..n {
                console.push(String::from_utf8_lossy(&read_bytes(r)?).into_owned());
            }
            Ok(Some(Request::Step {
                ticks,
                datagrams,
                console,
            }))
        }
        b'Q' => Ok(Some(Request::Quit)),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown request {other}"),
        )),
    }
}

fn write_bytes(w: &mut impl Write, b: &[u8]) -> io::Result<()> {
    let n = u32::try_from(b.len()).map_err(|_| io::Error::other("frame too long"))?;
    w.write_all(&n.to_le_bytes())?;
    w.write_all(b)
}

/// The start-up frame.
///
/// # Errors
/// A failed write.
pub fn write_hello(w: &mut impl Write, json: &str) -> io::Result<()> {
    w.write_all(b"H")?;
    write_bytes(w, json.as_bytes())?;
    w.flush()
}

/// A step's answer.
///
/// # Errors
/// A failed write.
pub fn write_reply(
    w: &mut impl Write,
    seconds: f64,
    datagrams: &[(Port, Vec<u8>)],
    facts: &[String],
) -> io::Result<()> {
    w.write_all(b"R")?;
    w.write_all(&seconds.to_le_bytes())?;
    let n = u32::try_from(datagrams.len()).map_err(|_| io::Error::other("too many datagrams"))?;
    w.write_all(&n.to_le_bytes())?;
    for (port, bytes) in datagrams {
        w.write_all(&[*port])?;
        write_bytes(w, bytes)?;
    }
    let n = u32::try_from(facts.len()).map_err(|_| io::Error::other("too many facts"))?;
    w.write_all(&n.to_le_bytes())?;
    for f in facts {
        write_bytes(w, f.as_bytes())?;
    }
    w.flush()
}

/// Why the server stopped, then nothing more.
///
/// # Errors
/// A failed write.
pub fn write_error(w: &mut impl Write, text: &str) -> io::Result<()> {
    w.write_all(b"E")?;
    write_bytes(w, text.as_bytes())?;
    w.flush()
}

/// The answer to `Q`.
///
/// # Errors
/// A failed write.
pub fn write_bye(w: &mut impl Write) -> io::Result<()> {
    w.write_all(b"B")?;
    w.flush()
}
