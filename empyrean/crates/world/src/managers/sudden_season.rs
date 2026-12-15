//! Not ACE (V-sudden-season): the Sudden Season winter, the December 1999 snow, served as Region records.
//!
//! A world with `[sudden_season] winter` on serves winter versions of its Region records, and the
//! snowfall its sky hangs, in the layer the host lays over its data overlay
//! ([`crate::managers::world_starts::served_overlay`]) as the overlay's next iteration: a retail
//! client and the Dereth client are patched with them as with the rest of the overlay.
//!
//! - **Ground:** every land terrain type takes Snow's ground and the rock types take Ice's, in each
//!   Region the files hold (`0x13000000`, and before Throne of Destiny also `0x130F0000`, the
//!   palette-shift and texture-merging surfaces). Water, lava, roads, Obsidian Plain and the icy
//!   types keep theirs; names and indices stay.
//! - **Sky:** each Rainy day loses its rain and lightning and becomes Snowy, every third one
//!   Blizzard, with white daytime fog (a blizzard's closes in to 10-150 m); Cloudy days snow
//!   lightly for part of the day. Each snows from a sky object hung first in its day.
//! - **Snowfall:** three setups of the world's own (snow, flurries, blizzard) at ids no file from
//!   launch to the end of retail uses, each with a script of four emitters that ride with the sky
//!   round the viewer.
//!
//! No cell, scene type or collision changes, and the server reads nothing it changes.
//!
//! The data patch can't take a record back, so a world that served the winter and has it switched
//! off serves the Regions as its files have them, as the next iteration: a client holding the
//! winter is sent them, and the snowfall stays served, unused.

use std::path::Path;
use std::sync::Arc;

use dereth_assets::motion::{PhysicsScript, ScriptStep};
use dereth_assets::{AnimHook, Decode as _, HookData, ParticleEmitterInfo, Region, Setup};
use dereth_dat::locate::ModernDat;
use dereth_dat::overlay::OverlayDir;
use dereth_dat::revise::Laid;
use dereth_dat::{ContainerEra, DatFile};
use dereth_primitives::records::HookCreateParticle;
use dereth_primitives::{DataId, Frame, Quat, Vec3};

/// The Region records a world may hold: the one of every era, and the texture-merging one of the
/// files before Throne of Destiny.
pub const REGIONS: [DataId; 2] = [DataId(0x1300_0000), DataId(0x130F_0000)];

/// A snowfall: its setup, script and emitter ids, and how its snow falls.
#[derive(Debug, Clone, Copy)]
pub struct Snowfall {
    pub setup: DataId,
    pub script: DataId,
    pub emitter: DataId,
    /// Seconds between flakes, per emitter.
    birthrate: f64,
    max_particles: i32,
    /// Seconds a flake lives.
    lifespan: f64,
    /// Metres a second: east, north, up.
    velocity: (f32, f32, f32),
    /// The range the velocity is scaled by.
    spread: (f32, f32),
}

/// Steady snow, on Snowy days.
pub const SNOW: Snowfall = Snowfall {
    setup: DataId(0x0200_FE81),
    script: DataId(0x3300_FE81),
    emitter: DataId(0x3200_FE81),
    birthrate: 0.06,
    max_particles: 140,
    lifespan: 9.0,
    velocity: (0.4, -0.6, -2.4),
    spread: (0.7, 1.3),
};

/// Light flurries, part of a Cloudy day.
pub const FLURRIES: Snowfall = Snowfall {
    setup: DataId(0x0200_FE82),
    script: DataId(0x3300_FE82),
    emitter: DataId(0x3200_FE82),
    birthrate: 0.45,
    max_particles: 28,
    lifespan: 11.0,
    velocity: (0.2, -0.4, -1.8),
    spread: (0.7, 1.3),
};

/// Wind-driven snow, on Blizzard days.
pub const BLIZZARD: Snowfall = Snowfall {
    setup: DataId(0x0200_FE83),
    script: DataId(0x3300_FE83),
    emitter: DataId(0x3200_FE83),
    birthrate: 0.012,
    max_particles: 320,
    lifespan: 3.5,
    velocity: (8.5, -2.5, -6.5),
    spread: (0.7, 1.4),
};

/// The three snowfalls.
pub const SNOWFALLS: [Snowfall; 3] = [SNOW, FLURRIES, BLIZZARD];

