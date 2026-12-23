//! One lock on the game numbers of the Cube survey (issue 1342).
//!
//! A game number decides every deck and draw of a Cube game. The numbers from
//! `CUBE_RESERVED_FROM_V1` up are kept for one survey and one confirmation,
//! and a number that was ever dealt early is spoiled. So an old test or tool
//! that makes Cube decks from a number it is given passes the number through
//! here before its first deck. A small range below the boundary is kept for
//! the crash check of the survey program. The lock prevents accidents. It is
//! not security.
//!
//! Test builds have this module without `eternal-fixtures` too, because the
//! Cube dealer and its made-up pool tests compile there.

/// Game numbers from here up are reserved for real runs.
pub const CUBE_RESERVED_FROM_V1: u64 = 1 << 63;

/// Reserved numbers that public tests already use, as inclusive ranges.
pub const CUBE_KNOWN_SEEDS_V1: [(u64, u64); 5] = [
    (13_888_764_959_166_300_160, 13_888_764_959_166_300_359),
    (13_888_764_959_167_348_736, 13_888_764_959_167_348_739),
    (13_888_764_959_167_348_849, 13_888_764_959_167_348_849),
    (13_888_764_959_167_348_952, 13_888_764_959_167_348_952),
    (u64::MAX, u64::MAX),
];

/// The numbers of the crash check, as an inclusive range of 2^24. No other run
/// of the survey program may use one of them.
pub const CUBE_CRASH_CHECK_SEEDS_V1: (u64, u64) =
    (4_851_011_574_577_496_064, 4_851_011_574_594_273_279);

/// The most numbers one call admits.
const MAX_COUNT: u64 = 100_000;

/// A game number that passed the lock. Only this module makes one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmittedSeed(u64);

impl AdmittedSeed {
    pub fn get(self) -> u64 {
        self.0
    }
}

pub struct CubeSeedLockV1<'a> {
    reserved_from: u64,
    known: &'a [(u64, u64)],
    crash_check: (u64, u64),
}

pub const CUBE_SEED_LOCK_V1: CubeSeedLockV1<'static> = CubeSeedLockV1 {
    reserved_from: CUBE_RESERVED_FROM_V1,
    known: &CUBE_KNOWN_SEEDS_V1,
    crash_check: CUBE_CRASH_CHECK_SEEDS_V1,
};

// Each function checks the whole range before it returns the first number.
impl CubeSeedLockV1<'_> {
    /// Old tests and tools: every number is below the boundary or known, and
    /// none belongs to the crash check.
    pub fn admit_open(&self, first: u64, count: u64) -> Result<Vec<AdmittedSeed>, String> {
        let from = self.reserved_from;
        let rule = format!(
            "numbers from {from} up are kept for real runs, except those public tests already use, \
             and the crash check has numbers of its own"
        );
        admit_range(first, count, &rule, |seed| {
            (seed < from || self.is_known(seed)) && !self.is_crash_check(seed)
        })
    }

    /// A rehearsal: the whole range is below the boundary and holds no number
    /// of the crash check.
    pub fn admit_rehearsal(&self, first: u64, count: u64) -> Result<Vec<AdmittedSeed>, String> {
        let from = self.reserved_from;
        let rule =
            format!("a rehearsal only uses numbers below {from} that no crash check may use");
        admit_range(first, count, &rule, |seed| {
            seed < from && !self.is_crash_check(seed)
        })
    }

    /// A crash check: the whole range is inside its own numbers. Test builds
    /// only.
    #[cfg(test)]
    pub(crate) fn admit_crash_check(
        &self,
        first: u64,
        count: u64,
    ) -> Result<Vec<AdmittedSeed>, String> {
        let (from, to) = self.crash_check;
        let rule = format!("a crash check only uses numbers from {from} to {to}");
        admit_range(first, count, &rule, |seed| self.is_crash_check(seed))
    }

    /// A survey or confirmation: the whole range is at or above the boundary
    /// and holds no known number. Test builds only.
    #[cfg(test)]
    pub(crate) fn admit_reserved(
        &self,
        first: u64,
        count: u64,
    ) -> Result<Vec<AdmittedSeed>, String> {
        let from = self.reserved_from;
        let rule = format!("a real run only uses numbers from {from} up that no public test uses");
        admit_range(first, count, &rule, |seed| {
            seed >= from && !self.is_known(seed)
        })
    }

    /// A lock with a made-up boundary, for tests. No number belongs to the
    /// crash check.
    #[cfg(test)]
    pub(crate) const fn for_test(
        reserved_from: u64,
        known: &'static [(u64, u64)],
    ) -> CubeSeedLockV1<'static> {
        CubeSeedLockV1 {
            reserved_from,
            known,
            crash_check: (1, 0),
        }
    }

    /// The same lock with a made-up range for the crash check, for tests.
    #[cfg(test)]
    pub(crate) const fn with_crash_check(self, first: u64, last: u64) -> Self {
        Self {
            crash_check: (first, last),
            ..self
        }
    }

    fn is_known(&self, seed: u64) -> bool {
        self.known
            .iter()
            .any(|&(first, last)| (first..=last).contains(&seed))
    }

    fn is_crash_check(&self, seed: u64) -> bool {
        let (first, last) = self.crash_check;
        (first..=last).contains(&seed)
    }
}

