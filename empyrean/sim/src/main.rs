//! `empyrean-sim`: a whole Empyrean world on a virtual clock, with no socket and no database
//! files, stepped by a client in another process over its standard input and output.
//!
//! The world is the test kit's [`TestServer`] on the retail dats and a world pack: the server's
//! own code, its clock a [`VirtualClock`](empyrean_common::clock::VirtualClock) that moves only
//! when the client asks for ticks, so a run goes as fast as the two processes can work. The
//! client's datagrams are carried as the retail wire has them (see [`pipe`]). One character is
//! made at start from a Pyreal character backup ([`import`]) and placed where the run begins;
//! what the server knows about it is written back as facts ([`facts`]).
//!
//! ```text
//! empyrean-sim --dats <dir> --pack <world.pack> --character <backup.json>
//!              --at "<cell> <x> <y> <z> [<qw> <qx> <qy> <qz>]" [--seed <n>] [--log <file>]
//!              [--world-name <name>] [--console "<line>"]... [--what-if no-traps|debug-spells]
//! ```
//!
//! Nothing here opens a port or reads or writes any file but those named.

mod facts;
mod import;
mod pipe;

use std::io::{self, BufReader, BufWriter, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use empyrean_command::command_manager::{self, WorldCommand};
use empyrean_common::era::EraExt;
use empyrean_common::master_configuration::MasterConfiguration;
use empyrean_common::thread_safe_random::ThreadSafeRandom;
use empyrean_content::PackContent;
use empyrean_dat::{DatManager, RealDats};
use empyrean_entity::enums::AccessLevel;
use empyrean_entity::Position;
use empyrean_net::PortKind;
use empyrean_testkit::{EmptyShard, TestServer};
use empyrean_world::managers::guid_manager;

/// The account the character is made on, and its password.
const ACCOUNT: &str = "sim";
const PASSWORD: &str = "sim";

/// Where the client is on the in-memory network.
const CLIENT: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 1, 2)), 50_000);

#[derive(Debug, Default)]
struct Args {
    dats: PathBuf,
    pack: PathBuf,
    character: PathBuf,
    at: String,
    seed: u64,
    log: Option<PathBuf>,
    console: Vec<String>,
    world_name: String,
    /// What-ifs: `no-traps` (no pressure plate fires) and `debug-spells` (the facts tell where
    /// each of the character's spell projectiles stopped).
    what_if: Vec<String>,
}

fn args() -> Result<Args, String> {
    let mut a = Args {
        seed: TestServer::SEED,
        world_name: "Sim".to_owned(),
        ..Args::default()
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--dats" => a.dats = value()?.into(),
            "--pack" => a.pack = value()?.into(),
            "--character" => a.character = value()?.into(),
            "--at" => a.at = value()?,
            "--seed" => a.seed = value()?.parse().map_err(|_| "--seed is not a number")?,
            "--log" => a.log = Some(value()?.into()),
            "--console" => a.console.push(value()?),
            "--world-name" => a.world_name = value()?,
            "--what-if" => match value()?.as_str() {
                w @ ("no-traps" | "debug-spells") => a.what_if.push(w.to_owned()),
                other => return Err(format!("no what-if is called {other}")),
            },
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if a.dats.as_os_str().is_empty() || a.pack.as_os_str().is_empty() {
        return Err("--dats and --pack are needed".into());
    }
    if a.character.as_os_str().is_empty() || a.at.is_empty() {
        return Err("--character and --at are needed".into());
    }
    Ok(a)
}

/// `<cell> <x> <y> <z> [<qw> <qx> <qy> <qz>]`, the cell in hex.
fn place(text: &str) -> Result<Position, String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let cell = words
        .first()
        .map(|c| c.trim_start_matches("0x").trim_start_matches("0X"))
        .and_then(|c| u32::from_str_radix(c, 16).ok())
        .ok_or("--at needs a cell in hex")?;
    let n = |i: usize, d: f32| -> Result<f32, String> {
        words.get(i).map_or(Ok(d), |w| {
            w.parse().map_err(|_| format!("--at: {w} is not a number"))
        })
    };
    let (x, y, z) = (n(1, 0.0)?, n(2, 0.0)?, n(3, 0.0)?);
    let (qw, qx, qy, qz) = (n(4, 1.0)?, n(5, 0.0)?, n(6, 0.0)?, n(7, 0.0)?);
    Ok(Position::from_components(
        cell, x, y, z, qx, qy, qz, qw, false,
    ))
}

/// The server's log, to a file of the run's (standard output is the pipe).
struct FileLog(Mutex<BufWriter<std::fs::File>>);

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record<'_>) {
        if self.enabled(r.metadata()) {
            if let Ok(mut f) = self.0.lock() {
                let _ = writeln!(f, "{} {}: {}", r.level(), r.target(), r.args());
            }
        }
    }
    fn flush(&self) {
        if let Ok(mut f) = self.0.lock() {
            let _ = f.flush();
        }
    }
}

/// What the console said since the last call, to the log: it is captured for the whole run,
/// since standard output is the pipe.
fn console_said() {
    for said in command_manager::take_console_output() {
        log::info!("console said: {said}");
    }
    command_manager::start_console_capture();
}