/// The sky setup each snowfall's is made from: the lightning, an empty anchor with a script.
const ANCHOR: DataId = DataId(0x0200_0588);
/// The snow puff pictures, low and high detail.
const FLAKE: (DataId, DataId) = (DataId(0x0100_1165), DataId(0x0100_1166));
/// Where a script's four emitters sit round the sky object, metres.
const EMITTER_OFFSETS: [(f32, f32, f32); 4] = [
    (-10.0, -10.0, 8.0),
    (10.0, -10.0, 8.0),
    (10.0, 10.0, 8.0),
    (-10.0, 10.0, 8.0),
];
/// How far round an emitter a flake starts, metres: in a shell, since the emitters have no axis.
const SPAWN_RANGE: (f32, f32) = (2.0, 24.0);

// Terrain types by index, the same in every era.
const ICE: u32 = 2;
const SNOW_TYPE: u32 = 15;
/// BarrenRock, SedimentaryRock, SemiBarrenRock: they take Ice's ground.
const ROCK: [u32; 3] = [0, 13, 14];
/// Ice, Obsidian Plain, Snow, the waters, the lava, BlueIce, and the roads (32 and past).
const KEPT: [u32; 13] = [2, 6, 15, 16, 17, 18, 19, 20, 22, 25, 26, 27, 32];

/// A rain layer scrolls at least this fast; cloud layers drift at about a hundredth of it.
const RAIN_SCROLL: f32 = 1.0;
/// The lightning setups and, from February 2000, the rain emitter's.
const STORM_SETUPS: [u32; 4] = [0x0200_0588, 0x0200_0589, 0x0200_058B, 0x0200_0BA6];
/// A time of day this bright is daytime.
const DAYLIGHT: f32 = 0.7;
const SNOW_FOG: u32 = 0xFFD8_DCE4;
const BLIZZARD_FOG: u32 = 0xFFE0_E3EA;
const BLIZZARD_FOG_RANGE: (f32, f32) = (10.0, 150.0);
/// The part of a Cloudy day its flurries fall in.
const FLURRY_WINDOW: (f32, f32) = (0.30, 0.60);

/// The setting that switches the winter on: `[sudden_season] winter`.
#[must_use]
pub fn configured() -> bool {
    empyrean_common::config_manager::ConfigManager::try_config()
        .is_some_and(|c| c.sudden_season.winter)
}

/// Whether the layer in `served` holds the winter's snowfall: the world served the winter there.
#[must_use]
pub fn served_winter(served: &Path) -> bool {
    OverlayDir::new(served)
        .ok()
        .filter(|d| d.holds(ModernDat::Portal))
        .and_then(|d| d.open(ModernDat::Portal).ok())
        .is_some_and(|f| f.base_entry(SNOW.setup).is_some())
}

/// Whether a world lays the winter's records: it is switched on, or was served in `served`.
#[must_use]
pub fn wanted(winter: bool, served: &Path) -> bool {
    winter || served_winter(served)
}

/// The records the winter lays over the data overlay `overlay` (whose base files are `bases`):
/// with `winter` on, the snowfall and each Region made winter; off, when `served` held the winter,
/// the snowfall and each Region as the overlay reads it; else none.
///
/// # Errors
/// The overlay won't open over the base portal file, a record of its holds a snowfall's id, or
/// a Region doesn't read as one.
pub fn records(
    bases: &[(ModernDat, DatFile)],
    overlay: &Path,
    served: &Path,
    winter: bool,
) -> Result<Vec<Laid>, String> {
    if !wanted(winter, served) {
        return Ok(Vec::new());
    }
    let Some((_, base)) = bases.iter().find(|(t, _)| *t == ModernDat::Portal) else {
        return Ok(Vec::new());
    };
    let layer = OverlayDir::new(overlay)
        .and_then(|d| d.layer_over(ModernDat::Portal, base, None))
        .map_err(|e| format!("{}: {e}", overlay.display()))?;
    if let Some(l) = &layer {
        if let Some(s) = SNOWFALLS.iter().find(|s| {
            [s.setup, s.script, s.emitter]
                .iter()
                .any(|id| l.record(*id).is_some())
        }) {
            return Err(format!(
                "the data overlay holds a record at the snowfall's {:08X}",
                s.setup.raw()
            ));
        }
    }
    let portal = layer.map_or_else(|| base.base(), |l| base.layered(Arc::new(l)));
    let mut laid: Vec<Laid> = snowfall_records(&portal)?
        .into_iter()
        .map(|(id, payload)| Laid {
            target: ModernDat::Portal,
            id,
            payload,
        })
        .collect();
    for id in REGIONS {
        let Ok(bytes) = portal.read(id) else {
            continue;
        };
        let payload = if winter {
            winter_region(id, &bytes, portal.era())
                .map_err(|e| format!("Region {:08X}: {e}", id.raw()))?
        } else {
            bytes
        };
        laid.push(Laid {
            target: ModernDat::Portal,
            id,
            payload,
        });
    }
    Ok(laid)
}