/// The numbers `first` to `first + count - 1`, or one line that names the
/// first number that failed and the rule.
fn admit_range(
    first: u64,
    count: u64,
    rule: &str,
    passes: impl Fn(u64) -> bool,
) -> Result<Vec<AdmittedSeed>, String> {
    if !(1..=MAX_COUNT).contains(&count) {
        return Err(format!(
            "game number {first} refused: a range has 1 to {MAX_COUNT} numbers, not {count}"
        ));
    }
    let last = first.checked_add(count - 1).ok_or_else(|| {
        format!("game number 2^64 refused: {count} numbers from {first} do not fit in 64 bits")
    })?;
    match (first..=last).find(|&seed| !passes(seed)) {
        Some(seed) => Err(format!("game number {seed} refused: {rule}")),
        None => Ok((first..=last).map(AdmittedSeed).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up boundary, with a known range and a known single number.
    const B: u64 = 1_000_000;
    const LOCK: CubeSeedLockV1<'static> =
        CubeSeedLockV1::for_test(B, &[(1_000_010, 1_000_013), (1_000_020, 1_000_020)]);

    // Both arrays are in the order open, rehearsal, reserved.
    const RULES: [&str; 3] = ["except those", "a rehearsal", "a real run"];

    fn all_three(first: u64, count: u64) -> [Result<Vec<AdmittedSeed>, String>; 3] {
        [
            LOCK.admit_open(first, count),
            LOCK.admit_rehearsal(first, count),
            LOCK.admit_reserved(first, count),
        ]
    }

    fn assert_refused(result: Result<Vec<AdmittedSeed>, String>, number: &str, rule: &str) {
        let error = result.unwrap_err();
        let start = format!("game number {number} refused: ");
        assert!(error.starts_with(&start), "{error}, not {number}");
        assert!(error.contains(rule) && !error.contains('\n'), "{error}");
    }

    #[test]
    fn issue1342_seed_lock_checks_the_whole_range() {
        // The first number that each function refuses, or none.
        for (first, count, refused) in [
            (0, 1, [None, None, Some(0)]),
            (B - 1, 1, [None, None, Some(B - 1)]),
            (B, 1, [Some(B), Some(B), None]),
            (B + 1, 1, [Some(B + 1), Some(B + 1), None]),
            // Up to the boundary, across it, and from it to the first known number.
            (B - 3, 3, [None, None, Some(B - 3)]),
            (B - 3, 5, [Some(B), Some(B), Some(B - 3)]),
            (B, 10, [Some(B), Some(B), None]),
            // Known numbers only.
            (B + 20, 1, [None, Some(B + 20), Some(B + 20)]),
            (B + 10, 4, [None, Some(B + 10), Some(B + 10)]),
            // A known number at the end, at the start, and just outside both ends.
            (B + 8, 3, [Some(B + 8), Some(B + 8), Some(B + 10)]),
            (B + 13, 3, [Some(B + 14), Some(B + 13), Some(B + 13)]),
            (B + 14, 6, [Some(B + 14), Some(B + 14), None]),
            // The last number there is. This lock does not know it.
            (u64::MAX, 1, [Some(u64::MAX), Some(u64::MAX), None]),
        ] {
            for ((result, refused), rule) in
                all_three(first, count).into_iter().zip(refused).zip(RULES)
            {
                match refused {
                    Some(seed) => assert_refused(result, &seed.to_string(), rule),
                    None => {
                        let seeds = result.unwrap().into_iter().map(AdmittedSeed::get);
                        assert!(seeds.eq(first..=first + (count - 1)), "{first}, {count}");
                    }
                }
            }
        }
    }

    #[test]
    fn issue1342_seed_lock_bounds_the_count() {
        // Every number of these ranges is fine, so only the count can fail.
        let ranges = |count| {
            [
                LOCK.admit_open(0, count),
                LOCK.admit_rehearsal(0, count),
                LOCK.admit_reserved(B + 21, count),
            ]
        };
        for count in [0, 100_001] {
            for (result, first) in ranges(count).into_iter().zip([0, 0, B + 21]) {
                let rule = format!("1 to 100000 numbers, not {count}");
                assert_refused(result, &first.to_string(), &rule);
            }
        }
        for result in ranges(100_000) {
            assert_eq!(result.unwrap().len(), 100_000);
        }
    }

    #[test]
    fn issue1342_seed_lock_does_not_wrap() {
        for count in [2, 100_000] {
            for result in all_three(u64::MAX, count) {
                assert_refused(result, "2^64", "do not fit in 64 bits");
            }
        }
    }

    /// One range belongs to the crash check alone. A range that only touches it
    /// is refused on both sides.
    #[test]
    fn issue1342_seed_lock_keeps_the_crash_check_apart() {
        let lock = CubeSeedLockV1::for_test(B, &[]).with_crash_check(500, 599);
        // The first number that a crash check refuses, and everything else.
        for (first, count, [crash, others]) in [
            (500, 1, [None, Some(500)]),
            (599, 1, [None, Some(599)]),
            (500, 100, [None, Some(500)]),
            (499, 1, [Some(499), None]),
            (600, 1, [Some(600), None]),
            (400, 100, [Some(400), None]),
            // One number too many at each end, and more than the whole range.
            (499, 2, [Some(499), Some(500)]),
            (599, 2, [Some(600), Some(599)]),
            (400, 300, [Some(400), Some(500)]),
        ] {
            for (result, refused, rule) in [
                (
                    lock.admit_crash_check(first, count),
                    crash,
                    "from 500 to 599",
                ),
                (
                    lock.admit_rehearsal(first, count),
                    others,
                    "that no crash check may use",
                ),
                (
                    lock.admit_open(first, count),
                    others,
                    "the crash check has numbers of its own",
                ),
            ] {
                match refused {
                    Some(seed) => assert_refused(result, &seed.to_string(), rule),
                    None => {
                        let seeds = result.unwrap().into_iter().map(AdmittedSeed::get);
                        assert!(seeds.eq(first..first + count), "{first}, {count}");
                    }
                }
            }
        }
        // Without such a range no number is one of the crash check.
        for seed in [0, 1, 500, B, u64::MAX] {
            assert!(LOCK.admit_crash_check(seed, 1).is_err(), "{seed}");
        }
    }

    #[test]
    fn issue1342_seed_lock_ships_the_published_numbers() {
        // 2^63, as the last open number plus one.
        assert_eq!(CUBE_RESERVED_FROM_V1, 9_223_372_036_854_775_807_u64 + 1);
        assert_eq!(
            CUBE_KNOWN_SEEDS_V1,
            [
                (13_888_764_959_166_300_160, 13_888_764_959_166_300_359),
                (13_888_764_959_167_348_736, 13_888_764_959_167_348_739),
                (13_888_764_959_167_348_849, 13_888_764_959_167_348_849),
                (13_888_764_959_167_348_952, 13_888_764_959_167_348_952),
                (18_446_744_073_709_551_615, 18_446_744_073_709_551_615),
            ]
        );
        assert_eq!(CUBE_SEED_LOCK_V1.reserved_from, CUBE_RESERVED_FROM_V1);
        assert_eq!(CUBE_SEED_LOCK_V1.known, CUBE_KNOWN_SEEDS_V1);
        for (first, last) in CUBE_KNOWN_SEEDS_V1 {
            let count = last - first + 1;
            let open = CUBE_SEED_LOCK_V1.admit_open(first, count).unwrap();
            assert_eq!(open.len() as u64, count);
            assert!(CUBE_SEED_LOCK_V1.admit_rehearsal(first, count).is_err());
            assert!(CUBE_SEED_LOCK_V1.admit_reserved(first, count).is_err());
        }

        // 2^24 numbers below the boundary, so a survey cannot touch them.
        let (first, last) = CUBE_CRASH_CHECK_SEEDS_V1;
        assert_eq!(
            [first, last],
            [0x4352_4153_4800_0000, 0x4352_4153_48ff_ffff]
        );
        assert!(last < CUBE_RESERVED_FROM_V1);
        assert_eq!(CUBE_SEED_LOCK_V1.crash_check, CUBE_CRASH_CHECK_SEEDS_V1);
        for (seed, crash_check) in [
            (first - 1, false),
            (first, true),
            (last, true),
            (last + 1, false),
        ] {
            let crash = CUBE_SEED_LOCK_V1.admit_crash_check(seed, 1);
            let rehearsal = CUBE_SEED_LOCK_V1.admit_rehearsal(seed, 1);
            let open = CUBE_SEED_LOCK_V1.admit_open(seed, 1);
            assert_eq!(crash.is_ok(), crash_check, "{seed}");
            assert_eq!(rehearsal.is_err(), crash_check, "{seed}");
            assert_eq!(open.is_err(), crash_check, "{seed}");
            assert!(CUBE_SEED_LOCK_V1.admit_reserved(seed, 1).is_err());
        }
    }
}
