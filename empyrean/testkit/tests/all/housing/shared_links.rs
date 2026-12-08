//! One linked instance several houses share (the boot spot of a row of cottages or villas) is
//! linked to each of them. Not ACE: ACE made a copy per house.

#[cfg(feature = "real-content")]
mod real {
    use crate::support::real_content_bot::real::*;
    use empyrean_entity::enums::WeenieType;
    use empyrean_entity::LandblockId;
    use empyrean_world::managers::landblock_manager;
    use empyrean_world::world_objects::house;

    /// West Holtburg's six villas on landblock 0xB2B9, which share boot spot 0x7B2B90B7.
    const VILLAS: [u32; 6] = [
        0x7B2B_90A5,
        0x7B2B_90A7,
        0x7B2B_90A9,
        0x7B2B_90AB,
        0x7B2B_90AD,
        0x7B2B_90AF,
    ];
    const BOOT_SPOT: u32 = 0x7B2B_90B7;

    #[test]
    fn houses_sharing_a_boot_spot_each_find_it() {
        let mut l = create_character(&[44, 6, 21, 22, 24]);
        landblock_manager::get_landblock(
            &mut l.ts.world,
            LandblockId::new(0xB2B9_FFFF),
            false,
            false,
        );
        l.advance(2.0);
        let w = &l.ts.world;
        assert!(
            w.objects
                .get(ObjectGuid::new(BOOT_SPOT))
                .is_some_and(|o| o.biota.weenie_type == WeenieType::BootSpot),
            "the boot spot is in the world"
        );
        for v in VILLAS {
            assert!(
                w.objects
                    .get(ObjectGuid::new(v))
                    .is_some_and(|o| o.is_house()),
                "{v:08X} is in the world"
            );
            assert_eq!(
                house::boot_spot(w, ObjectGuid::new(v)),
                Some(ObjectGuid::new(BOOT_SPOT)),
                "{v:08X}'s boot spot"
            );
        }
    }
}