/// The three snowfalls' setups, scripts and emitters, in `portal`'s layout: each setup is the
/// file's own lightning anchor with the snowfall's script.
///
/// # Errors
/// The file has no lightning anchor, or it doesn't read.
pub fn snowfall_records(portal: &DatFile) -> Result<Vec<(DataId, Vec<u8>)>, String> {
    let era = portal.era();
    let bytes = portal
        .read(ANCHOR)
        .map_err(|e| format!("setup {:08X}: {e}", ANCHOR.raw()))?;
    let anchor = Setup::decode_payload_in(era, ANCHOR, &bytes)
        .map_err(|e| format!("setup {:08X}: {e}", ANCHOR.raw()))?;
    let mut out = Vec::new();
    for s in SNOWFALLS {
        let setup = Setup {
            id: s.setup,
            default_script_id: s.script,
            ..anchor.clone()
        };
        out.push((s.setup, setup.encode()));
        out.push((s.script, snowfall_script(&s).encode()));
        out.push((s.emitter, snowfall_emitter(&s).encode()));
    }
    Ok(out)
}

fn snowfall_script(s: &Snowfall) -> PhysicsScript {
    PhysicsScript {
        id: s.script,
        script_data: EMITTER_OFFSETS
            .iter()
            .map(|&(x, y, z)| ScriptStep {
                start_time: 0.0,
                hook: AnimHook {
                    hook_type: 13,
                    direction: 0,
                    data: HookData::CreateParticle(HookCreateParticle {
                        emitter_info_id: s.emitter,
                        part_index: u32::MAX,
                        offset: Frame {
                            origin: Vec3::new(x, y, z),
                            rotation: Quat::IDENTITY,
                        },
                        emitter_id: 0,
                    }),
                },
            })
            .collect(),
    }
}

fn snowfall_emitter(s: &Snowfall) -> ParticleEmitterInfo {
    let zero = Vec3::new(0.0, 0.0, 0.0);
    ParticleEmitterInfo {
        id: s.emitter,
        unknown_skipped: 0,
        emitter_type: 1,
        particle_type: 2,
        gfxobj_id: FLAKE.0,
        hw_gfxobj_id: FLAKE.1,
        birthrate: s.birthrate,
        max_particles: s.max_particles,
        initial_particles: s.max_particles / 2,
        total_particles: 0,
        total_seconds: 0.0,
        lifespan: s.lifespan,
        lifespan_rand: 0.0,
        offset_dir: zero,
        min_offset: SPAWN_RANGE.0,
        max_offset: SPAWN_RANGE.1,
        a: Vec3::new(s.velocity.0, s.velocity.1, s.velocity.2),
        min_a: s.spread.0,
        max_a: s.spread.1,
        b: zero,
        min_b: 1.0,
        max_b: 1.0,
        c: zero,
        min_c: 1.0,
        max_c: 1.0,
        start_scale: 1.0,
        final_scale: 1.0,
        scale_rand: 0.3,
        start_trans: 0.0,
        final_trans: 0.0,
        trans_rand: 0.25,
        is_parent_local: 1,
    }
}

/// Region record `id`, `bytes` in the files of `era`, made winter (as the module says). Everything
/// else in it stays byte for byte.
///
/// # Errors
/// The record doesn't read as a Region, its sky doesn't write back as it was, or its Snow and Ice
/// aren't where every era has them.
pub fn winter_region(id: DataId, bytes: &[u8], era: ContainerEra) -> Result<Vec<u8>, String> {
    let region = Region::decode_payload_in(era, id, bytes).map_err(|e| e.to_string())?;
    let names = |i: u32| {
        region
            .terrain_types
            .get(i as usize)
            .map(|t| t.terrain_name.as_str())
    };
    if names(ICE) != Some("Ice") || names(SNOW_TYPE) != Some("Snow") {
        return Err("its terrain types 2 and 15 aren't Ice and Snow".to_owned());
    }
    let walked = walk(bytes, era)?;
    let mut out = bytes.to_vec();
    for entries in &walked.ground {
        snow_ground(&mut out, entries, walked.entry_size)?;
    }
    let mut sky = walked.sky.clone();
    let props = sky.weather_properties();
    sky.make_winter(props);
    let mut written = out[..walked.sky_at].to_vec();
    sky.write(&mut written);
    written.extend_from_slice(&out[walked.sky_end..]);
    Ok(written)
}

