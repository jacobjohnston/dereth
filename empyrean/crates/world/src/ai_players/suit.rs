//! An Advocate's suit: one full armor set from the table below, in one palette and one shade,
//! chosen from its name so it always wears the same matched suit.

use empyrean_entity::enums::{
    EquipMask, PaletteTemplate, PropertyDataId, PropertyFloat, PropertyInt,
};
use empyrean_entity::ObjectGuid;
use empyrean_tables::enums::WeenieClassName as C;

use crate::world_objects::player_inventory::{self, DequipObjectAction};
use crate::world_objects::world_object::WorldObject;
use crate::world_objects::{clothing, creature_equipment};
use crate::World;

/// Every armor location: head, hands, feet and the six of the body.
pub const LOCATIONS: u32 = 0x7F21;

/// A full armor set: its name and the classes that together cover every armor location once.
#[derive(Debug, PartialEq, Eq)]
pub struct Set {
    pub name: &'static str,
    pub classes: &'static [C],
}

/// The sets an Advocate may wear, where the world's data has every piece.
pub const SETS: [Set; 10] = [
    Set {
        name: "Platemail",
        classes: &[
            C::armet,
            C::breastplateplatemail,
            C::girthplatemail,
            C::pauldronsplatemail,
            C::vambracesplatemail,
            C::gauntletsplatemail,
            C::tassetsplatemail,
            C::greavesplatemail,
            C::sollerets,
        ],
    },
    Set {
        name: "Yoroi",
        classes: &[
            C::kabuton,
            C::breastplateyoroi,
            C::girthyoroi,
            C::pauldronsyoroi,
            C::kote,
            C::gauntletsplatemail,
            C::tassetsyoroi,
            C::greavesyoroi,
            C::sollerets,
        ],
    },
    Set {
        name: "Diforsa",
        classes: &[
            C::helmdiforsa,
            C::breastplatediforsa,
            C::girthdiforsa,
            C::pauldronsdiforsa,
            C::bracersdiforsa,
            C::gauntletsdiforsa,
            C::tassetsdiforsa,
            C::greavesdiforsa,
            C::solleretsdiforsa,
        ],
    },
    Set {
        name: "Covenant",
        classes: &[
            C::helmcovenant,
            C::breastplatecovenant,
            C::girthcovenant,
            C::pauldronscovenant,
            C::bracerscovenant,
            C::gauntletscovenant,
            C::tassetscovenant,
            C::greavescovenant,
            C::bootscovenant,
        ],
    },
    Set {
        name: "Lorica",
        classes: &[
            C::helmlorica,
            C::breastplatelorica,
            C::sleeveslorica,
            C::gauntletslorica,
            C::leggingslorica,
            C::bootslorica,
        ],
    },
    Set {
        name: "Nariyid",
        classes: &[
            C::helmnariyid,
            C::breastplatenariyid,
            C::girthnariyid,
            C::sleevesnariyid,
            C::gauntletsnariyid,
            C::leggingsnariyid,
            C::bootsnariyid,
        ],
    },
    Set {
        name: "Chiran",
        classes: &[
            C::helmchiran,
            C::coatchiran,
            C::gauntletschiran,
            C::leggingschiran,
            C::sandalschiran,
        ],
    },
    Set {
        name: "Alduressa",
        classes: &[
            C::helmalduressa,
            C::coatalduressa,
            C::gauntletsalduressa,
            C::leggingsalduressa,
            C::bootsalduressa,
        ],
    },
    Set {
        name: "Haebrean",
        classes: &[
            C::ace42753_haebreanhelm,
            C::ace42749_haebreanbreastplate,
            C::ace42751_haebreangirth,
            C::ace42754_haebreanpauldrons,
            C::ace42757_haebreanvambraces,
            C::ace42750_haebreangauntlets,
            C::ace42756_haebreantassets,
            C::ace42752_haebreangreaves,
            C::ace42755_haebreanboots,
        ],
    },
    Set {
        name: "Knorr Academy",
        classes: &[
            C::ace43068_knorracademyhelm,
            C::ace43048_knorracademybreastplate,
            C::ace43050_knorracademygirth,
            C::ace43052_knorracademypauldrons,
            C::ace43055_knorracademyvambraces,
            C::ace43049_knorracademygauntlets,
            C::ace43054_knorracademytassets,
            C::ace43051_knorracademygreaves,
            C::ace43053_knorracademyboots,
        ],
    },
];

/// The palettes an Advocate's suit may take: metals and deep colours, none garish.
pub const PALETTES: [PaletteTemplate; 12] = [
    PaletteTemplate::Gold,
    PaletteTemplate::Silver,
    PaletteTemplate::Copper,
    PaletteTemplate::Black,
    PaletteTemplate::DyeDarkRed,
    PaletteTemplate::DyeDarkGreen,
    PaletteTemplate::DyeWinterBlue,
    PaletteTemplate::DyeWinterSilver,
    PaletteTemplate::DyeSpringPurple,
    PaletteTemplate::DyeSpringBlack,
    PaletteTemplate::Blue,
    PaletteTemplate::Purple,
];

/// The shades a suit may take, one for every piece.
const SHADES: [f64; 4] = [0.2, 0.4, 0.6, 0.8];

/// A chosen suit: its set, palette and shade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Suit {
    pub set: &'static Set,
    pub palette: i32,
    pub shade: f64,
}

fn class_id(c: C) -> Option<u32> {
    u32::try_from(c.0).ok().filter(|c| *c != 0)
}

/// Where class `c` is worn, and its clothing table, from the world's data.
fn piece(w: &World, c: C) -> Option<(u32, u32)> {
    let weenie = w.content.get_cached_weenie(class_id(c)?)?;
    let at = weenie
        .get_property(PropertyInt::ValidLocations)?
        .cast_unsigned();
    let base = weenie.get_property(PropertyDataId::ClothingBase)?;
    Some((at, base))
}

