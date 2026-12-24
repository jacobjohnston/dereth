//! What an AI Player carries, by level: one table of buckets. The command crate fills packs from
//! it; trading reads its coin allowance.

/// One level band: its loot tier, coin ranges in pyreals, and how many items of each kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bucket {
    pub low: u32,
    pub high: u32,
    pub tier: u32,
    pub pyreals: (u64, u64),
    pub notes: (u64, u64),
    pub weapons: u32,
    pub armor: u32,
    pub jewelry: u32,
    pub gems: u32,
    pub scrolls: u32,
    pub consumables: u32,
    /// Trade goods by name, each with a count range.
    pub goods: &'static [(&'static str, u32, u32)],
}

const fn b(
    low: u32,
    high: u32,
    tier: u32,
    pyreals: (u64, u64),
    notes: (u64, u64),
    n: [u32; 6],
    goods: &'static [(&'static str, u32, u32)],
) -> Bucket {
    Bucket {
        low,
        high,
        tier,
        pyreals,
        notes,
        weapons: n[0],
        armor: n[1],
        jewelry: n[2],
        gems: n[3],
        scrolls: n[4],
        consumables: n[5],
        goods,
    }
}

/// The buckets, by level; the last runs to any level.
pub const BUCKETS: &[Bucket] = &[
    b(
        1,
        9,
        1,
        (500, 2_000),
        (0, 0),
        [1, 1, 0, 1, 1, 3],
        &[("Lead Scarab", 5, 15)],
    ),
    b(
        10,
        19,
        1,
        (2_000, 6_000),
        (0, 0),
        [1, 2, 1, 2, 2, 4],
        &[
            ("Sturdy Iron Key", 0, 1),
            ("Lead Scarab", 10, 20),
            ("Iron Scarab", 5, 10),
        ],
    ),
    b(
        20,
        39,
        2,
        (6_000, 15_000),
        (0, 25_000),
        [2, 2, 1, 3, 3, 5],
        &[
            ("Sturdy Iron Key", 1, 2),
            ("Iron Scarab", 10, 20),
            ("Copper Scarab", 5, 15),
            ("Prismatic Taper", 0, 20),
        ],
    ),
    b(
        40,
        59,
        3,
        (15_000, 30_000),
        (50_000, 100_000),
        [2, 3, 2, 4, 3, 5],
        &[
            ("Sturdy Iron Key", 2, 4),
            ("Copper Scarab", 10, 20),
            ("Silver Scarab", 5, 15),
            ("Prismatic Taper", 20, 50),
        ],
    ),
    b(
        60,
        79,
        4,
        (20_000, 40_000),
        (150_000, 300_000),
        [2, 3, 2, 4, 4, 6],
        &[
            ("Sturdy Iron Key", 3, 6),
            ("Silver Scarab", 10, 20),
            ("Gold Scarab", 5, 15),
            ("Prismatic Taper", 30, 60),
            ("Sturdy Steel Key", 0, 1),
        ],
    ),
    b(
        80,
        99,
        5,
        (25_000, 50_000),
        (300_000, 600_000),
        [3, 4, 3, 5, 4, 6],
        &[
            ("Sturdy Iron Key", 4, 8),
            ("Gold Scarab", 10, 20),
            ("Pyreal Scarab", 3, 10),
            ("Prismatic Taper", 40, 80),
            ("Sturdy Steel Key", 0, 2),
        ],
    ),
    b(
        100,
        125,
        6,
        (30_000, 60_000),
        (600_000, 1_200_000),
        [3, 4, 3, 6, 5, 6],
        &[
            ("Sturdy Iron Key", 5, 10),
            ("Pyreal Scarab", 5, 15),
            ("Platinum Scarab", 3, 10),
            ("Prismatic Taper", 50, 100),
            ("Sturdy Steel Key", 1, 3),
        ],
    ),
    b(
        126,
        179,
        7,
        (40_000, 80_000),
        (1_200_000, 2_500_000),
        [3, 5, 4, 6, 5, 6],
        &[
            ("Sturdy Iron Key", 6, 12),
            ("Platinum Scarab", 5, 15),
            ("Diamond Scarab", 1, 5),
            ("Prismatic Taper", 50, 100),
            ("Sturdy Steel Key", 1, 3),
            ("Mana Forge Key", 0, 1),
        ],
    ),
    b(
        180,
        u32::MAX,
        8,
        (50_000, 100_000),
        (2_500_000, 5_000_000),
        [4, 5, 4, 8, 6, 6],
        &[
            ("Sturdy Iron Key", 8, 15),
            ("Platinum Scarab", 10, 20),
            ("Diamond Scarab", 3, 8),
            ("Prismatic Taper", 50, 100),
            ("Sturdy Steel Key", 2, 4),
            ("Mana Forge Key", 0, 2),
        ],
    ),
];

/// The bucket of `level` (below 1 counts as 1).
#[must_use]
pub fn bucket(level: u32) -> &'static Bucket {
    BUCKETS
        .iter()
        .find(|b| level.max(1) >= b.low && level <= b.high)
        .unwrap_or(&BUCKETS[BUCKETS.len() - 1])
}

/// The most coin and notes a pack of `level` is filled with, in pyreals.
#[must_use]
pub fn allowance(level: u32) -> u64 {
    let b = bucket(level);
    b.pyreals.1 + b.notes.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buckets_are_contiguous_from_level_1_to_275() {
        assert_eq!(BUCKETS[0].low, 1);
        for pair in BUCKETS.windows(2) {
            assert_eq!(pair[0].high + 1, pair[1].low, "{pair:?}");
        }
        for b in BUCKETS {
            assert!(
                b.pyreals.0 <= b.pyreals.1 && b.notes.0 <= b.notes.1,
                "{b:?}"
            );
            assert!(b.goods.iter().all(|(_, lo, hi)| lo <= hi), "{b:?}");
        }
        for level in 1..=275 {
            let b = bucket(level);
            assert!(b.low <= level && level <= b.high, "{level}");
        }
        assert_eq!(allowance(15), 6_000);
        assert_eq!(allowance(110), 1_260_000);
    }
}