/// Each land entry of a ground table (`entries`: each entry's offset, its terrain type first) given
/// the rest of Snow's entry, or Ice's for rock.
fn snow_ground(out: &mut [u8], entries: &[usize], size: usize) -> Result<(), String> {
    let kind = |out: &[u8], at: usize| {
        u32::from_le_bytes([out[at], out[at + 1], out[at + 2], out[at + 3]])
    };
    let find = |t: u32| entries.iter().copied().find(|&at| kind(out, at) == t);
    let (Some(snow), Some(ice)) = (find(SNOW_TYPE), find(ICE)) else {
        return Err("a ground table has no Snow or Ice".to_owned());
    };
    let body = |at: usize| out[at + 4..at + size].to_vec();
    let (snow, ice) = (body(snow), body(ice));
    for &at in entries {
        let t = kind(out, at);
        if KEPT.contains(&t) || t >= 32 {
            continue;
        }
        let from = if ROCK.contains(&t) { &ice } else { &snow };
        out[at + 4..at + size].copy_from_slice(from);
    }
    Ok(())
}

/// Where a Region's parts lie: its sky, read, and each ground table's entries.
struct Walked {
    sky_at: usize,
    sky_end: usize,
    sky: Sky,
    ground: Vec<Vec<usize>>,
    entry_size: usize,
}

/// A record being read for where its parts lie.
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn u32(&mut self) -> Result<u32, String> {
        let b = self
            .buf
            .get(self.pos..self.pos + 4)
            .ok_or("the record ends early")?;
        self.pos += 4;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn count(&mut self) -> Result<usize, String> {
        self.u32().map(|n| n as usize)
    }
    fn skip(&mut self, n: usize) -> Result<(), String> {
        if self.pos + n > self.buf.len() {
            return Err("the record ends early".to_owned());
        }
        self.pos += n;
        Ok(())
    }
    /// A string's bytes as stored, its padding to four passed.
    fn string(&mut self) -> Result<Vec<u8>, String> {
        let b = self
            .buf
            .get(self.pos..self.pos + 2)
            .ok_or("the record ends early")?;
        self.pos += 2;
        let mut n = usize::from(u16::from_le_bytes([b[0], b[1]]));
        if n == 0xFFFF {
            n = self.count()?;
        }
        let s = self
            .buf
            .get(self.pos..self.pos + n)
            .ok_or("the record ends early")?
            .to_vec();
        self.pos += n;
        self.pos = (self.pos + 3) & !3;
        Ok(s)
    }
}

/// A Region's layout walked. A sky object takes 9 words from August 2012 (its particle script),
/// else 8: a later file's is tried with 9 first, as the reader does.
fn walk(bytes: &[u8], era: ContainerEra) -> Result<Walked, String> {
    match era {
        ContainerEra::Classic => walk_with(bytes, 8),
        _ => walk_with(bytes, 9).or_else(|_| walk_with(bytes, 8)),
    }
}