/// The palettes of `PALETTES` set `s` takes on every piece, when the world has every piece and
/// they cover every armor location once; else none.
#[must_use]
pub fn palettes_of(w: &World, s: &Set) -> Vec<i32> {
    let Some(pieces) = s
        .classes
        .iter()
        .map(|c| piece(w, *c))
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };
    let mut covered = 0;
    // Boots may cover a lower leg's underclothes too: only armor locations count.
    for (at, _) in &pieces {
        let at = at & LOCATIONS;
        if at == 0 || at & covered != 0 {
            return Vec::new();
        }
        covered |= at;
    }
    if covered != LOCATIONS {
        return Vec::new();
    }
    let tables: Vec<_> = pieces
        .iter()
        .map(|(_, base)| {
            w.dats
                .portal_dat()
                .read_from_dat::<empyrean_dat::file_types::ClothingTable>(*base)
        })
        .collect();
    PALETTES
        .iter()
        .map(|p| p.0)
        .filter(|p| {
            tables.iter().all(|t| {
                t.as_ref().is_some_and(|t| {
                    t.palette_templates
                        .get(&p.cast_unsigned())
                        .is_some_and(|sub| sub.icon.0 > 0)
                })
            })
        })
        .collect()
}

/// The sets usable in this world, each with its palettes.
#[must_use]
pub fn usable(w: &World) -> Vec<(&'static Set, Vec<i32>)> {
    SETS.iter()
        .map(|s| (s, palettes_of(w, s)))
        .filter(|(_, p)| !p.is_empty())
        .collect()
}

/// The suit of the Advocate named `name` (`Advocate <name>`, no marker): its set, palette and
/// shade from a hash of the name, spread over the usable sets and then their palettes.
#[must_use]
pub fn choose(w: &World, name: &str) -> Option<Suit> {
    let sets = usable(w);
    // FNV-1a, mixed.
    let mut h = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    let n = sets.len() as u64;
    let (set, palettes) = sets.get(usize::try_from(h % n.max(1)).ok()?)?.clone();
    let h = h / n.max(1);
    let palette = palettes[usize::try_from(h % palettes.len() as u64).ok()?];
    let shade = SHADES[usize::try_from((h >> 16) % SHADES.len() as u64).ok()?];
    Some(Suit {
        set,
        palette,
        shade,
    })
}

/// What `p` wears on the armor locations.
#[must_use]
pub fn worn(w: &World, p: ObjectGuid) -> Vec<ObjectGuid> {
    creature_equipment::equipped_objects_values(w, p)
        .into_iter()
        .filter(|g| {
            w.objects
                .get(*g)
                .and_then(WorldObject::current_wielded_location)
                .is_some_and(|at| at.0 & LOCATIONS != 0)
        })
        .collect()
}

/// Whether `o` is a piece of `suit` in its colours.
fn of_suit(o: &WorldObject, suit: &Suit) -> bool {
    suit.set
        .classes
        .iter()
        .any(|c| class_id(*c) == Some(o.biota.weenie_class_id))
        && o.palette_template() == Some(suit.palette)
        && o.biota
            .get_property(PropertyFloat::Shade)
            .is_some_and(|s| (s - suit.shade).abs() < 1e-9)
}

/// Advocate `p` wears its suit: when it wears anything else on the armor locations, that is
/// destroyed and the suit made from its base classes, coloured and put on. Its shield, weapons
/// and underclothes are left.
pub fn dress(w: &mut World, p: ObjectGuid) {
    let Some(name) = crate::world_objects::player::player_name(w, p) else {
        return;
    };
    let name = crate::managers::player_manager::bare_name(&name).to_owned();
    if let Some(suit) = choose(w, &name) {
        dress_in(w, p, &suit);
    }
}

/// `p` wears `suit`, unless it does already.
pub fn dress_in(w: &mut World, p: ObjectGuid, suit: &Suit) {
    let suit = *suit;
    let on = worn(w, p);
    let mut classes: Vec<u32> = on
        .iter()
        .filter_map(|g| w.objects.get(*g))
        .filter(|o| of_suit(o, &suit))
        .map(|o| o.biota.weenie_class_id)
        .collect();
    classes.sort_unstable();
    let mut want: Vec<u32> = suit
        .set
        .classes
        .iter()
        .filter_map(|c| class_id(*c))
        .collect();
    want.sort_unstable();
    if on.len() == want.len() && classes == want {
        return;
    }
    for g in on {
        player_inventory::try_dequip_object_with_networking(
            w,
            p,
            g,
            DequipObjectAction::ConsumeItem,
        );
    }
    for c in suit.set.classes {
        let Some(class) = class_id(*c) else {
            continue;
        };
        let Some(mut item) =
            crate::factories::world_object_factory::create_new_world_object_by_wcid_in_world(
                w, class,
            )
        else {
            continue;
        };
        clothing::set_properties(w, &mut item, suit.palette, suit.shade);
        let at = item
            .biota
            .get_property(PropertyInt::ValidLocations)
            .map_or(0, i32::cast_unsigned);
        let g = item.guid;
        if w.objects.insert(item).is_err() {
            continue;
        }
        if player_inventory::try_create_in_inventory_with_networking(w, p, g).is_none() {
            w.objects.remove(g);
            continue;
        }
        player_inventory::handle_action_get_and_wield_item(w, p, g.full(), EquipMask(at));
        // A piece that would not go on is not kept.
        if !creature_equipment::equipped_objects_values(w, p).contains(&g) {
            player_inventory::try_consume_from_inventory_with_networking(w, p, g, i32::MAX);
        }
    }
}
