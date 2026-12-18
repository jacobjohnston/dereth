//! A character rebuilt from a Pyreal character backup (`pyreal-character-backup`, format 1): what
//! a client saw of a character on another world, made a character of this one.
//!
//! The body is made as character creation makes one, of the backup's heritage, gender and innate
//! split. Its attributes, vitals, skills, properties and spell book are then the backup's. Each
//! item is made from its class and given the properties its assessment showed, worn where it was
//! worn or carried where it was carried, a class this world lacks standing in as a retail class of
//! its kind. The buffs it cast on itself are its own again with the time they had left; those its
//! items give come from its items. Object references to the other world (allegiance, fellowship,
//! house) and its places are left out.

use std::collections::BTreeMap;
use std::path::Path;

use empyrean_command::empyrean::playtest_character::create;
use empyrean_common::dotnet::DotNetDict;
use empyrean_entity::enums::{EnchantmentTypeFlags, EquipmentSet, SpellCategory};
use empyrean_entity::enums::{
    PositionType, PropertyAttribute, PropertyAttribute2nd, PropertyBool, PropertyDataId,
    PropertyFloat, PropertyInstanceId, PropertyInt, PropertyInt64, PropertyString, Skill,
    SkillAdvancementClass,
};
use empyrean_entity::models::{
    PropertiesAttribute, PropertiesAttribute2nd, PropertiesEnchantmentRegistry, PropertiesSkill,
};
use empyrean_entity::{Biota, Position};
use empyrean_world::factories::world_object_factory;
use empyrean_world::managers::{guid_manager, player_manager};
use empyrean_world::world_objects::world_object::CtorEnv;
use empyrean_world::World;
use serde_json::Value;

/// What the import made.
#[derive(Debug)]
pub struct Imported {
    pub name: String,
    pub guid: u32,
    pub level: i64,
    pub items: usize,
    /// The items whose class this world lacks, made as a retail class of their kind and slot with
    /// their own properties: their names, classes and the class standing in.
    pub stood_in: Vec<(String, u64, u32)>,
    /// The items that could not be made at all: their names and classes.
    pub left_out: Vec<(String, u64)>,
}

/// A retail class standing in for an item whose class this world lacks, by the item's type and
/// where it is worn: a plain one of the same kind, which the item's own properties then cover.
fn stand_in(item: &Value) -> u32 {
    let int = |id: i64| {
        item.get("properties")
            .and_then(|p| p.get("int"))
            .and_then(Value::as_array)
            .and_then(|r| r.iter().find(|r| num(r, "id") == Some(id)))
            .and_then(|r| num(r, "value"))
            .unwrap_or(0)
    };
    let (kind, worn) = (int(1), int(9));
    match kind {
        2 => 56,                              // gauntletsleather
        4 => 5851,                            // robealuvianhood
        8 if worn & 0x0000_8000 != 0 => 2367, // gorget
        8 if worn & 0x0003_0000 != 0 => 295,  // bracelet
        8 => 297,                             // ring
        0x8000 => 2472,                       // wand
        0x200 => 136,                         // backpack
        _ => 280,                             // gem
    }
}

/// Character properties a world works out for itself rather than keeps.
const WORKED_OUT_INTS: [u16; 2] = [
    5,  // EncumbranceVal
    20, // CoinValue
];

fn num(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(Value::as_i64)
}

fn u32_of(v: &Value, key: &str) -> u32 {
    num(v, key).and_then(|n| u32::try_from(n).ok()).unwrap_or(0)
}

fn rows<'a>(props: &'a Value, kind: &str) -> impl Iterator<Item = (u16, &'a Value)> {
    props
        .get(kind)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = u16::try_from(num(row, "id")?).ok()?;
            Some((id, row.get("value")?))
        })
}

/// The backup's typed properties onto `b`: int, int64, float, bool, string and data id. Object
/// references and places are the caller's.
fn put_properties(b: &mut Biota, props: &Value, skip_ints: &[u16]) {
    for (id, v) in rows(props, "int") {
        if let Some(n) = v.as_i64().and_then(|n| i32::try_from(n).ok()) {
            if !skip_ints.contains(&id) {
                b.set_property(PropertyInt(id), n);
            }
        }
    }
    for (id, v) in rows(props, "int64") {
        if let Some(n) = v.as_i64() {
            b.set_property(PropertyInt64(id), n);
        }
    }
    for (id, v) in rows(props, "float") {
        if let Some(n) = v.as_f64() {
            b.set_property(PropertyFloat(id), n);
        }
    }
    for (id, v) in rows(props, "bool") {
        if let Some(n) = v.as_bool() {
            b.set_property(PropertyBool(id), n);
        }
    }
    for (id, v) in rows(props, "string") {
        if let Some(s) = v.as_str() {
            b.set_property(PropertyString(id), s.to_owned());
        }
    }
    for (id, v) in rows(props, "did") {
        if let Some(n) = v.as_u64().and_then(|n| u32::try_from(n).ok()) {
            b.set_property(PropertyDataId(id), n);
        }
    }
}