fn walk_with(bytes: &[u8], words: usize) -> Result<Walked, String> {
    let mut r = Reader { buf: bytes, pos: 0 };
    r.skip(12)?;
    r.string()?;
    r.skip(8 * 4 + 256 * 4)?;
    r.skip(20)?;
    r.string()?;
    for _ in 0..r.count()? {
        r.skip(8)?;
        r.string()?;
    }
    for _ in 0..r.count()? {
        r.string()?;
    }
    for _ in 0..r.count()? {
        r.skip(4)?;
        r.string()?;
    }
    let mask = r.u32()?;
    if mask & 0x10 == 0 {
        return Err("it has no sky".to_owned());
    }
    let sky_at = r.pos;
    let sky = Sky::read(&mut r, words)?;
    let sky_end = r.pos;
    let mut check = bytes[..sky_at].to_vec();
    sky.write(&mut check);
    if check[sky_at..] != bytes[sky_at..sky_end] {
        return Err("its sky doesn't write back as it was".to_owned());
    }
    if mask & 0x01 != 0 {
        for _ in 0..r.count()? {
            r.skip(4)?;
            let n = r.count()?;
            r.skip(20 * n)?;
        }
    }
    if mask & 0x02 != 0 {
        for _ in 0..r.count()? {
            r.skip(4)?;
            let n = r.count()?;
            r.skip(4 * n)?;
        }
    }
    for _ in 0..r.count()? {
        r.string()?;
        r.skip(4)?;
        let n = r.count()?;
        r.skip(4 * n)?;
    }
    let (ground, entry_size) = if r.u32()? == 0 {
        // Texture merging: the corner, side and road maps, then one entry of 11 words a type.
        r.skip(4)?;
        for _ in 0..3 {
            let n = r.count()?;
            r.skip(8 * n)?;
        }
        let mut table = Vec::new();
        for _ in 0..r.count()? {
            table.push(r.pos);
            r.skip(44)?;
        }
        (vec![table], 44)
    } else {
        // Palette shifting: per texture, its sub-palettes, road codes, then (type, palette).
        let mut tables = Vec::new();
        for _ in 0..r.count()? {
            r.skip(4)?;
            let subs = r.count()?;
            r.skip(8 * subs)?;
            for _ in 0..r.count()? {
                r.skip(4 + 4 * subs)?;
            }
            let mut table = Vec::new();
            for _ in 0..r.count()? {
                table.push(r.pos);
                r.skip(8)?;
            }
            tables.push(table);
        }
        (tables, 8)
    };
    if mask & 0x200 != 0 {
        r.skip(24)?;
    }
    if r.pos != bytes.len() {
        return Err(format!("{} bytes past its end", bytes.len() - r.pos));
    }
    Ok(Walked {
        sky_at,
        sky_end,
        sky,
        ground,
        entry_size,
    })
}

/// A Region's sky, as stored.
#[derive(Clone)]
struct Sky {
    /// The two tick sizes.
    head: [u32; 4],
    /// Words a sky object takes.
    words: usize,
    groups: Vec<DayGroup>,
}

#[derive(Clone)]
struct DayGroup {
    chance: u32,
    name: Vec<u8>,
    objects: Vec<Vec<u32>>,
    /// Each time of day's 11 words and its replacements' 6 words each.
    times: Vec<([u32; 11], Vec<[u32; 6]>)>,
}

// Sky object words.
const O_BEGIN: usize = 0;
const O_END: usize = 1;
const O_VELOCITY_Y: usize = 5;
const O_GFX: usize = 6;
// Time-of-day words.
const T_DIR_BRIGHT: usize = 1;
const T_MIN_FOG: usize = 7;
const T_MAX_FOG: usize = 8;
const T_FOG_COLOR: usize = 9;
const T_FOG_MODE: usize = 10;

impl Sky {
    fn read(r: &mut Reader<'_>, words: usize) -> Result<Self, String> {
        let head = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
        let mut groups = Vec::new();
        for _ in 0..r.count()? {
            let chance = r.u32()?;
            let name = r.string()?;
            let mut objects = Vec::new();
            for _ in 0..r.count()? {
                objects.push((0..words).map(|_| r.u32()).collect::<Result<_, _>>()?);
            }
            let mut times = Vec::new();
            for _ in 0..r.count()? {
                let mut t = [0; 11];
                for w in &mut t {
                    *w = r.u32()?;
                }
                let mut replaces = Vec::new();
                for _ in 0..r.count()? {
                    let mut x = [0; 6];
                    for w in &mut x {
                        *w = r.u32()?;
                    }
                    replaces.push(x);
                }
                times.push((t, replaces));
            }
            groups.push(DayGroup {
                chance,
                name,
                objects,
                times,
            });
        }
        Ok(Self {
            head,
            words,
            groups,
        })
    }

    /// The sky appended to `out`, which holds the record before it.
    fn write(&self, out: &mut Vec<u8>) {
        let u32 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
        for w in self.head {
            u32(out, w);
        }
        u32(out, len(self.groups.len()));
        for g in &self.groups {
            u32(out, g.chance);
            match u16::try_from(g.name.len()) {
                Ok(n) if n != 0xFFFF => out.extend_from_slice(&n.to_le_bytes()),
                _ => {
                    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
                    u32(out, len(g.name.len()));
                }
            }
            out.extend_from_slice(&g.name);
            while !out.len().is_multiple_of(4) {
                out.push(0);
            }
            u32(out, len(g.objects.len()));
            for o in &g.objects {
                for w in o {
                    u32(out, *w);
                }
            }
            u32(out, len(g.times.len()));
            for (t, replaces) in &g.times {
                for w in t {
                    u32(out, *w);
                }
                u32(out, len(replaces.len()));
                for x in replaces {
                    for w in x {
                        u32(out, *w);
                    }
                }
            }
        }
    }