/// Run `lines` at the server's console, in order.
fn console(ts: &mut TestServer, lines: &[String]) {
    let queued: std::cell::RefCell<Vec<WorldCommand>> = std::cell::RefCell::default();
    for line in lines {
        log::info!("console: {line}");
        command_manager::submit_console_line(line, &|c| {
            queued.borrow_mut().push(c);
            true
        });
    }
    for c in queued.into_inner() {
        c(&mut ts.world);
    }
    console_said();
}

/// The world, the character made and the facts' tap.
fn start(a: &Args) -> Result<(TestServer, facts::Tap, String), String> {
    let source = RealDats::open(&a.dats).map_err(|e| format!("{}: {e}", a.dats.display()))?;
    let dats = DatManager::initialize(Arc::new(source)).map_err(|e| e.to_string())?;
    let pack = PackContent::open(&a.pack).map_err(|e| format!("{}: {e}", a.pack.display()))?;
    let at = place(&a.at)?;
    let mut config = MasterConfiguration::default();
    config.server.world_name.clone_from(&a.world_name);
    let mut ts = TestServer::with_config(dats, config, |w| {
        w.content = Arc::new(pack);
        // The world plays its pack's era, as the server does.
        w.era = w.content.era().rules();
        guid_manager::initialize(w, &mut EmptyShard);
        let _ = w.auth.lock().create_account(
            ACCOUNT,
            PASSWORD,
            AccessLevel::Player,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        );
    });
    ThreadSafeRandom::seed(a.seed);
    command_manager::initialize(None);
    command_manager::start_console_capture();
    console(&mut ts, &a.console);
    let made = import::import(&mut ts.world, ACCOUNT, &a.character, &at)?;
    log::info!(
        "made {} (level {}), {} items, {} stood in for, {} left out",
        made.name,
        made.level,
        made.items,
        made.stood_in.len(),
        made.left_out.len()
    );
    let hello = serde_json::json!({
        "account": ACCOUNT,
        "password": PASSWORD,
        "character": made.name,
        "level": made.level,
        "host": ts.server_addr(PortKind::C2S).ip().to_string(),
        "port": ts.server_addr(PortKind::C2S).port(),
        "client": CLIENT.to_string(),
        "items": made.items,
        "stood_in": made.stood_in,
        "left_out": made.left_out,
        "seed": a.seed,
        "what_if": a.what_if,
    })
    .to_string();
    Ok((ts, facts::Tap::new(made.guid), hello))
}

fn run(a: &Args, out: &mut impl Write) -> Result<(), String> {
    let (mut ts, mut tap, hello) = start(a)?;
    let player = tap.player();
    let no_traps = a.what_if.iter().any(|w| w == "no-traps");
    if a.what_if.iter().any(|w| w == "debug-spells") {
        tap.follow_spells();
    }
    pipe::write_hello(out, &hello).map_err(|e| e.to_string())?;
    let mut input = BufReader::new(io::stdin().lock());
    let s2c = ts.server_addr(PortKind::S2C);
    let mut facts = Vec::new();
    loop {
        match pipe::read_request(&mut input).map_err(|e| e.to_string())? {
            None => return Ok(()),
            Some(pipe::Request::Quit) => {
                pipe::write_bye(out).map_err(|e| e.to_string())?;
                return Ok(());
            }
            Some(pipe::Request::Step {
                ticks,
                datagrams,
                console: lines,
            }) => {
                console(&mut ts, &lines);
                for (port, bytes) in datagrams {
                    let kind = if port == 1 {
                        PortKind::S2C
                    } else {
                        PortKind::C2S
                    };
                    ts.send_datagram(CLIENT, kind, bytes);
                }
                facts.clear();
                for _ in 0..ticks {
                    if no_traps {
                        facts::disarm_plates(&mut ts.world, player);
                    }
                    ts.step();
                    tap.after_tick(&ts.world, ts.seconds(), &mut facts);
                }
                console_said();
                let back: Vec<(pipe::Port, Vec<u8>)> = ts
                    .take_datagrams(CLIENT)
                    .into_iter()
                    .map(|(from, bytes)| (u8::from(from == s2c), bytes))
                    .collect();
                pipe::write_reply(out, ts.seconds(), &back, &facts).map_err(|e| e.to_string())?;
            }
        }
    }
}

fn main() -> ExitCode {
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("empyrean-sim: {e}");
            return ExitCode::from(2);
        }
    };
    if let Some(path) = &a.log {
        match std::fs::File::create(path) {
            Ok(f) => {
                let _ =
                    log::set_logger(Box::leak(Box::new(FileLog(Mutex::new(BufWriter::new(f))))));
                log::set_max_level(log::LevelFilter::Info);
            }
            Err(e) => eprintln!("empyrean-sim: {}: {e}", path.display()),
        }
    }
    let mut out = BufWriter::new(io::stdout().lock());
    let result = run(&a, &mut out);
    log::logger().flush();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = pipe::write_error(&mut out, &e);
            eprintln!("empyrean-sim: {e}");
            ExitCode::FAILURE
        }
    }
}
