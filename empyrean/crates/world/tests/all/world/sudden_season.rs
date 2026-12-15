//! Divergence: V-sudden-season
//! The Sudden Season winter: a world with `[sudden_season] winter` on serves its Regions made winter
//! (the land under Snow's ground and the rock under Ice's, with water, lava, roads, Obsidian Plain
//! and the icy types kept; Rainy days Snowy, every third a Blizzard, with no rain or lightning and
//! white fog; Cloudy days with flurries) and the snowfall its sky hangs, laid over its data overlay
//! as the next iteration. Switched off, it serves the files' own Regions as the iteration after,
//! and a world that never served the winter lays nothing for it.
//! Fixture: the retail dats (`DERETH_TEST_DAT_DIR`), the February 2005 dats
//! (`DERETH_TEST_PRETOD_DAT_DIR`), the retail CD's 1999 capture (`DERETH_TEST_DAT_CAPTURES_DIR`,
//! `1999-10-09`), and overlays written over them in a scratch folder.

use std::path::{Path, PathBuf};

use dereth_assets::region::{LandSurf, SkyDayPreset};
use dereth_assets::{Decode as _, ParticleEmitterInfo, Region, Setup};
use dereth_dat::locate::ModernDat;
use dereth_dat::overlay::{OverlayDir, OverlayWriter};
use dereth_dat::DatFile;
use dereth_primitives::{ContainerEra, DataId};
use empyrean_common::config_manager::{ConfigManager, ConfigOverride};
use empyrean_common::master_configuration::MasterConfiguration;
use empyrean_content::MemContent;
use empyrean_dat::RealDats;
use empyrean_world::managers::sudden_season::{
    snowfall_records, winter_region, BLIZZARD, FLURRIES, REGIONS, SNOW, SNOWFALLS,
};
use empyrean_world::managers::world_starts::served_overlay;

const WORLD_KEY: &str = "a world in winter";
const SNOW_TYPE: u32 = 15;
const ICE: u32 = 2;
const ROCK: [u32; 3] = [0, 13, 14];
/// Ice, Obsidian Plain, Snow, the waters, the lava, BlueIce, the roads.
const KEPT: [u32; 13] = [2, 6, 15, 16, 17, 18, 19, 20, 22, 25, 26, 27, 32];
const STORM_SETUPS: [u32; 4] = [0x0200_0588, 0x0200_0589, 0x0200_058B, 0x0200_0BA6];

/// The folder of the retail CD's 1999 files among the captures.
fn files_of_1999() -> PathBuf {
    dereth_dat::testing::dat_captures_or_fail()
        .into_iter()
        .find(|(c, n, _)| c == "1999-10-09" && n.eq_ignore_ascii_case("portal.dat"))
        .and_then(|(_, _, p)| p.parent().map(Path::to_path_buf))
        .expect("the captures hold 1999-10-09/portal.dat")
}

fn files_of_2005() -> PathBuf {
    dereth_dat::testing::classic_dat_dir()
        .expect("the February 2005 dats (DERETH_TEST_PRETOD_DAT_DIR)")
}