/// The innate split as creation takes it: Strength, Endurance, Coordination, Quickness, Focus,
/// Self. The backup names attributes by the game's ids (Quickness 3, Coordination 4).
fn innate(attributes: &[Value]) -> [u32; 6] {
    let of = |id: i64| {
        attributes
            .iter()
            .find(|a| num(a, "id") == Some(id))
            .map_or(10, |a| u32_of(a, "init_level"))
    };
    [of(1), of(2), of(4), of(3), of(5), of(6)]
}

/// The buffs the character cast on itself, with the time each had left: `MetaSpellType`
/// Enchantment entries as the server keeps them, cast by the new character.
fn own_buffs(ch: &Value, old_id: i64, new_id: u32) -> Vec<PropertiesEnchantmentRegistry> {
    let mut out = Vec::new();
    for e in ch
        .get("enchantments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let duration = e.get("duration").and_then(Value::as_f64).unwrap_or(-1.0);
        if num(e, "caster") != Some(old_id) || duration <= 0.0 {
            continue;
        }
        let left = e
            .get("seconds_remaining")
            .and_then(Value::as_f64)
            .unwrap_or(duration);
        let f32_of = |k: &str| {
            #[allow(clippy::cast_possible_truncation)]
            let v = e.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32;
            v
        };
        let set = i32::try_from(num(e, "spell_set_id").unwrap_or(0)).unwrap_or(0);
        out.push(PropertiesEnchantmentRegistry {
            enchantment_category: 1,
            spell_id: i32::try_from(num(e, "spell_id").unwrap_or(0)).unwrap_or(0),
            layer_id: u16::try_from(num(e, "layer").unwrap_or(1)).unwrap_or(1),
            has_spell_set_id: set != 0,
            spell_category: SpellCategory(u32_of(e, "category")),
            power_level: u32_of(e, "power_level"),
            // The server counts a buff's time from a start that is negative once it has run.
            start_time: left - duration,
            duration,
            caster_object_id: new_id,
            degrade_modifier: f32_of("degrade_modifier"),
            degrade_limit: f32_of("degrade_limit"),
            last_time_degraded: 0.0,
            stat_mod_type: EnchantmentTypeFlags(
                i32::try_from(num(e, "stat_mod_type").unwrap_or(0)).unwrap_or(0),
            ),
            stat_mod_key: u32_of(e, "stat_mod_key"),
            stat_mod_value: f32_of("stat_mod_value"),
            spell_set_id: EquipmentSet(set),
        });
    }
    out
}

