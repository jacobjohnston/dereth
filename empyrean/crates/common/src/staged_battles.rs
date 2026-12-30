//! The staged battles' presets (`@battle`): what each one fields and how it runs. Not ACE.

use serde::Deserialize;

/// The presets every server has, and the form an operator's own file takes.
pub const BUILTIN: &str = include_str!("staged-battles.toml");

/// The most monsters, creatures and faux players a battle may hold at once.
pub const MOST: u32 = 2000;

/// One battle.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub name: String,
    #[serde(default)]
    pub about: String,
    /// 0 for no time limit.
    #[serde(default = "minutes")]
    pub minutes: u32,
    #[serde(default)]
    pub seed: u64,
    /// Meters between the front ranks, and between neighbors in a rank.
    #[serde(default = "gap")]
    pub gap: f32,
    #[serde(default = "spacing")]
    pub spacing: f32,
    /// Seconds after one falls that another takes its place.
    #[serde(default = "refill")]
    pub refill_seconds: f64,
    #[serde(default = "yes")]
    pub replace_monsters: bool,
    #[serde(default = "yes")]
    pub replace_fighters: bool,
    /// Whether whoever starts it is left out of the fight.
    #[serde(default)]
    pub safe: bool,
    #[serde(default)]
    pub monsters: Vec<Creatures>,
    #[serde(default)]
    pub creatures: Vec<Creatures>,
    #[serde(default)]
    pub players: Vec<Players>,
}

/// So many creatures of one class.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Creatures {
    pub class: u32,
    pub count: u32,
}

/// So many faux players, of archetypes `kinds` in turn.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Players {
    pub kinds: Vec<String>,
    pub level: u32,
    pub count: u32,
    /// How many looks and sets of gear each kind has.
    #[serde(default = "outfits")]
    pub outfits: u32,
}

fn minutes() -> u32 {
    10
}
fn gap() -> f32 {
    30.0
}
fn spacing() -> f32 {
    3.0
}
fn refill() -> f64 {
    3.0
}
fn yes() -> bool {
    true
}
fn outfits() -> u32 {
    2
}

impl Preset {
    /// How many monsters, and how many fighters of either sort, it fields.
    #[must_use]
    pub fn totals(&self) -> (u32, u32) {
        let of = |c: &[Creatures]| c.iter().map(|c| c.count).fold(0, u32::saturating_add);
        let players = self.players.iter().map(|p| p.count);
        (
            of(&self.monsters),
            players.fold(of(&self.creatures), u32::saturating_add),
        )
    }

    fn check(&self) -> Result<(), String> {
        let name = &self.name;
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(format!("\"{name}\" is not a name: use one word"));
        }
        let (monsters, fighters) = self.totals();
        if monsters == 0 || fighters == 0 {
            return Err(format!("{name} needs monsters and someone to fight them"));
        }
        if monsters.saturating_add(fighters) > MOST {
            return Err(format!("{name} has more than {MOST} in it"));
        }
        let within = |what: &str, v: f64, low: f64, high: f64| {
            if (low..=high).contains(&v) {
                Ok(())
            } else {
                Err(format!("{name}: {what} is not from {low} to {high}"))
            }
        };
        within("gap", self.gap.into(), 5.0, 60.0)?;
        within("spacing", self.spacing.into(), 1.5, 10.0)?;
        within("refill_seconds", self.refill_seconds, 0.0, 3600.0)?;
        for p in &self.players {
            within("level", p.level.into(), 1.0, 1000.0)?;
            within("outfits", p.outfits.into(), 1.0, 20.0)?;
            if p.kinds.is_empty() {
                return Err(format!("{name}: its players have no kinds"));
            }
        }
        Ok(())
    }
}

/// The presets in `text`.
///
/// # Errors
/// What in it does not read.
pub fn parse(text: &str) -> Result<Vec<Preset>, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        #[serde(default)]
        battle: Vec<Preset>,
    }
    let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
    for (i, p) in file.battle.iter().enumerate() {
        p.check()?;
        if file.battle[..i].iter().any(|q| same(&q.name, &p.name)) {
            return Err(format!("{} is there twice", p.name));
        }
    }
    Ok(file.battle)
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The presets there are now: the file at `path`'s, read afresh, then the built-in ones it does
/// not name. An empty `path` is none.
///
/// # Errors
/// A file that cannot be read.
pub fn load(path: &str) -> Result<Vec<Preset>, String> {
    let builtin = parse(BUILTIN)?;
    if path.is_empty() {
        return Ok(builtin);
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut all = parse(&text).map_err(|e| format!("{path}: {e}"))?;
    for p in builtin {
        if !all.iter().any(|q| same(&q.name, &p.name)) {
            all.push(p);
        }
    }
    Ok(all)
}

/// The preset called `name`, in any case.
#[must_use]
pub fn named<'a>(all: &'a [Preset], name: &str) -> Option<&'a Preset> {
    all.iter().find(|p| same(&p.name, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_presets_read_and_one_is_sixty_against_thirty() {
        let all = parse(BUILTIN).unwrap();
        assert_eq!(named(&all, "Elementals").unwrap().totals(), (60, 30));
        assert!(all.iter().all(|p| p.minutes > 0 && !p.about.is_empty()));
    }

    #[test]
    fn a_preset_that_cannot_be_fought_is_refused_and_says_why() {
        let no = |text: &str, why: &str| {
            let e = parse(text).unwrap_err();
            assert!(e.contains(why), "{e}");
        };
        no("[[battle]]\nname = \"a\"", "needs monsters");
        no("[[battle]]\nname = \"a\"\nspeed = 2", "speed");
        let side = "\n[[battle.monsters]]\nclass = 1\ncount = 1\n[[battle.creatures]]\nclass = 2\ncount = ";
        no(&format!("[[battle]]\nname = \"a b\"{side}1"), "one word");
        no(
            &format!("[[battle]]\nname = \"a\"{side}2000"),
            "more than 2000",
        );
        no(
            &format!("[[battle]]\nname = \"a\"\ngap = 1.0{side}1"),
            "gap",
        );
        let one = format!("[[battle]]\nname = \"a\"{side}1\n");
        no(&format!("{one}{one}"), "twice");
    }

    #[test]
    fn a_file_is_read_afresh_and_goes_over_the_built_in_presets() {
        let path = std::env::temp_dir().join(format!("battles-{}.toml", std::process::id()));
        let write = |n: u32| {
            let text = format!(
                "[[battle]]\nname = \"siege\"\n[[battle.monsters]]\nclass = 1\ncount = {n}\n[[battle.creatures]]\nclass = 2\ncount = 1\n"
            );
            std::fs::write(&path, text).unwrap();
            let all = load(path.to_str().unwrap()).unwrap();
            assert!(named(&all, "skirmish").is_some());
            named(&all, "siege").unwrap().totals()
        };
        assert_eq!(write(7), (7, 1));
        assert_eq!(write(9), (9, 1));
        std::fs::remove_file(&path).unwrap();
        assert!(load(path.to_str().unwrap()).is_err());
    }
}