/// The three eras' folders, each with its set.
fn eras() -> [(&'static str, PathBuf, ContainerEra); 3] {
    [
        (
            "end of retail",
            dereth_dat::testing::dat_dir(),
            ContainerEra::Modern,
        ),
        ("February 2005", files_of_2005(), ContainerEra::Classic),
        ("1999", files_of_1999(), ContainerEra::Classic),
    ]
}

fn portal_of(dir: &Path, era: ContainerEra) -> DatFile {
    RealDats::open_era(dir, era)
        .unwrap_or_else(|e| panic!("the files under {}: {e}", dir.display()))
        .base_files()
        .into_iter()
        .find(|(t, _)| *t == ModernDat::Portal)
        .map(|(_, f)| f)
        .expect("a portal file")
}

/// Each Region of `portal` as its files have it and made winter, decoded.
fn regions(portal: &DatFile) -> Vec<(DataId, Region, Region)> {
    let era = portal.era();
    REGIONS
        .into_iter()
        .filter_map(|id| portal.read(id).ok().map(|b| (id, b)))
        .map(|(id, bytes)| {
            let winter = winter_region(id, &bytes, era).expect("the Region made winter");
            (
                id,
                Region::decode_payload_in(era, id, &bytes).expect("the Region"),
                Region::decode_payload_in(era, id, &winter).expect("the winter Region reads"),
            )
        })
        .collect()
}

/// What a terrain type's ground should be in winter: its own, Snow's or Ice's.
fn winter_source(t: u32) -> u32 {
    if KEPT.contains(&t) || t >= 32 {
        t
    } else if ROCK.contains(&t) {
        ICE
    } else {
        SNOW_TYPE
    }
}

/// Each Region of every era has its land under Snow's ground and its rock under Ice's, in both
/// kinds of surface, and keeps water, lava, roads, Obsidian Plain and the icy types, with every
/// terrain type's name and index.
#[test]
fn the_winter_snows_the_land_and_keeps_water_lava_roads_obsidian_and_ice() {
    for (era, dir, set) in eras() {
        let found = regions(&portal_of(&dir, set));
        assert_eq!(
            found.len(),
            if set == ContainerEra::Modern { 1 } else { 2 },
            "{era}: its Regions"
        );
        for (id, before, after) in found {
            assert_eq!(
                after.terrain_types, before.terrain_types,
                "{era} {id:?}: names"
            );
            match (&before.land_surf, &after.land_surf) {
                (
                    LandSurf {
                        tex_merge: Some(b), ..
                    },
                    LandSurf {
                        tex_merge: Some(a), ..
                    },
                ) => {
                    let of = |t: u32| b.terrain_desc.iter().find(|d| d.terrain_type == t).copied();
                    for d in &a.terrain_desc {
                        let want = of(winter_source(d.terrain_type)).expect("its source entry");
                        assert_eq!(
                            (d.tex_gid, d.detail_tex_gid, d.max_vert_bright, d.tex_tiling),
                            (
                                want.tex_gid,
                                want.detail_tex_gid,
                                want.max_vert_bright,
                                want.tex_tiling
                            ),
                            "{era} {id:?}: terrain type {}",
                            d.terrain_type
                        );
                    }
                    let grass = a.terrain_desc.iter().find(|d| d.terrain_type == 1);
                    assert_eq!(grass.map(|d| d.tex_gid), of(SNOW_TYPE).map(|d| d.tex_gid));
                }
                (
                    LandSurf {
                        pal_shift: Some(b), ..
                    },
                    LandSurf {
                        pal_shift: Some(a), ..
                    },
                ) => {
                    for (bt, at) in b.textures.iter().zip(&a.textures) {
                        let of =
                            |t: u32| bt.terrain_palettes.iter().find(|p| p.0 == t).map(|p| p.1);
                        for (t, pal) in &at.terrain_palettes {
                            assert_eq!(Some(*pal), of(winter_source(*t)), "{era} {id:?}: type {t}");
                        }
                    }
                }
                _ => panic!("{era} {id:?}: the surface changed kind"),
            }
        }
    }
}

/// A winter Region is its files' own but for its sky and its ground.
#[test]
fn the_rest_of_a_winter_region_is_its_own() {
    for (era, dir, set) in eras() {
        for (id, before, after) in regions(&portal_of(&dir, set)) {
            let rest = Region {
                sky_info: before.sky_info.clone(),
                land_surf: before.land_surf.clone(),
                ..after
            };
            assert_eq!(rest, before, "{era} {id:?}");
        }
    }
}

fn is_rain(o: &dereth_assets::region::SkyObject) -> bool {
    o.tex_velocity.1.abs() >= 1.0 || STORM_SETUPS.contains(&o.default_gfx_object.raw())
}

fn days(r: &Region) -> &[SkyDayPreset] {
    &r.sky_info.as_ref().expect("a sky").day_groups
}

/// Every Rainy day loses its rain and lightning and snows from a sky object hung first: Snowy,
/// every third a Blizzard, white by day, a blizzard's fog closed in to 150 m where the sky has fog.
/// The other days keep their own objects; a time of day's replacements still name its objects.
#[test]
fn rainy_days_snow_without_rain_or_lightning_and_every_third_blows() {
    for (era, dir, set) in eras() {
        for (id, before, after) in regions(&portal_of(&dir, set)) {
            assert_eq!(days(&after).len(), days(&before).len(), "{era} {id:?}");
            let mut rainy = 0;
            for (b, a) in days(&before).iter().zip(days(&after)) {
                for t in &a.sky_time {
                    for r in &t.sky_obj_replace {
                        assert!(
                            (r.object_index as usize) < a.sky_objects.len(),
                            "{era} {id:?}"
                        );
                    }
                }
                if b.day_name != "Rainy" {
                    continue;
                }
                rainy += 1;
                let (name, fall) = if rainy % 3 == 0 {
                    ("Blizzard", BLIZZARD)
                } else {
                    ("Snowy", SNOW)
                };
                assert_eq!(a.day_name, name, "{era} {id:?}: Rainy day {rainy}");
                let first = &a.sky_objects[0];
                assert_eq!(first.default_gfx_object, fall.setup);
                assert_eq!((first.begin_time, first.end_time), (0.0, 0.0), "all day");
                if set == ContainerEra::Modern {
                    assert_eq!(first.default_pes_object, fall.script, "{era}: its script");
                }
                assert!(!a.sky_objects.iter().any(is_rain), "{era} {id:?}: no rain");
                let kept: Vec<_> = b.sky_objects.iter().filter(|o| !is_rain(o)).collect();
                assert_eq!(a.sky_objects[1..].iter().collect::<Vec<_>>(), kept);
                for t in &a.sky_time {
                    if t.dir_bright >= 0.7 {
                        let white = [0xFFD8_DCE4, 0xFFE0_E3EA];
                        assert!(
                            white.contains(&t.world_fog_color),
                            "{era}: white fog by day"
                        );
                    }
                    if name == "Blizzard" && t.world_fog != 0 {
                        assert!(t.max_world_fog <= 150.0 && t.min_world_fog <= 10.0);
                    }
                }
            }
            assert!(rainy >= 3, "{era} {id:?}: {rainy} Rainy days");
            assert!(days(&after).iter().all(|d| d.day_name != "Rainy"));
        }
    }
}

/// Cloudy days keep their sky and snow lightly for part of the day, from a sky object hung first.
#[test]
fn cloudy_days_snow_lightly_for_part_of_the_day() {
    for (era, dir, set) in eras() {
        for (id, before, after) in regions(&portal_of(&dir, set)) {
            let pairs: Vec<_> = days(&before)
                .iter()
                .zip(days(&after))
                .filter(|(b, _)| b.day_name == "Cloudy")
                .collect();
            assert!(!pairs.is_empty(), "{era} {id:?}: a Cloudy day");
            for (b, a) in pairs {
                assert_eq!(a.day_name, "Cloudy");
                let first = &a.sky_objects[0];
                assert_eq!(first.default_gfx_object, FLURRIES.setup);
                assert_eq!((first.begin_time, first.end_time), (0.30, 0.60));
                assert_eq!(a.sky_objects[1..], b.sky_objects[..], "{era} {id:?}");
                assert_eq!(a.sky_time.len(), b.sky_time.len());
            }
        }
    }
}

/// Each era's snowfall reads as its own files' records: a setup playing its script, whose four
/// emitters ride with it, dropping a flake picture the files hold, at ids the files leave free.
#[test]
fn the_snowfall_reads_in_each_era_and_its_setup_plays_its_script() {
    for (era, dir, set) in eras() {
        let portal = portal_of(&dir, set);
        let records = snowfall_records(&portal).expect("the snowfall");
        assert_eq!(records.len(), 9);
        let read = |id: DataId| {
            records
                .iter()
                .find(|(r, _)| *r == id)
                .map(|(_, b)| b.clone())
                .expect("the record")
        };
        for s in SNOWFALLS {
            for id in [s.setup, s.script, s.emitter] {
                assert!(
                    portal.read(id).is_err(),
                    "{era}: {id:?} is free in the files"
                );
            }
            let setup = Setup::decode_payload_in(set, s.setup, &read(s.setup)).expect("a setup");
            assert_eq!(setup.default_script_id, s.script, "{era}");
            let script = dereth_assets::motion::PhysicsScript::decode_payload_in(
                set,
                s.script,
                &read(s.script),
            )
            .expect("a script");
            assert_eq!(script.script_data.len(), 4);
            assert!(script.script_data.iter().all(|step| matches!(
                &step.hook.data,
                dereth_assets::HookData::CreateParticle(c) if c.emitter_info_id == s.emitter
            )));
            let emitter = ParticleEmitterInfo::decode_payload_in(set, s.emitter, &read(s.emitter))
                .expect("an emitter");
            assert_eq!(emitter.is_parent_local, 1);
            assert!(portal.read(emitter.gfxobj_id).is_ok(), "{era}: the flake");
            assert!(portal.read(emitter.hw_gfxobj_id).is_ok());
        }
    }
}

fn winter(on: bool) -> ConfigOverride {
    let mut config = MasterConfiguration::default();
    config.sudden_season.winter = on;
    ConfigManager::override_for_thread(config)
}

/// An overlay over `portal` at `dir` holding one record of the world's own, as a world's pack
/// writes it.
fn overlay_over(portal: &DatFile, dir: &Path) {
    let od = OverlayDir::new(dir).expect("an overlay folder");
    let rev = dereth_dat::decompose::revision_over(portal);
    let mut w = OverlayWriter::open_or_create(
        &od.container(ModernDat::Portal),
        portal,
        ModernDat::Portal.file_name(),
        WORLD_KEY,
        0,
    )
    .expect("the portal overlay");
    w.put(DataId(0x0600_FFF0), b"the world's own", 1, rev, 0)
        .expect("a record");
    w.add_iteration(rev, 0).expect("its revision");
    w.flush(0).expect("written");
}

/// The layer laid over `overlay` into `served`, as start lays it, for the files under `dir`.
fn lay(dir: &Path, set: ContainerEra, overlay: &Path, served: &Path) -> Option<PathBuf> {
    let bases = RealDats::open_era(dir, set)
        .expect("the files")
        .base_files();
    served_overlay(
        None,
        None,
        &MemContent::new(),
        || Ok(bases),
        overlay,
        served,
    )
    .expect("the layer lays")
    .map(|(d, _)| d)
}

/// Record `id` of the layer in `served` over `portal`: its iteration and bytes.
fn served_record(portal: &DatFile, served: &Path, id: DataId) -> (u32, Vec<u8>) {
    let layer = OverlayDir::new(served)
        .and_then(|d| d.layer_over(ModernDat::Portal, portal, Some(WORLD_KEY)))
        .expect("the layer opens")
        .expect("a portal layer");
    let at = layer
        .record(id)
        .map(|e| e.iteration)
        .expect("the record is served");
    (at, layer.read(id).expect("it reads"))
}

/// Switched on, a world serves its Regions made winter as its overlay's next iteration; switched
/// off, its files' own Regions as the iteration after that, and then nothing new; the snowfall
/// stays where it was. Both on the end of retail's files and on February 2005's.
#[test]
fn switching_the_winter_off_serves_the_files_regions_at_a_later_iteration() {
    for (era, dir, set) in [eras()[0].clone(), eras()[1].clone()] {
        let scratch = dereth_dat::testing::ScratchDir::new("sudden-season").expect("a scratch");
        let portal = portal_of(&dir, set);
        let (over, served) = (
            scratch.path().join("overlay"),
            scratch.path().join("served"),
        );
        overlay_over(&portal, &over);
        let own = dereth_dat::decompose::revision_over(&portal);
        let region = REGIONS[0];
        let files_region = portal.read(region).expect("the Region");

        let on = winter(true);
        assert_eq!(
            lay(&dir, set, &over, &served).as_deref(),
            Some(&*served),
            "{era}"
        );
        drop(on);
        let (first, bytes) = served_record(&portal, &served, region);
        assert_eq!(first, own + 1, "{era}: the overlay's next iteration");
        assert_eq!(
            bytes,
            winter_region(region, &files_region, set).expect("winter")
        );
        let (snow_at, _) = served_record(&portal, &served, SNOW.setup);

        let _off = winter(false);
        assert!(
            lay(&dir, set, &over, &served).is_some(),
            "{era}: still laid"
        );
        let (second, bytes) = served_record(&portal, &served, region);
        assert!(second > first, "{era}: {second} after {first}");
        assert_eq!(bytes, files_region, "{era}: the files' own Region");
        assert_eq!(served_record(&portal, &served, SNOW.setup).0, snow_at);

        assert!(lay(&dir, set, &over, &served).is_some());
        assert_eq!(
            served_record(&portal, &served, region).0,
            second,
            "{era}: nothing new"
        );
    }
}

/// A world that never served the winter, with it off, lays nothing for it: it reads its overlay as
/// before, on files of every era.
#[test]
fn a_world_that_never_served_the_winter_lays_nothing_for_it() {
    let _off = winter(false);
    for (era, dir, set) in eras() {
        let scratch = dereth_dat::testing::ScratchDir::new("no-winter").expect("a scratch");
        let portal = portal_of(&dir, set);
        let (over, served) = (
            scratch.path().join("overlay"),
            scratch.path().join("served"),
        );
        overlay_over(&portal, &over);
        assert_eq!(lay(&dir, set, &over, &served), None, "{era}");
        assert!(!served.exists(), "{era}");
    }
}