    /// The properties the sky's own weather setups carry (its lightning's), else 1.
    fn weather_properties(&self) -> u32 {
        self.groups
            .iter()
            .flat_map(|g| &g.objects)
            .find(|o| o[O_GFX] == ANCHOR.raw())
            .map_or(1, |o| o[o.len() - 1])
    }

    fn make_winter(&mut self, props: u32) {
        let mut rainy = 0;
        for g in &mut self.groups {
            match name_of(&g.name) {
                b"Rainy" => {
                    rainy += 1;
                    let blizzard = rainy % 3 == 0;
                    g.objects_without(is_rain);
                    let (name, fall, fog): (&[u8], _, _) = if blizzard {
                        (b"Blizzard", BLIZZARD, BLIZZARD_FOG)
                    } else {
                        (b"Snowy", SNOW, SNOW_FOG)
                    };
                    g.rename(name);
                    g.hang(&fall, (0.0, 0.0), self.words, props);
                    g.white_fog(fog, blizzard.then_some(BLIZZARD_FOG_RANGE));
                }
                b"Cloudy" => g.hang(&FLURRIES, FLURRY_WINDOW, self.words, props),
                _ => {}
            }
        }
    }
}

fn len(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// A stored name without the terminator some carry.
fn name_of(stored: &[u8]) -> &[u8] {
    stored.strip_suffix(&[0]).unwrap_or(stored)
}

/// Rain: a fast-scrolling layer, the lightning, or the rain emitter's setup.
fn is_rain(o: &[u32]) -> bool {
    f32::from_bits(o[O_VELOCITY_Y]).abs() >= RAIN_SCROLL || STORM_SETUPS.contains(&o[O_GFX])
}

impl DayGroup {
    /// The day without the sky objects `drop` picks; the replacements follow their objects.
    fn objects_without(&mut self, drop: fn(&[u32]) -> bool) {
        let kept: Vec<usize> = (0..self.objects.len())
            .filter(|&i| !drop(&self.objects[i]))
            .collect();
        let new_index = |old: u32| kept.iter().position(|&k| k == old as usize).map(len);
        for (_, replaces) in &mut self.times {
            replaces.retain_mut(|x| match new_index(x[0]) {
                Some(n) => {
                    x[0] = n;
                    true
                }
                None => false,
            });
        }
        self.objects = kept.into_iter().map(|i| self.objects[i].clone()).collect();
    }

    /// Renamed, keeping the terminator the name had.
    fn rename(&mut self, name: &[u8]) {
        let terminated = self.name.last() == Some(&0);
        self.name = name.to_vec();
        if terminated {
            self.name.push(0);
        }
    }

    /// `fall`'s setup hung first in the sky from `window` (all day when it is 0 to 0); the
    /// replacements move up one.
    fn hang(&mut self, fall: &Snowfall, window: (f32, f32), words: usize, props: u32) {
        let mut o = vec![0; words];
        o[O_BEGIN] = window.0.to_bits();
        o[O_END] = window.1.to_bits();
        o[O_GFX] = fall.setup.raw();
        if words == 9 {
            o[7] = fall.script.raw();
        }
        o[words - 1] = props;
        self.objects.insert(0, o);
        for (_, replaces) in &mut self.times {
            for x in replaces {
                x[0] += 1;
            }
        }
    }

    /// Daytime fog `color`; with `range`, the fog of every time of day closed in to it.
    fn white_fog(&mut self, color: u32, range: Option<(f32, f32)>) {
        for (t, _) in &mut self.times {
            if f32::from_bits(t[T_DIR_BRIGHT]) >= DAYLIGHT {
                t[T_FOG_COLOR] = color;
            }
            if let Some((near, far)) = range.filter(|_| t[T_FOG_MODE] != 0) {
                t[T_MIN_FOG] = f32::from_bits(t[T_MIN_FOG]).min(near).to_bits();
                t[T_MAX_FOG] = f32::from_bits(t[T_MAX_FOG]).min(far).to_bits();
            }
        }
    }
}