/// Make the backup at `path` a character of `account`, standing at `place`.
///
/// # Errors
/// A backup that does not read, or a character that could not be made or saved.
pub fn import(
    w: &mut World,
    account: &str,
    path: &Path,
    place: &Position,
) -> Result<Imported, String> {
    let text = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let backup: Value = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
    if backup.get("format").and_then(Value::as_str) != Some("pyreal-character-backup") {
        return Err("not a Pyreal character backup".into());
    }
    let ch = backup
        .get("character")
        .ok_or("the backup has no character")?;
    let name = ch
        .get("name")
        .and_then(Value::as_str)
        .ok_or("the character has no name")?
        .to_owned();
    let summary = ch.get("summary").ok_or("the character has no summary")?;
    let heritage = u32_of(summary, "heritage_group");
    let gender = u32_of(summary, "gender");
    let attributes = ch
        .get("attributes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let old_id = num(ch, "id").unwrap_or(0);

    let account_row = w
        .auth
        .lock()
        .get_account_by_name(account)
        .ok_or_else(|| format!("there is no account {account}"))?;
    let guid = guid_manager::new_player_guid(w);
    let made = create::body(
        w,
        &account_row,
        guid,
        &name,
        (heritage, gender),
        innate(&attributes),
    )?;
    let mut player = made.player.biota.clone();
    let mut character = made.character().clone();
    character.total_logins = character.total_logins.max(1);

    // The sheet.
    let mut attrs = DotNetDict::new();
    for a in &attributes {
        let Some(id) = num(a, "id").and_then(|n| u16::try_from(n).ok()) else {
            continue;
        };
        attrs.insert(
            PropertyAttribute(id),
            PropertiesAttribute {
                init_level: u32_of(a, "init_level"),
                level_from_cp: u32_of(a, "level_from_cp"),
                cp_spent: u32_of(a, "cp_spent"),
            },
        );
    }
    player.properties_attribute = Some(attrs);
    let mut vitals = DotNetDict::new();
    for v in ch
        .get("vitals")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = num(v, "id").and_then(|n| u16::try_from(n).ok()) else {
            continue;
        };
        vitals.insert(
            PropertyAttribute2nd(id),
            PropertiesAttribute2nd {
                init_level: u32_of(v, "init_level"),
                level_from_cp: u32_of(v, "level_from_cp"),
                cp_spent: u32_of(v, "cp_spent"),
                current_level: u32_of(v, "current_level"),
            },
        );
    }
    player.properties_attribute_2nd = Some(vitals);
    let mut skills = DotNetDict::new();
    for s in ch
        .get("skills")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = num(s, "id").and_then(|n| i32::try_from(n).ok()) else {
            continue;
        };
        skills.insert(
            Skill(id),
            PropertiesSkill {
                level_from_pp: u16::try_from(u32_of(s, "level_from_pp")).unwrap_or(u16::MAX),
                sac: SkillAdvancementClass(u32_of(s, "sac")),
                pp: u32_of(s, "pp"),
                init_level: u32_of(s, "init_level"),
                resistance_at_last_check: u32_of(s, "resistance_at_last_check"),
                last_used_time: 0.0,
            },
        );
    }
    player.properties_skill = Some(skills);
    if let Some(props) = ch.get("properties") {
        put_properties(&mut player, props, &WORKED_OUT_INTS);
    }
    let mut book = DotNetDict::new();
    for s in ch
        .get("spell_book")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(id) = num(s, "id").and_then(|n| i32::try_from(n).ok()) else {
            continue;
        };
        #[allow(clippy::cast_possible_truncation)]
        let p = s
            .get("probability")
            .and_then(Value::as_f64)
            .filter(|p| *p > 0.0)
            .unwrap_or(2.0) as f32;
        book.insert(id, p);
    }
    player.properties_spell_book = Some(book);
    player.properties_enchantment_registry = Some(own_buffs(ch, old_id, guid.full()));
    player.set_position(PositionType::Location, place);
    player.set_position(PositionType::Instantiation, place);

    // The items: made first, then placed, so that a side pack's contents find its new id.
    let items = backup
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut new_ids: BTreeMap<i64, u32> = BTreeMap::new();
    new_ids.insert(old_id, guid.full());
    let mut made_items: Vec<(Value, Biota)> = Vec::new();
    let mut left_out = Vec::new();
    let mut stood_in = Vec::new();
    for item in items {
        let class = num(&item, "weenie_class_id").unwrap_or(0);
        let item_name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_owned();
        let Some(class32) = u32::try_from(class).ok().filter(|c| *c > 0) else {
            left_out.push((item_name, 0));
            continue;
        };
        let item_guid = guid_manager::new_dynamic_guid(w);
        let make = |w: &World, class: u32| {
            CtorEnv::with_world(w, |env| {
                world_object_factory::create_new_world_object_by_wcid(env, class, item_guid)
            })
        };
        let made = match make(w, class32) {
            Some(made) => Some(made),
            None => {
                let other = stand_in(&item);
                let made = make(w, other);
                if made.is_some() {
                    stood_in.push((item_name.clone(), u64::from(class32), other));
                }
                made
            }
        };
        let Some(made) = made else {
            guid_manager::recycle_dynamic_guid(w, item_guid);
            left_out.push((item_name, u64::from(class32)));
            continue;
        };
        let mut b = made.biota.clone();
        if let Some(props) = item.get("properties") {
            put_properties(&mut b, props, &[]);
        }
        if let Some(spells) = item.get("spells").and_then(Value::as_array) {
            let mut book = DotNetDict::new();
            for s in spells {
                if let Some(id) = num(s, "id").and_then(|n| i32::try_from(n).ok()) {
                    book.insert(id, 2.0_f32);
                }
            }
            if !spells.is_empty() {
                b.properties_spell_book = Some(book);
            }
        }
        if let Some(old) = num(&item, "id") {
            new_ids.insert(old, b.id);
        }
        made_items.push((item, b));
    }
    let mut placed = Vec::with_capacity(made_items.len());
    for (item, mut b) in made_items {
        b.try_remove_property(PropertyInstanceId::Container);
        b.try_remove_property(PropertyInstanceId::Wielder);
        let equipped = num(&item, "equipped_location").filter(|l| *l != 0);
        if let Some(slot) = equipped.and_then(|l| i32::try_from(l).ok()) {
            b.set_property(PropertyInstanceId::Wielder, guid.full());
            b.set_property(PropertyInt::CurrentWieldedLocation, slot);
        } else {
            b.try_remove_property(PropertyInt::CurrentWieldedLocation);
            let owner = num(&item, "container")
                .and_then(|c| new_ids.get(&c).copied())
                .unwrap_or(guid.full());
            b.set_property(PropertyInstanceId::Container, owner);
            if let Some(at) = num(&item, "placement").and_then(|p| i32::try_from(p).ok()) {
                b.set_property(PropertyInt::PlacementPosition, at);
            }
        }
        placed.push(b);
    }

    {
        let mut db = w.shard.base_database();
        db.begin_batch().map_err(|e| e.to_string())?;
        let saved = db.save_biota(&mut player, false)
            && placed.iter_mut().all(|b| db.save_biota(b, false))
            && db.save_character(&character);
        if !saved {
            db.rollback_batch();
            return Err("the character would not save".into());
        }
        db.commit_batch().map_err(|e| e.to_string())?;
    }
    let level = player.get_property(PropertyInt::Level).map_or(0, i64::from);
    let count = placed.len();
    player_manager::add_offline_player_biota(w, player);
    Ok(Imported {
        name,
        guid: guid.full(),
        level,
        items: count,
        stood_in,
        left_out,
    })
}
