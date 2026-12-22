//! EXACT backtracking mana payment solver.
//!
//! `Cost` describes a spell/ability's mana requirement as a set of pips
//! (colored / hybrid / phyrexian) plus a generic amount. `solve` finds a
//! `PaymentPlan` -- which floating pool mana and which untapped mana
//! sources pay for which part of the cost -- by exact backtracking over
//! pip/source assignment, not a greedy heuristic. See
//! `backtracking_is_required_for_modal_sources` below for a case greedy
//! gets wrong: a dual source assigned to the wrong pip first can strand a
//! later pip only that dual could pay.

use crate::ids::{ObjectId, PlayerId};
use crate::state::GameState;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ManaColor {
    W,
    U,
    B,
    R,
    G,
    C,
}

impl ManaColor {
    pub const ALL: [ManaColor; 6] = [
        ManaColor::W,
        ManaColor::U,
        ManaColor::B,
        ManaColor::R,
        ManaColor::G,
        ManaColor::C,
    ];

    /// Index into `PlayerState::mana_pool` ([W, U, B, R, G, C]).
    pub fn pool_index(self) -> usize {
        match self {
            ManaColor::W => 0,
            ManaColor::U => 1,
            ManaColor::B => 2,
            ManaColor::R => 3,
            ManaColor::G => 4,
            ManaColor::C => 5,
        }
    }

    pub fn from_code(c: &str) -> Option<ManaColor> {
        match c {
            "W" => Some(ManaColor::W),
            "U" => Some(ManaColor::U),
            "B" => Some(ManaColor::B),
            "R" => Some(ManaColor::R),
            "G" => Some(ManaColor::G),
            "C" => Some(ManaColor::C),
            _ => None,
        }
    }
}

/// Check the complete addition before publishing any part of a mana event.
pub(crate) fn pool_after_add(mut pool: [u8; 6], colors: &[ManaColor]) -> Option<[u8; 6]> {
    for &color in colors {
        let slot = &mut pool[color.pool_index()];
        *slot = slot.checked_add(1)?;
    }
    Some(pool)
}

/// Fixed-capacity, non-allocating set of mana colors. Bounded by
/// `ManaColor::ALL.len()`, which every printed mana ability stays within, so
/// capacity is never exceeded in practice. Exists so hot paths that must not
/// touch the heap (such as flat-action validation) can compute the same
/// small color sets that `CardDef::primary_mana_ability_choices` and
/// `engine::available_mana_ability_choices` return as an owned `Vec`
/// elsewhere.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ManaColorSetV1 {
    colors: [ManaColor; ManaColorSetV1::CAPACITY],
    len: u8,
}

impl ManaColorSetV1 {
    const CAPACITY: usize = ManaColor::ALL.len();

    pub(crate) fn new() -> Self {
        Self {
            colors: [ManaColor::W; ManaColorSetV1::CAPACITY],
            len: 0,
        }
    }

    /// Appends `color`. Every real caller stays within `CAPACITY` colors
    /// (see the type doc); the bounds guard only prevents a panic if that
    /// invariant is ever violated instead of silently corrupting state.
    pub(crate) fn push(&mut self, color: ManaColor) {
        if usize::from(self.len) < ManaColorSetV1::CAPACITY {
            self.colors[usize::from(self.len)] = color;
            self.len += 1;
        }
    }

    pub(crate) fn as_slice(&self) -> &[ManaColor] {
        &self.colors[..usize::from(self.len)]
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub(crate) fn contains(&self, color: ManaColor) -> bool {
        self.as_slice().contains(&color)
    }
}

/// Deterministic policy for spending already-floating mana on generic
/// requirements. Magic permits any color, so the choice is strategically
/// observable whenever multiple colors remain. XMage's `ManaCostImpl`
/// checks colorless, black, blue, white, green, then red; matching that
/// order keeps automatic kernel payments aligned with the reference runner
/// and, importantly for Rally, preserves red before green when possible.
const GENERIC_POOL_PAYMENT_ORDER: [ManaColor; 6] = [
    ManaColor::C,
    ManaColor::B,
    ManaColor::U,
    ManaColor::W,
    ManaColor::G,
    ManaColor::R,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum Pip {
    Colored(ManaColor),
    Hybrid(ManaColor, ManaColor),
    Phyrexian(ManaColor),
    /// Runtime payment permission: retain the printed Phyrexian color and
    /// the two-life alternative, but any color of mana may pay the pip.
    PhyrexianAnyColor(ManaColor),
}

impl Pip {
    fn accepts_life(self) -> bool {
        matches!(self, Self::Phyrexian(_) | Self::PhyrexianAnyColor(_))
    }
}

/// A spell/ability's mana requirement. `pips` is `'static` because every
/// `Cost` this increment constructs comes from the generated `CARD_DEFS`
/// table (see `card_def.rs` / `build.rs`); nothing here prevents a future
/// increment adding an owned-slice variant for runtime-built costs (e.g. an
/// alternative cost).
/// Derives `Serialize` so the diagnostic full-state hash includes a pending
/// cast's exact override. It deliberately does not derive `Deserialize`:
/// rebuilding a `&'static [Pip]` requires registry ownership that the current
/// snapshot API does not need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct Cost {
    pub pips: &'static [Pip],
    pub generic: u8,
    pub x_count: u8,
}

impl Cost {
    fn generic_for_x(&self, x: u8) -> u32 {
        u32::from(self.generic) + u32::from(self.x_count) * u32::from(x)
    }

    pub const fn zero() -> Cost {
        Cost {
            pips: &[],
            generic: 0,
            x_count: 0,
        }
    }
}

/// An untapped mana-producing permanent available to pay a cost. `choices`
/// lists every color it could produce (basics have exactly one; this shape
/// is what makes multi-choice producers -- and therefore backtracking --
/// meaningful).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManaSource {
    pub id: ObjectId,
    pub choices: Vec<ManaColor>,
    /// Yield of the printed ability, sampled when planning the payment.
    /// An independent plain tap always produces one, even on a land with
    /// a variable printed yield.
    pub yield_per_tap: u8,
    /// Bits indexed by ManaColor::pool_index for the choices where the
    /// planner selected a plain grant over the land's original ability.
    #[cfg(feature = "eternal-fixtures")]
    pub granted_colors: u8,
    /// A Tablet's second red is accounted for directly, never through the
    /// ordinary byte-sized pool. A one-unit alias (e.g. Convoke) has no bonus.
    #[cfg(feature = "popular-202612-fixtures")]
    pub tablet_double: bool,
}

impl ManaSource {
    fn same_payment_options(&self, other: &Self) -> bool {
        #[cfg(feature = "eternal-fixtures")]
        if self.granted_colors != other.granted_colors {
            return false;
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if self.tablet_double != other.tablet_double {
            return false;
        }
        self.yield_per_tap == other.yield_per_tap && self.choices == other.choices
    }

    #[cfg(feature = "eternal-fixtures")]
    fn retain_granted_choices(&mut self) {
        let grants = self.granted_colors;
        self.choices
            .retain(|color| grants & (1 << color.pool_index()) != 0);
        self.yield_per_tap = 1;
    }

    #[cfg(feature = "eternal-fixtures")]
    fn grants_after_overflow(&self, state: &GameState, land: ObjectId) -> Option<Self> {
        if self.yield_per_tap <= 1 {
            return None;
        }
        // The first pass assigns a shared color to the printed ability.
        // Recover a distinct grant of that color, such as Abundant Growth
        // giving Tolarian Academy a second way to tap for blue.
        let (_, separate) = crate::standard_legends_v1::mana_grants_v1(state, land);
        if self.granted_colors == 0 && separate.is_empty() {
            return None;
        }
        let mut grant = self.clone();
        for color in separate.as_slice() {
            grant.granted_colors |= 1 << color.pool_index();
        }
        grant.retain_granted_choices();
        (!grant.choices.is_empty()).then_some(grant)
    }

    fn yield_for(&self, _color: ManaColor) -> u8 {
        #[cfg(feature = "eternal-fixtures")]
        if self.granted_colors & (1 << _color.pool_index()) != 0 {
            return 1;
        }
        self.yield_per_tap.max(1)
    }

    fn generic_yield(&self) -> u8 {
        self.choices.first().map_or(0, |&c| self.yield_for(c))
    }

    fn ordinary_credit(&self, extra: u8) -> u8 {
        #[cfg(feature = "popular-202612-fixtures")]
        if self.tablet_double {
            return 0;
        }
        extra
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PaymentPlan {
    pub restricted_pool_used: Vec<usize>,
    /// Newly tapped sources and the color each was tapped for, in the order
    /// they were committed (provenance).
    pub taps: Vec<(ObjectId, ManaColor)>,
    /// Subset of taps paid by plain grants. Capture the selected ability
    /// before any source can move or lose its grant during commitment.
    #[cfg(feature = "eternal-fixtures")]
    pub granted_taps: Vec<ObjectId>,
    /// Spending from the running pool ([W, U, B, R, G, C]), including
    /// credits from earlier taps. Eligible restricted units spent from the
    /// initial pool are split out into `restricted_pool_used` before commit.
    pub pool_used: [u8; 6],
    /// Life paid for phyrexian pips.
    pub life_paid: i32,
    /// Extra yield credited to the pool, by color. Single-yield sources
    /// never add to this array.
    ///
    /// Accounting contract, relied on by `engine::pay_plan`. Writing
    /// `taps(c)` for the sum of directly spent `tap_amount`s of color `c`:
    ///
    /// * the taps add `taps(c) + surplus[c]` mana of color `c` in total
    ///   (direct payment plus credits);
    /// * the cost consumes `taps(c) + pool_used[c]` of color `c` (each
    ///   tap's direct payment, plus every unit drawn out of the running
    ///   pool, whether that unit was already floating or was credited by an
    ///   earlier tap in this same plan);
    /// * so the net effect on the controller's floating pool is exactly
    ///   `surplus[c] - pool_used[c]`, and `pool_used[c]` never exceeds
    ///   `floating[c] + surplus[c]` because the running pool is seeded with
    ///   the former and credited only the latter.
    ///
    /// A tap whose extra yield is consumed inside the same payment (an
    /// assembled Tower paying a three-generic spell by itself) therefore
    /// records no surplus: the mana was added and spent atomically and
    /// never reaches the pool.
    pub surplus: [u8; 6],
    /// Extra units spent directly by a single tap, keyed by physical source.
    /// A tap that pays three generic has one entry with two extra units.
    /// Credits spent through `pool_used` must not also appear here.
    pub extra_spent: Vec<(ObjectId, u8)>,
    /// Only a surviving unit from an actual two-mana Eldrazi Temple tap
    /// is restricted. Other colorless sources can leave ordinary mana.
    #[cfg(feature = "eternal-fixtures")]
    pub temple_surplus: Vec<ObjectId>,
    /// Each surviving second red keeps its producing Tablet and restriction.
    #[cfg(feature = "popular-202612-fixtures")]
    pub tablet_surplus: Vec<ObjectId>,
    /// A triggered mana ability fits after the planned pool spend, but
    /// would overflow if all taps were credited before the debit.
    #[cfg(feature = "eternal-fixtures")]
    pub tap_bonus_needs_wide_commit: bool,
}

impl PaymentPlan {
    pub(crate) fn tap_amount(&self, id: ObjectId) -> u8 {
        self.extra_spent
            .iter()
            .find(|(source, _)| *source == id)
            .map_or(1, |&(_, extra)| 1 + extra)
    }

    pub(crate) fn spent_from_taps(&self) -> usize {
        self.taps.len()
            + self
                .extra_spent
                .iter()
                .map(|&(_, n)| usize::from(n))
                .sum::<usize>()
    }

    /// The floating mana was spent first. If its ordinary debit plus
    /// consumed pip credits exceeds a byte, bill the excess to the taps
    /// that produced those credits, in the same order they were spent.
    fn charge_spent_credits(
        &mut self,
        index: usize,
        mut excess: u8,
        sources: &[ManaSource],
        choices: Option<&SpellSourceChoicesV1>,
    ) -> Option<()> {
        for &(token, color) in &self.taps {
            if color.pool_index() != index {
                continue;
            }
            let (source, id) = tapped_source(token, sources, choices);
            let credit = source.ordinary_credit(source.yield_for(color) - 1);
            if credit == 0 || self.tap_amount(id) != 1 {
                continue;
            }
            let direct = excess.min(credit);
            self.extra_spent.push((id, direct));
            self.surplus[index] = self.surplus[index].checked_sub(direct)?;
            excess -= direct;
            if excess == 0 {
                return Some(());
            }
        }
        None
    }

    /// Add a tap's extra mana to the surplus, which holds at most 255 of a
    /// color. As a last resort, first bill the credits that are already
    /// spent. `unspent` is what the running pool has left of this color.
    fn credit_extra(
        &mut self,
        index: usize,
        extra: u8,
        unspent: u32,
        sources: &[ManaSource],
        choices: Option<&SpellSourceChoicesV1>,
    ) -> Option<()> {
        if self.surplus[index].checked_add(extra).is_none() {
            if !last_resort::trying() {
                last_resort::missed();
                return None;
            }
            // Floating mana was spent first, so the rest are credits.
            let credits = self.surplus[index];
            let spent = credits.saturating_sub(u8::try_from(unspent).unwrap_or(u8::MAX));
            if spent == 0 {
                return None;
            }
            self.charge_spent_credits(index, spent, sources, choices)?;
        }
        self.surplus[index] = self.surplus[index].checked_add(extra)?;
        Some(())
    }
}

/// One floating restricted unit, retaining its producing incarnation after
/// that permanent leaves. Keeping it separate prevents an ordinary ability
/// payment from treating restricted colored mana as generic unrestricted mana.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RestrictedManaUnitV1 {
    pub color: ManaColor,
    pub restriction: crate::card_def::ManaSpendRestrictionDef,
    pub source: crate::state::ObjectLinkV4,
    pub source_card_def: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RestrictedManaPoolV1(pub Vec<RestrictedManaUnitV1>);
impl RestrictedManaPoolV1 {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
impl std::hash::Hash for RestrictedManaPoolV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.0.is_empty() {
            std::hash::Hash::hash(&"restricted-mana-pool/v1", state);
            std::hash::Hash::hash(&self.0, state);
        }
    }
}

pub(crate) fn resolved_source_restriction_v60(
    state: &GameState,
    source: ObjectId,
    restriction: crate::card_def::ManaSpendRestrictionDef,
) -> Option<crate::card_def::ManaSpendRestrictionDef> {
    match restriction {
        crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(None) => {
            let object = state.objects.try_get(source)?;
            if !crate::banner_of_kinship_v1::entry::owns_courtyard(object.card_def)
                || object.zone != crate::state::Zone::Battlefield
                || !crate::continuous_characteristics_v1::printed_abilities_active(state, source)
                || !crate::standard_cards_v1::mana_abilities_active(
                    state,
                    source,
                    &crate::card_def::CARD_DEFS[usize::from(object.card_def)],
                )
            {
                return None;
            }
            let chosen =
                crate::banner_of_kinship_v1::entry::authenticated_type(state, source).ok()?;
            Some(crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(Some(chosen)))
        }
        crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(Some(_)) => None,
        _ => Some(restriction),
    }
}
fn authenticated_restricted_unit_v60(state: &GameState, unit: &RestrictedManaUnitV1) -> bool {
    match unit.restriction {
        crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(Some(chosen)) => {
            crate::banner_of_kinship_v1::entry::historical_courtyard_type(
                state,
                unit.source,
                unit.source_card_def,
            ) == Ok(chosen)
        }
        crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(None) => false,
        _ => true,
    }
}

/// A last try at a payment that a full pool refused. Every payment the
/// usual search finds is kept, so the last try starts only after all the
/// alternatives of the outermost quote have failed: each balance, number of
/// cards exiled with Delve, creature choice, and a Treasure.
#[cfg(feature = "eternal-fixtures")]
mod last_resort {
    use std::cell::Cell;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Attempt {
        Usual,
        /// The usual attempt met a payment the last one may complete.
        Missed,
        Last,
    }

    /// The extra work done so far, shared by all alternatives of a quote.
    #[derive(Clone, Copy, Default)]
    struct Work {
        payer_sets: u32,
        symbol_steps: u32,
    }

    /// Each set leaves out some of the lands and other payers.
    const MAX_PAYER_SETS: u32 = 128;
    /// Each step tries to pay one mana symbol, or the generic mana. This is
    /// the limit of the last try. After a usual search with more steps there
    /// is no last try, and `limited_search` stops the usual one here too.
    const MAX_SYMBOL_STEPS: u32 = 16_384;
    /// A usual search with more steps than this checks at each further step
    /// whether the mana that is left can still be enough. Nearly all searches
    /// are shorter, and there the check would cost more than it saves.
    const CHECK_CAPACITY_AFTER: u32 = 1_024;

    thread_local! {
        static ATTEMPT: Cell<Option<Attempt>> = const { Cell::new(None) };
        static WORK: Cell<Option<Work>> = const { Cell::new(None) };
        /// The symbol steps of the usual search, counted up to one more than
        /// the limit.
        static USUAL_STEPS: Cell<u32> = const { Cell::new(0) };
        /// Whether the usual search stops at the limit.
        static LIMITED: Cell<bool> = const { Cell::new(false) };
    }

    #[cfg(test)]
    thread_local! {
        /// All work of this thread, whatever limit it was under: symbol steps
        /// of the usual search, payer sets, symbol steps of the last tries.
        static DONE: Cell<[u32; 3]> = const { Cell::new([0; 3]) };
    }

    /// What `quote` finds, and the work it did, as `DONE` lists it.
    #[cfg(test)]
    pub(crate) fn count_work<T>(quote: impl FnOnce() -> T) -> (T, [u32; 3]) {
        let before = DONE.get();
        let found = quote();
        let after = DONE.get();
        (found, std::array::from_fn(|i| after[i] - before[i]))
    }

    /// Counts one piece of work for the tests.
    fn note(_kind: usize) {
        #[cfg(test)]
        {
            let mut done = DONE.get();
            done[_kind] += 1;
            DONE.set(done);
        }
    }

    /// Goes back to the attempt before this one.
    struct EndAttempt(Option<Attempt>);

    impl Drop for EndAttempt {
        fn drop(&mut self) {
            ATTEMPT.set(self.0);
        }
    }

    /// Runs `quote`, which must not change anything. If it finds no payment
    /// because the pool was too full, runs it once more with the last
    /// resorts allowed, unless it already searched for long. A quote inside
    /// another one leaves that to it.
    pub(crate) fn or_last_resort<T>(quote: impl Fn() -> T, paid: impl Fn(&T) -> bool) -> T {
        if ATTEMPT.get().is_some() {
            return quote();
        }
        let _limit = share_limit();
        let _end = EndAttempt(None);
        ATTEMPT.set(Some(Attempt::Usual));
        if !LIMITED.get() {
            USUAL_STEPS.set(0);
        }
        let usual = quote();
        if paid(&usual) || ATTEMPT.get() != Some(Attempt::Missed) || usual_was_long() {
            return usual;
        }
        ATTEMPT.set(Some(Attempt::Last));
        let last = quote();
        if paid(&last) {
            last
        } else {
            usual
        }
    }

    /// Runs `quote` with the usual search only. A menu that offers every
    /// amount up to the highest one uses this: a last try can pay a high
    /// amount although a lower one stays unpayable. So does a cast whose
    /// amount is still open, and a cost whose later choices are not checked
    /// against the payment.
    pub(crate) fn without_last_resort<T>(quote: impl FnOnce() -> T) -> T {
        let outer = ATTEMPT.replace(Some(Attempt::Usual));
        let _end = EndAttempt(outer);
        if outer.is_none() && !LIMITED.get() {
            USUAL_STEPS.set(0);
        }
        quote()
    }

    struct EndLimit;

    impl Drop for EndLimit {
        fn drop(&mut self) {
            LIMITED.set(false);
        }
    }

    /// Whether `payable` finds a payment with a limit on its usual search
    /// too, or `None` if that ran out before it found one.
    pub(crate) fn limited_search(payable: impl FnOnce() -> bool) -> Option<bool> {
        let _end = EndLimit;
        LIMITED.set(true);
        USUAL_STEPS.set(0);
        let paid = payable();
        (paid || !usual_was_long()).then_some(paid)
    }

    /// Whether this is such a search: a menu checks one of its amounts.
    pub(crate) fn checks_one_amount() -> bool {
        LIMITED.get()
    }

    fn usual_was_long() -> bool {
        USUAL_STEPS.get() > MAX_SYMBOL_STEPS
    }

    /// Whether this quote has searched for so long that each further step
    /// checks the mana that is left.
    pub(super) fn checks_capacity() -> bool {
        ATTEMPT.get().is_some() && USUAL_STEPS.get() > CHECK_CAPACITY_AFTER
    }

    #[must_use]
    pub(crate) struct SharedLimit {
        outermost: bool,
    }

    /// Until dropped, all quotes share one limit on their extra work.
    pub(crate) fn share_limit() -> SharedLimit {
        let outermost = WORK.get().is_none();
        if outermost {
            WORK.set(Some(Work::default()));
        }
        SharedLimit { outermost }
    }

    impl Drop for SharedLimit {
        fn drop(&mut self) {
            if self.outermost {
                WORK.set(None);
            }
        }
    }

    pub(super) fn missed() {
        if ATTEMPT.get() == Some(Attempt::Usual) {
            ATTEMPT.set(Some(Attempt::Missed));
        }
    }

    pub(super) fn trying() -> bool {
        ATTEMPT.get() == Some(Attempt::Last)
    }

    /// Whether the symbol search may go on. The usual search only has a limit
    /// in `limited_search`.
    pub(super) fn take_symbol_step() -> bool {
        if !trying() {
            USUAL_STEPS.set((USUAL_STEPS.get() + 1).min(MAX_SYMBOL_STEPS + 1));
            if LIMITED.get() && usual_was_long() {
                return false;
            }
            note(0);
            return true;
        }
        let allowed = take(|work| &mut work.symbol_steps, MAX_SYMBOL_STEPS);
        if allowed {
            note(2);
        }
        allowed
    }

    pub(super) fn take_payer_set() -> bool {
        let allowed = take(|work| &mut work.payer_sets, MAX_PAYER_SETS);
        if allowed {
            note(1);
        }
        allowed
    }

    fn take(count: fn(&mut Work) -> &mut u32, limit: u32) -> bool {
        let Some(mut work) = WORK.get() else {
            return false;
        };
        let used = count(&mut work);
        if *used >= limit {
            return false;
        }
        *used += 1;
        WORK.set(Some(work));
        true
    }
}

/// Only the eternal catalog has a last resort.
#[cfg(not(feature = "eternal-fixtures"))]
mod last_resort {
    pub(crate) fn or_last_resort<T>(quote: impl Fn() -> T, _paid: impl Fn(&T) -> bool) -> T {
        quote()
    }

    pub(crate) fn without_last_resort<T>(quote: impl FnOnce() -> T) -> T {
        quote()
    }

    pub(crate) fn limited_search(payable: impl FnOnce() -> bool) -> Option<bool> {
        Some(payable())
    }

    pub(crate) fn checks_one_amount() -> bool {
        false
    }

    #[must_use]
    pub(crate) struct SharedLimit;

    pub(crate) fn share_limit() -> SharedLimit {
        SharedLimit
    }

    pub(super) fn missed() {}

    pub(super) fn trying() -> bool {
        false
    }

    pub(super) fn checks_capacity() -> bool {
        false
    }

    pub(super) fn take_symbol_step() -> bool {
        true
    }
}

#[cfg(all(test, feature = "eternal-fixtures"))]
pub(crate) use last_resort::count_work;
pub(crate) use last_resort::{
    checks_one_amount, limited_search, or_last_resort, share_limit, without_last_resort,
};

/// Whether tapping everything could give `player` more mana than one color
/// of the pool can hold. If it can't, there is always room for tap triggers,
/// and a larger X is never easier to pay than a smaller one. This counts all
/// colors together, and two mana for a permanent that may make only one.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn pool_may_fill(player: PlayerId, state: &GameState) -> bool {
    let seat = &state.players[player.index()];
    let floating = seat
        .mana_pool
        .iter()
        .map(|&n| usize::from(n))
        .sum::<usize>();
    let mut total = floating + seat.restricted_mana_pool.0.len();
    for &id in &seat.battlefield {
        if state.objects.get(id).tapped {
            continue;
        }
        let made = crate::full_text_v1::mana_definition(state, id)
            .and_then(|def| def.conditional_tap_yield)
            .map_or(2, |value| {
                conditional_tap_yield(value, player, state).max(2)
            });
        // A land that leaves when tapped for its printed mana has fewer
        // triggers then, so a granted tap has the most.
        let triggered = crate::eternal_pauper_e6b_v1::tap_bonus(state, id, false);
        total += usize::from(made) + triggered.iter().sum::<usize>();
    }
    total > usize::from(u8::MAX)
}

/// Only the eternal catalog plans for tap triggers.
#[cfg(not(feature = "eternal-fixtures"))]
pub(crate) fn pool_may_fill(_player: PlayerId, _state: &GameState) -> bool {
    false
}

/// A payment counts each land's mana before it taps anything. Gemstone Mine
/// with its last counter leaves when it is tapped, and under Mycosynth
/// Lattice that is one artifact less for Tolarian Academy. So a last try
/// taps the lands that leave after all others, when the counts no longer
/// matter. Payments that the usual search finds keep their order (#1516).
fn tap_leaving_lands_last(_state: &GameState, _plan: &mut PaymentPlan) {
    #[cfg(feature = "eternal-fixtures")]
    if last_resort::trying() {
        use crate::eternal_pauper_e8b_v1::depleted_by_tap;
        use crate::eternal_premodern_p1a_v1::statics::leaves_when_tapped_for_mana;
        let granted = &_plan.granted_taps;
        _plan.taps.sort_by_key(|&(land, _)| {
            !granted.contains(&land)
                && (leaves_when_tapped_for_mana(_state, land) || depleted_by_tap(_state, land))
        });
    }
}

/// A resolution payment sacrifices its Treasures before it taps anything
/// else, but it was planned with them still there. Tolarian Academy can then
/// make less mana, and Mox Opal can stop working. Whether that happens to a
/// payment the last try found, which must not be offered then. A Treasure
/// that adds more mana when tapped (a creature with Badgermole Cub) counts
/// too, as that mana needs room before the cost is paid. Payments that the
/// usual search finds are not checked (#1516).
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn last_try_needs_spent_treasures(
    player: PlayerId,
    state: &GameState,
    plan: &PaymentPlan,
    treasures: &[(ObjectId, ManaColor)],
) -> bool {
    if treasures.is_empty() || !last_resort::trying() {
        return false;
    }
    let mut after = state.clone();
    for &(treasure, _) in treasures {
        if crate::eternal_pauper_e6b_v1::tap_bonus(state, treasure, true) != [0; 6] {
            return true;
        }
        after.objects.get_mut(treasure).zone = crate::state::Zone::Graveyard;
        after.players[player.index()]
            .battlefield
            .retain(|&id| id != treasure);
    }
    let made = |sources: &[ManaSource], id: ObjectId, color: ManaColor| {
        let source = sources
            .iter()
            .find(|source| source.id == id && source.choices.contains(&color))?;
        Some(if plan.granted_taps.contains(&id) {
            1
        } else {
            source.yield_for(color)
        })
    };
    let before = gather_sources(player, state);
    let after = gather_sources(player, &after);
    plan.taps
        .iter()
        .any(|&(id, color)| made(&before, id, color) != made(&after, id, color))
}

/// Only the eternal catalog has a last resort.
#[cfg(not(feature = "eternal-fixtures"))]
pub(crate) fn last_try_needs_spent_treasures(
    _player: PlayerId,
    _state: &GameState,
    _plan: &PaymentPlan,
    _treasures: &[(ObjectId, ManaColor)],
) -> bool {
    false
}

/// Ordinary and restricted mana live in separate stores. A spell may use
/// more than 255 of one color across those stores, even though each ordinary
/// lane is a byte. Keep the running balance wide until the solution is known.
#[derive(Clone)]
struct FloatingPool {
    available: [u32; 6],
    eligible: Vec<(usize, ManaColor)>,
}

impl FloatingPool {
    fn ordinary(pool: [u8; 6]) -> Self {
        Self {
            available: pool.map(u32::from),
            eligible: Vec::new(),
        }
    }

    /// Limit the combined balance and report whether any color changed.
    fn cap_per_color(&mut self) -> bool {
        if self.eligible.is_empty() {
            return false;
        }
        let full = self.available;
        self.available = full.map(|amount| amount.min(u32::from(u8::MAX)));
        self.available != full
    }

    /// A narrower balance can free room for a tap trigger or use more of
    /// a land's printed yield. For each quoted cost, try both balances
    /// before using a recovered grant. Only redirect generic mana if all
    /// those payments fail. Prefer the wider balance on ties.
    fn solve_spell<T>(
        mut self,
        solve: impl Fn(&Self) -> Option<TapSolution<T>>,
    ) -> Option<TapSolution<T>> {
        let mut fallback = None;
        loop {
            if let Some(solution) = solve(&self).and_then(|s| s.defer_retry(&mut fallback)) {
                return Some(solution);
            }
            if !self.cap_per_color() {
                return fallback;
            }
        }
    }

    /// Reserve room in tap order. If generic mana runs out, the first
    /// still-overflowing tap identifies a different payer to try skipping.
    #[cfg(feature = "eternal-fixtures")]
    fn limits_after_bonuses(
        &self,
        state: &GameState,
        player: PlayerId,
        plan: &PaymentPlan,
    ) -> Option<Vec<(usize, u32)>> {
        let initial = state.players[player.index()].mana_pool;
        let mut eligible = [0u32; 6];
        for &(_, color) in &self.eligible {
            let count = &mut eligible[color.pool_index()];
            *count = count.saturating_add(1);
        }
        // Restore credits billed directly to taps by record_spending.
        // If a generic tap was needed, all floating mana is spent anyway.
        let mut surplus = plan.surplus;
        for &(id, color) in &plan.taps {
            let amount = &mut surplus[color.pool_index()];
            *amount = amount.saturating_add(plan.tap_amount(id) - 1);
        }
        let mut room = [u32::from(u8::MAX); 6];
        let mut limits = Vec::new();
        'taps: for &(id, _) in &plan.taps {
            let bonus = crate::eternal_pauper_e6b_v1::tap_bonus(
                state,
                id,
                !plan.granted_taps.contains(&id),
            );
            for (i, added) in bonus.into_iter().enumerate() {
                if added == 0 {
                    continue;
                }
                let Some(left) = room[i].checked_sub(u32::try_from(added).ok()?) else {
                    // No debit can fit this tap. Keep the earlier reservations.
                    break 'taps;
                };
                room[i] = left;
                let projected = self.available[i].checked_sub(u32::from(initial[i]))?;
                let mut limit = projected.saturating_add(left);
                // Same-color swaps stop at the initial ordinary balance.
                // To spend a tap credit too, record_spending must first
                // exhaust every eligible tag, even on a capped projection.
                if u32::from(surplus[i]) > left {
                    limit = limit.saturating_sub(eligible[i]);
                }
                limits.push((i, limit));
            }
        }
        (!limits.is_empty()).then_some(limits)
    }

    /// Each tap's direct contribution is already spent. Only its surplus was
    /// credited to the running balance. Spend eligible restricted units in
    /// their original order before narrowing the ordinary portion of the plan.
    fn record_spending(
        &self,
        remaining: [u32; 6],
        plan: &mut PaymentPlan,
        sources: &[ManaSource],
        choices: Option<&SpellSourceChoicesV1>,
    ) -> Option<()> {
        let mut spent = self.available;
        for (i, count) in spent.iter_mut().enumerate() {
            *count = count
                .checked_add(u32::from(plan.surplus[i]))?
                .checked_sub(remaining[i])?;
        }
        for &(index, color) in &self.eligible {
            let count = &mut spent[color.pool_index()];
            if *count > 0 {
                *count -= 1;
                plan.restricted_pool_used.push(index);
            }
        }
        for (index, count) in spent.into_iter().enumerate() {
            // A wide balance can spend a whole ordinary pool before a
            // later pip tap earns a credit. An exactly full pool can too,
            // but other payments come first. Keep other lanes unchanged.
            let cap = u32::from(u8::MAX);
            plan.pool_used[index] = if count <= cap {
                u8::try_from(count).ok()?
            } else if self.available[index] > cap || last_resort::trying() {
                let excess = u8::try_from(count - cap).ok()?;
                plan.charge_spent_credits(index, excess, sources, choices)?;
                u8::MAX
            } else {
                last_resort::missed();
                return None;
            };
        }
        Some(())
    }
}

#[allow(clippy::too_many_arguments)]
fn spell_floating_pool(
    state: &GameState,
    player: PlayerId,
    creature_spell: bool,
    legendary_spell: bool,
    spell_subtypes: &[u16],
    all_creature_types: bool,
    artifact_spell: bool,
    colorless_eldrazi_spell: bool,
    noncreature_spell: bool,
    #[cfg(feature = "popular-202612-fixtures")] instant_or_sorcery: bool,
) -> FloatingPool {
    let seat = &state.players[player.index()];
    let mut pool = FloatingPool::ordinary(seat.mana_pool);
    for (index, unit) in seat.restricted_mana_pool.0.iter().enumerate() {
        if authenticated_restricted_unit_v60(state, unit)
            && restriction_permits(
                state,
                unit.source,
                unit.restriction,
                creature_spell,
                legendary_spell,
                spell_subtypes,
                all_creature_types,
                artifact_spell,
                colorless_eldrazi_spell,
                noncreature_spell,
                #[cfg(feature = "popular-202612-fixtures")]
                instant_or_sorcery,
            )
        {
            let amount = &mut pool.available[unit.color.pool_index()];
            *amount = amount.saturating_add(1);
            pool.eligible.push((index, unit.color));
        }
    }
    pool
}

/// Parallel source alternatives may refer to the same physical permanent:
/// one can convoke or activate its mana ability, but cannot do both.
struct SpellSourceChoicesV1 {
    aliases: Vec<ObjectId>,
    convoke: Vec<bool>,
    require_convoke: bool,
}

/// Translate a successful solver token before convoke aliases are removed.
fn tapped_source<'a>(
    token: ObjectId,
    sources: &'a [ManaSource],
    choices: Option<&SpellSourceChoicesV1>,
) -> (&'a ManaSource, ObjectId) {
    if let Some(choices) = choices {
        let index = token.0 as usize;
        (&sources[index], choices.aliases[index])
    } else {
        let source = sources
            .iter()
            .find(|source| source.id == token)
            .expect("each tap has a planned source");
        (source, token)
    }
}

/// As with Tablet, spend the starting pool first and credit the surviving
/// suffix in tap order. Temple's second mana is already included in the
/// ordinary debit or surplus, so this only records its spending restriction.
#[cfg(feature = "eternal-fixtures")]
fn record_temple_surplus(
    state: &GameState,
    plan: &mut PaymentPlan,
    sources: &[ManaSource],
    choices: Option<&SpellSourceChoicesV1>,
    remaining: &[u32; 6],
) {
    let c = ManaColor::C.pool_index();
    let mut unspent = remaining[c].min(u32::from(plan.surplus[c]));
    for &(token, color) in plan.taps.iter().rev() {
        if unspent == 0 {
            break;
        }
        if color != ManaColor::C {
            continue;
        }
        let (source, id) = tapped_source(token, sources, choices);
        let kept = unspent.min(u32::from(source.yield_for(color).saturating_sub(1)));
        if kept != 0
            && crate::eternal_legacy_e5b_v1::eldrazi_spell_yield(state, id, true)
                == Some(source.yield_per_tap)
        {
            plan.temple_surplus.push(id);
        }
        unspent -= kept;
    }
    plan.temple_surplus.reverse();
}

/// Spend the initial eligible pool first, then extra red in tap order.
/// The surviving extras are a suffix of the successful plan's yields. This
/// also covers generic taps, which start with an empty pool. Only the last
/// can leave mana. Include other red producers when locating that suffix.
#[cfg(feature = "popular-202612-fixtures")]
fn record_tablet_yields(
    plan: &mut PaymentPlan,
    sources: &[ManaSource],
    choices: Option<&SpellSourceChoicesV1>,
    remaining: &[u32; 6],
) -> Option<()> {
    if !sources.iter().any(|source| source.tablet_double) {
        return Some(());
    }
    let red = ManaColor::R.pool_index();
    let mut unspent = remaining[red];
    let first_tablet = plan.extra_spent.len();
    for &(token, color) in plan.taps.iter().rev() {
        if color != ManaColor::R {
            continue;
        }
        let (source, id) = tapped_source(token, sources, choices);
        let kept = unspent.min(u32::from(source.yield_for(color).saturating_sub(1)));
        if source.tablet_double && source.yield_per_tap == 2 {
            if kept == 0 {
                plan.extra_spent.push((id, 1));
            } else {
                plan.surplus[red] = plan.surplus[red].checked_add(1)?;
                plan.tablet_surplus.push(id);
            }
        }
        unspent -= kept;
    }
    plan.extra_spent[first_tablet..].reverse();
    plan.tablet_surplus.reverse();
    Some(())
}

fn set_spell_source_used_v1(
    used: &mut [bool],
    index: usize,
    value: bool,
    choices: Option<&SpellSourceChoicesV1>,
) {
    if let Some(choices) = choices {
        for (other, alias) in choices.aliases.iter().enumerate() {
            if *alias == choices.aliases[index] {
                used[other] = value;
            }
        }
    } else {
        used[index] = value;
    }
}

/// Rule 119.4: a player may pay life only if their life total is at least
/// the amount paid, and paying zero life is always allowed. The naive
/// `life_paid <= life` comparison wrongly rejected every zero-life payment
/// plan once a player's life went negative mid-resolution (Chain Lightning's
/// copy payment after lethal damage, before state-based actions), which made
/// the kernel finish resolution and reach lethal SBA while XMage was still
/// waiting on the copy retarget: the dominant CP7 panel void class.
pub(crate) fn life_payment_affordable(life_paid: i32, life: i32) -> bool {
    life_paid == 0 || life_paid <= life
}

/// Rule 106.6: The Mightstone and Weakstone's mana "can't be spent to cast
/// nonartifact spells", so it pays every other cost: a ward or "unless its
/// controller pays" payment, a mana ability's cost, an upkeep, echo or other
/// resolution-time payment, and a special action's cost (foretell, plot, a
/// companion's {3}, turning a permanent face up). A tax or cost increase on
/// casting a nonartifact spell is part of that spell's total cost (601.2f),
/// so the spell planners still refuse the mana there (`restriction_permits`).
fn noncast_payment_admits_v1(unit: &RestrictedManaUnitV1) -> bool {
    unit.restriction == crate::card_def::ManaSpendRestrictionDef::PowerstoneV1
}

/// Runs `plan` for a payment that is not part of casting a spell. The
/// restricted units `noncast_payment_admits_v1` admits join a projected
/// ordinary pool for this noncast payment, and the
/// returned plan spends them before ordinary mana of the same color (the
/// convention of `FloatingPool::record_spending`), so the payment committer
/// removes exactly those units. Without such units this is `plan` itself.
pub(crate) fn plan_noncast_payment_v1(
    state: &GameState,
    player: PlayerId,
    plan: impl FnOnce(&GameState) -> Option<PaymentPlan>,
) -> Option<PaymentPlan> {
    let admitted = state.players[player.index()]
        .restricted_mana_pool
        .0
        .iter()
        .enumerate()
        .filter(|(_, unit)| noncast_payment_admits_v1(unit))
        .map(|(index, unit)| (index, unit.color))
        .collect::<Vec<_>>();
    if admitted.is_empty() {
        return plan(state);
    }
    let mut projected = state.clone();
    for &(_, color) in &admitted {
        let floating = &mut projected.players[player.index()].mana_pool[color.pool_index()];
        let Some(more) = floating.checked_add(1) else {
            // A full pool lane leaves no room to represent the units; the
            // ordinary pool alone is planned.
            return plan(state);
        };
        *floating = more;
    }
    let mut payment = plan(&projected)?;
    for (index, color) in admitted {
        let used = &mut payment.pool_used[color.pool_index()];
        if *used > 0 {
            *used -= 1;
            payment.restricted_pool_used.push(index);
        }
    }
    // The payment committer removes indices in reverse order.
    payment.restricted_pool_used.sort_unstable();
    Some(payment)
}

/// Gathers `player`'s floating pool and untapped mana sources from `state`
/// and calls `solve`, for a payment that is not part of casting a spell
/// (ward, "unless its controller pays", plot, a resolution-time payment):
/// `can_pay_excluding_sources` with nothing reserved.
pub fn can_pay(
    cost: &Cost,
    x_value: u8,
    player: PlayerId,
    state: &GameState,
) -> Option<PaymentPlan> {
    can_pay_excluding_sources(cost, x_value, player, state, &[])
}

/// `can_pay` for the total cost of a spell. While `creature_spell` holds,
/// mana restricted to creature spells (`CardDef::restricted_mana_abilities`,
/// Rockface Village) joins its source's choices. That mana is never floated,
/// so it can only ever be spent inside the payment it was produced for.
pub fn can_pay_spell(
    cost: &Cost,
    x_value: u8,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
) -> Option<PaymentPlan> {
    let sources = gather_sources_for_spell(player, state, creature_spell);
    let generic = cost.generic_for_x(x_value);
    TapPayment::SpellOrActivation.plan(|pass| {
        let pool = spell_floating_pool(
            state,
            player,
            creature_spell,
            false,
            &[],
            false,
            false,
            false,
            false,
            #[cfg(feature = "popular-202612-fixtures")]
            false,
        );
        pool.solve_spell(|balance| {
            solve_unaliased(cost.pips, generic, balance, &sources, state, player, pass)
        })
    })
}

/// Owned-pip counterpart to `can_pay` for serialized resolution-time costs.
/// Card definitions keep `Cost` pips static, while a suspended effect owns
/// its color vector and therefore borrows it only for this solver call.
pub fn can_pay_owned(
    pips: &[Pip],
    generic: u8,
    player: PlayerId,
    state: &GameState,
) -> Option<PaymentPlan> {
    let sources = gather_sources(player, state);
    can_pay_owned_from_sources(pips, generic, player, state, &sources, false)
}

/// The resolution bridge may append explicitly activated one-shot sources.
/// A plan containing them must never be handed directly to the tap-only payer.
/// `nonartifact_cast` holds when the payment is the mana cost of casting a
/// nonartifact spell from a resolving effect (a miracle cost); otherwise the
/// payment is not part of casting a spell (`plan_noncast_payment_v1`).
pub(crate) fn can_pay_owned_from_sources(
    pips: &[Pip],
    generic: u8,
    player: PlayerId,
    state: &GameState,
    sources: &[ManaSource],
    nonartifact_cast: bool,
) -> Option<PaymentPlan> {
    // Keep both resolution passes on the same planner. A retry on the first
    // pass could replace an existing payment that uses a Treasure on the next,
    // so the caller holds back the last resort until both have failed.
    let quote = |state: &GameState| {
        plan_owned_from_sources_v1(
            pips,
            u32::from(generic),
            player,
            state,
            sources,
            TapPayment::Other,
        )
    };
    if nonartifact_cast {
        return quote(state);
    }
    plan_noncast_payment_v1(state, player, quote)
}

fn plan_owned_from_sources_v1(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    sources: &[ManaSource],
    payment: TapPayment,
) -> Option<PaymentPlan> {
    let mut pool = spell_floating_pool(
        state,
        player,
        false,
        false,
        &[],
        false,
        false,
        false,
        false,
        #[cfg(feature = "popular-202612-fixtures")]
        false,
    );
    // Resolution payments keep the existing byte-sized projection, even
    // when unrestricted tagged mana is available alongside ordinary mana.
    pool.cap_per_color();
    solve_in_state(pips, generic, &pool, sources, state, player, payment)
}

/// Like `can_pay`, but checks/solves 2+ costs *together* against the same
/// pool of mana sources -- Goblin Bushwhacker's base cost + its optional
/// Kicker cost, paid as one combined announcement (601.2b/f), never as two
/// independent affordability checks that could double-count a source. All
/// `pips` are concatenated (order doesn't matter to the solver) and
/// `generic`/`x_count` are summed.
pub fn can_pay_combined(
    costs: &[&Cost],
    x_value: u8,
    player: PlayerId,
    state: &GameState,
) -> Option<PaymentPlan> {
    can_pay_combined_spell(costs, x_value, player, state, false)
}

/// `can_pay_combined` for a spell's total cost; see `can_pay_spell`.
pub fn can_pay_combined_spell(
    costs: &[&Cost],
    x_value: u8,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
) -> Option<PaymentPlan> {
    can_pay_combined_spell_with_generic_modifiers_v1(
        costs,
        x_value,
        player,
        state,
        creature_spell,
        0,
        0,
    )
}

/// Determine a spell's complete mana payment after total-cost increases and
/// reductions (CR 601.2f). Callers supply every selected base/additional mana
/// cost together. X contributes before the final generic floor, while colored,
/// hybrid and Phyrexian pips retain their ordinary payment requirements.
/// This does not apply spell modifiers to activation or resolution payments.
pub(crate) fn can_pay_combined_spell_with_generic_modifiers_v1(
    costs: &[&Cost],
    x_value: u8,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    generic_increase: u32,
    generic_reduction: u32,
) -> Option<PaymentPlan> {
    let combined_pips: Vec<Pip> = costs.iter().flat_map(|c| c.pips.iter().copied()).collect();
    let generic: u32 = costs.iter().map(|c| c.generic as u32).sum();
    let x_count: u32 = costs.iter().map(|c| c.x_count as u32).sum();
    plan_spell_mana_total_v1(
        &combined_pips,
        (generic + x_count * u32::from(x_value))
            .saturating_add(generic_increase)
            .saturating_sub(generic_reduction),
        player,
        state,
        creature_spell,
        &[],
        0,
    )
}

/// Solve an already determined spell mana total. Alternate mana payments
/// remove requirements before this call; reserved tap-cost objects cannot
/// also produce mana, and all additional life costs share one life budget.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_spell_mana_total_v1(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    excluded: &[ObjectId],
    additional_life: u32,
) -> Option<PaymentPlan> {
    plan_spell_mana_total_with_restrictions_v1(
        pips,
        generic,
        player,
        state,
        creature_spell,
        excluded,
        additional_life,
        false,
        &[],
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_spell_mana_total_with_restrictions_v1(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    excluded: &[ObjectId],
    additional_life: u32,
    legendary_spell: bool,
    spell_subtypes: &[u16],
) -> Option<PaymentPlan> {
    plan_spell_mana_total_with_restrictions_v1_typed_v60(
        pips,
        generic,
        player,
        state,
        creature_spell,
        excluded,
        additional_life,
        legendary_spell,
        spell_subtypes,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_spell_mana_total_with_restrictions_v1_typed_v60(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    excluded: &[ObjectId],
    additional_life: u32,
    legendary_spell: bool,
    spell_subtypes: &[u16],
    all_creature_types: bool,
) -> Option<PaymentPlan> {
    plan_spell_mana_total_with_restrictions_with_grant_v72(
        pips,
        generic,
        player,
        state,
        creature_spell,
        excluded,
        additional_life,
        legendary_spell,
        spell_subtypes,
        all_creature_types,
        None,
        false,
        false,
        false,
        #[cfg(feature = "popular-202612-fixtures")]
        false,
    )
    .map(|solution| solution.plan)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_spell_mana_total_with_restrictions_with_grant_v72(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    excluded: &[ObjectId],
    additional_life: u32,
    legendary_spell: bool,
    spell_subtypes: &[u16],
    all_creature_types: bool,
    grant: Option<&crate::engine::tinybones_v72::ManaGrantV72>,
    any_type_mana: bool,
    artifact_spell: bool,
    colorless_eldrazi_spell: bool,
    #[cfg(feature = "popular-202612-fixtures")] instant_or_sorcery: bool,
) -> Option<TapSolution<()>> {
    let life = i64::from(state.players[player.index()].life);
    if additional_life != 0 && i64::from(additional_life) > life {
        return None;
    }
    let mana_life_budget = (life - i64::from(additional_life)).max(0);
    let (mut sources, caverns) = gather_sources_for_spell_restrictions_v1(
        player,
        state,
        creature_spell,
        legendary_spell,
        spell_subtypes,
        all_creature_types,
        artifact_spell,
        colorless_eldrazi_spell,
        #[cfg(feature = "popular-202612-fixtures")]
        instant_or_sorcery,
    );
    sources.retain(|source| !excluded.contains(&source.id));
    let pool = spell_floating_pool(
        state,
        player,
        creature_spell,
        legendary_spell,
        spell_subtypes,
        all_creature_types,
        artifact_spell,
        colorless_eldrazi_spell,
        !creature_spell,
        #[cfg(feature = "popular-202612-fixtures")]
        instant_or_sorcery,
    );

    let TapSolution { plan, rank, .. } = solve_spell_sources(
        state,
        player,
        pips,
        generic,
        &sources,
        None,
        pool,
        mana_life_budget,
        colorless_eldrazi_spell,
        PipManaPolicyV72::for_spell(state, grant, any_type_mana),
        &caverns,
    )?;
    let total_life = i64::from(plan.life_paid) + i64::from(additional_life);
    (total_life == 0 || total_life <= life).then_some(TapSolution {
        plan,
        extra: (),
        rank,
    })
}

/// Solve a determined spell total with Convoke and ordinary mana together.
/// Planning does not tap creatures or produce mana. The returned tap lists
/// distinguish Convoke payment from mana-ability activation.
/// The existing Alternative-cast interface requires at least one convoker.
/// The cast path calls `plan_spell_mana_total_with_convoke_subtypes_with_grant_v72`
/// directly.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[allow(clippy::too_many_arguments)]
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn plan_spell_mana_total_with_convoke_v1(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    excluded: &[ObjectId],
    additional_life: u32,
) -> Option<(PaymentPlan, Vec<ObjectId>)> {
    plan_spell_mana_total_with_convoke_subtypes_v1(
        pips,
        generic,
        player,
        state,
        creature_spell,
        excluded,
        additional_life,
        false,
        &[],
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn plan_spell_mana_total_with_convoke_subtypes_v1(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    excluded: &[ObjectId],
    additional_life: u32,
    legendary_spell: bool,
    spell_subtypes: &[u16],
) -> Option<(PaymentPlan, Vec<ObjectId>)> {
    plan_spell_mana_total_with_convoke_subtypes_v1_typed_v60(
        pips,
        generic,
        player,
        state,
        creature_spell,
        excluded,
        additional_life,
        legendary_spell,
        spell_subtypes,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn plan_spell_mana_total_with_convoke_subtypes_v1_typed_v60(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    excluded: &[ObjectId],
    additional_life: u32,
    legendary_spell: bool,
    spell_subtypes: &[u16],
    all_creature_types: bool,
) -> Option<(PaymentPlan, Vec<ObjectId>)> {
    plan_spell_mana_total_with_convoke_subtypes_with_grant_v72(
        pips,
        generic,
        player,
        state,
        creature_spell,
        excluded,
        additional_life,
        legendary_spell,
        spell_subtypes,
        all_creature_types,
        None,
        false,
        false,
        false,
        false,
        true,
        #[cfg(feature = "popular-202612-fixtures")]
        false,
    )
}

/// Convoke's planner, or with `improvise` improvise's: untapped artifacts
/// instead of creatures, each paying only one generic mana.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_spell_mana_total_with_convoke_subtypes_with_grant_v72(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    excluded: &[ObjectId],
    additional_life: u32,
    legendary_spell: bool,
    spell_subtypes: &[u16],
    all_creature_types: bool,
    grant: Option<&crate::engine::tinybones_v72::ManaGrantV72>,
    any_type_mana: bool,
    artifact_spell: bool,
    colorless_eldrazi_spell: bool,
    improvise: bool,
    require_convoke: bool,
    #[cfg(feature = "popular-202612-fixtures")] instant_or_sorcery: bool,
) -> Option<(PaymentPlan, Vec<ObjectId>)> {
    let tapper_type = if improvise {
        crate::card_def::CardType::Artifact
    } else {
        crate::card_def::CardType::Creature
    };
    let life = i64::from(state.players[player.index()].life);
    if additional_life != 0 && i64::from(additional_life) > life {
        return None;
    }
    let mut creatures = state.players[player.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|id| {
            let object = state.objects.get(*id);
            object.controller == player
                && object.zone == crate::state::Zone::Battlefield
                && !object.tapped
                && !excluded.contains(id)
                && crate::engine::object_has_type(state, *id, tapper_type)
        })
        .collect::<Vec<_>>();
    creatures.sort_by_key(|id| !state.objects.get(*id).summoning_sick);
    let mut sources = Vec::new();
    let mut source_choices = SpellSourceChoicesV1 {
        aliases: Vec::new(),
        convoke: Vec::new(),
        require_convoke,
    };
    for creature in creatures {
        // An improvising artifact pays only generic mana.
        let colors = if improvise {
            0
        } else {
            crate::engine::object_color_mask(state, creature)
        };
        // Colorless is not a creature color. A colorless creature can pay
        // generic via Convoke, but cannot pay a {C} pip.
        let choices = [
            ManaColor::W,
            ManaColor::U,
            ManaColor::B,
            ManaColor::R,
            ManaColor::G,
        ]
        .into_iter()
        .filter(|color| colors & crate::card_def::mana_color_mask(*color) != 0)
        .collect();
        sources.push(ManaSource {
            id: ObjectId(u32::try_from(sources.len()).ok()?),
            choices,
            yield_per_tap: 1,
            #[cfg(feature = "eternal-fixtures")]
            granted_colors: 0,
            #[cfg(feature = "popular-202612-fixtures")]
            tablet_double: false,
        });
        source_choices.aliases.push(creature);
        source_choices.convoke.push(true);
    }
    let (mana_sources, caverns) = gather_sources_for_spell_restrictions_v1(
        player,
        state,
        creature_spell,
        legendary_spell,
        spell_subtypes,
        all_creature_types,
        artifact_spell,
        colorless_eldrazi_spell,
        #[cfg(feature = "popular-202612-fixtures")]
        instant_or_sorcery,
    );
    for mut source in mana_sources {
        if excluded.contains(&source.id) {
            continue;
        }
        source_choices.aliases.push(source.id);
        source_choices.convoke.push(false);
        // These local indices are planner tokens only. Restore physical IDs
        // before returning a PaymentPlan to the engine.
        source.id = ObjectId(u32::try_from(sources.len()).ok()?);
        sources.push(source);
    }
    let floating = spell_floating_pool(
        state,
        player,
        creature_spell,
        legendary_spell,
        spell_subtypes,
        all_creature_types,
        artifact_spell,
        colorless_eldrazi_spell,
        !creature_spell,
        #[cfg(feature = "popular-202612-fixtures")]
        instant_or_sorcery,
    );
    solve_spell_sources(
        state,
        player,
        pips,
        generic,
        &sources,
        Some(&source_choices),
        floating,
        (life - i64::from(additional_life)).max(0),
        colorless_eldrazi_spell,
        PipManaPolicyV72::for_spell(state, grant, any_type_mana),
        &caverns,
    )
    .map(|solution| (solution.plan, solution.extra))
}

#[allow(clippy::too_many_arguments)]
fn solve_spell_sources(
    state: &GameState,
    player: PlayerId,
    pips: &[Pip],
    generic: u32,
    sources: &[ManaSource],
    choices: Option<&SpellSourceChoicesV1>,
    floating: FloatingPool,
    life_budget: i64,
    _colorless_eldrazi_spell: bool,
    policy: PipManaPolicyV72,
    caverns: &[ObjectId],
) -> Option<TapSolution<Vec<ObjectId>>> {
    let solve = |sources: &[ManaSource], floating: &FloatingPool, cost: GenericCost<'_>| {
        let mut plan = PaymentPlan::default();
        let mut pool = floating.available;
        let mut used = vec![false; sources.len()];
        if !solve_pips_with_mana_policy_v72(
            pips,
            0,
            sources,
            &mut used,
            &mut pool,
            &mut plan,
            life_budget,
            Some(cost),
            choices,
            policy,
            caverns,
        ) {
            return None;
        }
        #[cfg(feature = "popular-202612-fixtures")]
        record_tablet_yields(&mut plan, sources, choices, &pool)?;
        #[cfg(feature = "eternal-fixtures")]
        if _colorless_eldrazi_spell {
            record_temple_surplus(state, &mut plan, sources, choices, &pool);
        }
        floating.record_spending(pool, &mut plan, sources, choices)?;
        let mut convoked = Vec::new();
        if let Some(choices) = choices {
            plan.taps.retain_mut(|(id, _)| {
                let index = id.0 as usize;
                *id = choices.aliases[index];
                if choices.convoke[index] {
                    convoked.push(*id);
                    false
                } else {
                    true
                }
            });
        }
        Some((plan, convoked))
    };
    or_last_resort(
        || {
            floating.clone().solve_spell(|balance| {
                // Restart from all sources, including any that overflowed solely
                // because the first payment left a different color unspent.
                solve_with_tap_bonuses(
                    state,
                    player,
                    sources,
                    choices,
                    Some(balance),
                    generic,
                    |sources, cost| solve(sources, balance, cost),
                )
                .map(|mut solution| {
                    tap_leaving_lands_last(state, &mut solution.plan);
                    solution
                })
            })
        },
        Option::is_some,
    )
}

/// Compare retries only while choosing a payment. The actual ability used
/// by each source is recorded separately in the plan. A first-pass grant
/// is normal. A generic retry, including a different payer found only
/// on the alternate pass, ranks last even if its final debit fits as is.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum TapRank {
    Normal,
    #[cfg(feature = "eternal-fixtures")]
    RecoveredGrant,
    #[cfg(feature = "eternal-fixtures")]
    GenericRetry,
}

pub(crate) struct TapSolution<T> {
    pub(crate) plan: PaymentPlan,
    extra: T,
    rank: TapRank,
}

impl<T> TapSolution<T> {
    /// Keep the first plan in each rank across balances and Convoke assignments.
    pub(crate) fn defer_retry(self, fallback: &mut Option<Self>) -> Option<Self> {
        if self.rank == TapRank::Normal {
            return Some(self);
        }
        if fallback.as_ref().is_none_or(|saved| self.rank < saved.rank) {
            *fallback = Some(self);
        }
        None
    }
}

/// All state-backed payment routes must account for triggered mana before
/// committing a tap. Retry without a source only if the final pool cannot fit.
fn solve_with_tap_bonuses<T: PartialEq>(
    _state: &GameState,
    _player: PlayerId,
    sources: &[ManaSource],
    _choices: Option<&SpellSourceChoicesV1>,
    _redirect_pool: Option<&FloatingPool>,
    generic: u32,
    solve: impl Fn(&[ManaSource], GenericCost<'_>) -> Option<(PaymentPlan, T)>,
) -> Option<TapSolution<T>> {
    let cost = GenericCost::new(generic);
    #[cfg(not(feature = "eternal-fixtures"))]
    {
        solve(sources, cost).map(|(plan, extra)| TapSolution {
            plan,
            extra,
            rank: TapRank::Normal,
        })
    }
    #[cfg(feature = "eternal-fixtures")]
    {
        // Rebuild the receipts from the running balance. The only choice
        // this retry can change is which floating mana pays generic.
        let redirect = |sources: &[ManaSource], plan: &PaymentPlan, payment: &T| {
            let limits = _redirect_pool?.limits_after_bonuses(_state, _player, plan)?;
            let cost = GenericCost {
                limits: Some(&limits),
                ..GenericCost::new(generic)
            };
            let (mut retry, extra) = solve(sources, cost)?;
            if retry.taps != plan.taps || retry.life_paid != plan.life_paid || &extra != payment {
                return None;
            }
            retry.granted_taps.clone_from(&plan.granted_taps);
            Some(TapSolution {
                plan: retry,
                extra,
                rank: TapRank::GenericRetry,
            })
        };
        let source_for = |sources: &[ManaSource], id: ObjectId| {
            sources.iter().enumerate().position(|(i, source)| {
                !source.choices.is_empty()
                    && _choices.map_or(source.id == id, |aliases| {
                        !aliases.convoke[i] && aliases.aliases[i] == id
                    })
            })
        };
        // The solver has restored physical ids and removed Convoke taps.
        let record_grants = |sources: &[ManaSource], plan: &mut PaymentPlan| {
            for (i, source) in sources.iter().enumerate() {
                if source.granted_colors == 0 {
                    continue;
                }
                let id = _choices.map_or(source.id, |aliases| aliases.aliases[i]);
                if plan.taps.iter().any(|&(tapped, color)| {
                    tapped == id && source.granted_colors & (1 << color.pool_index()) != 0
                }) {
                    plan.granted_taps.push(id);
                }
            }
        };
        let overflow = |sources: &[ManaSource], plan: &mut PaymentPlan| {
            let max_yield = sources
                .iter()
                .fold(1u8, |most, s| most.max(s.yield_per_tap));
            overflowing_tap(_state, _player, plan, max_yield, |id, color| {
                source_for(sources, id).map_or(1, |index| sources[index].yield_for(color))
            })
        };
        let mut redirected = None;
        let mut overflowed = false;
        let mut different_overflow = false;
        // Preserve the original payer and grant search, including its first
        // successful redirect. Only if all fail, replay once skipping the
        // payer that still overflowed after reserving the generic debits.
        for alternate in [false, true] {
            if alternate && (redirected.is_some() || !different_overflow) {
                break;
            }
            let mut sources = std::borrow::Cow::Borrowed(sources);
            let mut deferred_grants = Vec::<(usize, ManaSource)>::new();
            let mut rank = TapRank::Normal;
            loop {
                while let Some((mut plan, payment)) = solve(&sources, cost) {
                    record_grants(&sources, &mut plan);
                    let Some(mut full) = overflow(&sources, &mut plan) else {
                        return Some(TapSolution {
                            plan,
                            extra: payment,
                            rank: if alternate {
                                TapRank::GenericRetry
                            } else {
                                rank
                            },
                        });
                    };
                    overflowed = true;
                    last_resort::missed();
                    if generic != 0 && redirected.is_none() {
                        if let Some(mut retry) = redirect(&sources, &plan, &payment) {
                            match overflow(&sources, &mut retry.plan) {
                                None if alternate => return Some(retry),
                                None => redirected = Some(retry),
                                Some(other) if alternate => full = other,
                                Some(other) => different_overflow |= other != full,
                            }
                        }
                    }
                    // At most two removals per source per pass. A grant-only
                    // retry has yield one and cannot be deferred again.
                    let index = source_for(&sources, full)?;
                    let source = &mut sources.to_mut()[index];
                    if !plan.granted_taps.contains(&full) {
                        if let Some(grant) = source.grants_after_overflow(_state, full) {
                            deferred_grants.push((index, grant));
                        }
                    }
                    source.choices.clear();
                }
                // Try grants only after the remaining payers fail. Restore
                // the same slots so Convoke and Improvise aliases stay valid.
                if deferred_grants.is_empty() {
                    break;
                }
                for (index, grant) in deferred_grants.drain(..) {
                    sources.to_mut()[index] = grant;
                }
                rank = TapRank::RecoveredGrant;
            }
        }
        if redirected.is_some() || !overflowed || _redirect_pool.is_none() || !last_resort::trying()
        {
            return redirected;
        }
        skip_payers(_state, sources, _choices, |sources| {
            let (mut plan, extra) = solve(sources, cost)?;
            record_grants(sources, &mut plan);
            let Some(mut full) = overflow(sources, &mut plan) else {
                return Some(Ok(TapSolution {
                    plan,
                    extra,
                    rank: TapRank::GenericRetry,
                }));
            };
            if generic != 0 {
                if let Some(mut retry) = redirect(sources, &plan, &extra) {
                    match overflow(sources, &mut retry.plan) {
                        None => return Some(Ok(retry)),
                        Some(other) => full = other,
                    }
                }
            }
            Some(Err((plan, full)))
        })
    }
}

/// As a last resort, an earlier payer may be the one to skip: a land with
/// two triggers can leave no room for the next land, while two lands with
/// one trigger each fit. For each payment that does not fit, try again
/// without one of the payers that added extra mana, up to the first tap
/// that does not fit, earliest payer first. This does not find every
/// payment: skipping a payer that adds nothing extra can also make room,
/// because the next land then spends more of its own mana (#1518). `quote`
/// returns a payment that fits, or one that does not and its first tap
/// without room.
#[cfg(feature = "eternal-fixtures")]
fn skip_payers<T>(
    state: &GameState,
    sources: &[ManaSource],
    choices: Option<&SpellSourceChoicesV1>,
    quote: impl Fn(&[ManaSource]) -> Option<Result<TapSolution<T>, (PaymentPlan, ObjectId)>>,
) -> Option<TapSolution<T>> {
    struct Payer {
        id: ObjectId,
        card_def: u16,
        /// It can also pay by convoking or improvising.
        twin: bool,
        /// Its one-mana ability if the larger one leaves no room.
        grant: Option<ManaSource>,
        /// What its triggers add to a granted tap and to a printed one.
        bonus: [[usize; 6]; 2],
        /// The first payer that is the same in every respect above.
        group: usize,
    }
    let same_grant = |a: &Option<ManaSource>, b: &Option<ManaSource>| match (a, b) {
        (Some(a), Some(b)) => a.same_payment_options(b),
        (None, None) => true,
        _ => false,
    };
    let mut payers = Vec::<Option<Payer>>::with_capacity(sources.len());
    for (i, source) in sources.iter().enumerate() {
        if source.choices.is_empty() || choices.is_some_and(|choices| choices.convoke[i]) {
            payers.push(None);
            continue;
        }
        let id = choices.map_or(source.id, |choices| choices.aliases[i]);
        let mut payer = Payer {
            id,
            card_def: state.objects.get(id).card_def,
            twin: choices.is_some_and(|choices| {
                choices.aliases.iter().filter(|&&alias| alias == id).count() > 1
            }),
            grant: source.grants_after_overflow(state, id),
            bonus: [false, true]
                .map(|printed| crate::eternal_pauper_e6b_v1::tap_bonus(state, id, printed)),
            group: i,
        };
        let same = payers
            .iter()
            .zip(sources)
            .position(|(other, other_source)| {
                other.as_ref().is_some_and(|other| {
                    !payer.twin
                        && !other.twin
                        && payer.card_def == other.card_def
                        && payer.bonus == other.bonus
                        && source.same_payment_options(other_source)
                        && same_grant(&payer.grant, &other.grant)
                })
            });
        payer.group = same.unwrap_or(i);
        payers.push(Some(payer));
    }

    // How many payers of each group may use their full ability, and how
    // many of the others may use their one-mana grant. Lowering a number
    // skips many equal payers at once.
    let mut pending = vec![vec![[usize::MAX; 2]; sources.len()]];
    let mut tried = Vec::new();
    while let Some(limits) = pending.pop() {
        if tried.contains(&limits) {
            continue;
        }
        if !last_resort::take_payer_set() {
            return None;
        }
        let mut left = limits.clone();
        let mut allowed = sources.to_vec();
        let mut use_grant = vec![0; sources.len()];
        for (i, payer) in payers.iter().enumerate() {
            let Some(payer) = payer else {
                continue;
            };
            let [full, granted] = &mut left[payer.group];
            if *full > 0 {
                *full -= 1;
                continue;
            }
            use_grant[i] = 1;
            match &payer.grant {
                Some(grant) if *granted > 0 => {
                    *granted -= 1;
                    allowed[i] = grant.clone();
                }
                _ => allowed[i].choices.clear(),
            }
        }
        let missed = match quote(&allowed) {
            Some(Ok(solution)) => return Some(solution),
            Some(Err(missed)) => Some(missed),
            None => None,
        };
        if let Some((plan, full)) = missed {
            let mut used = Vec::<([usize; 2], usize)>::new();
            for &(id, color) in &plan.taps {
                let i = payers
                    .iter()
                    .position(|payer| payer.as_ref().is_some_and(|payer| payer.id == id))?;
                let payer = payers[i].as_ref()?;
                let printed = !plan.granted_taps.contains(&id);
                if payer.bonus[usize::from(printed)] != [0; 6] || allowed[i].yield_for(color) > 1 {
                    let key = [payer.group, use_grant[i]];
                    match used.iter_mut().find(|(other, _)| *other == key) {
                        Some((_, count)) => *count += 1,
                        None => used.push((key, 1)),
                    }
                }
                if id == full {
                    break;
                }
            }
            // The last one added is tried first.
            for ([group, grant], count) in used.into_iter().rev() {
                let mut fewer = limits.clone();
                fewer[group][grant] = count - 1;
                pending.push(fewer);
            }
        }
        tried.push(limits);
    }
    None
}

/// Triggered mana is added at the tap, outside the solver's ordinary
/// yields. Reject a source whose bonus would exceed the final pool, or
/// use the wide committer if spending the quoted debit first is enough.
#[cfg(feature = "eternal-fixtures")]
fn overflowing_tap(
    state: &GameState,
    player: PlayerId,
    plan: &mut PaymentPlan,
    max_yield: u8,
    yield_for: impl Fn(ObjectId, ManaColor) -> u8,
) -> Option<ObjectId> {
    let initial = state.players[player.index()].mana_pool;
    let cap = usize::from(u8::MAX);
    // Each battlefield permanent can add at most one bonus unit per tap.
    // Avoid rescanning sources for ordinary, small payments.
    let permanents = state
        .players
        .iter()
        .map(|p| p.battlefield.len())
        .sum::<usize>();
    let upper = plan
        .taps
        .len()
        .saturating_mul(permanents.saturating_add(usize::from(max_yield)));
    if plan.taps.is_empty()
        || (0..6).all(|i| {
            (usize::from(initial[i]) + usize::from(plan.surplus[i])).saturating_add(upper) <= cap
        })
    {
        return None;
    }
    let mut credited = initial.map(usize::from);
    for (amount, &extra) in credited.iter_mut().zip(&plan.surplus) {
        *amount += usize::from(extra);
    }
    let mut peak = credited;
    for &(id, color) in &plan.taps {
        peak[color.pool_index()] += usize::from(plan.tap_amount(id));
    }
    for &(id, color) in &plan.taps {
        for (index, extra) in
            crate::eternal_pauper_e6b_v1::tap_bonus(state, id, !plan.granted_taps.contains(&id))
                .into_iter()
                .enumerate()
        {
            // A tap spent in full contributed nothing to ordinary surplus.
            if extra == 0
                && (index != color.pool_index()
                    || credited[index] <= cap
                    || yield_for(id, color) <= plan.tap_amount(id))
            {
                continue;
            }
            credited[index] += extra;
            // Restricted mana normally goes first, but spending it leaves
            // the ordinary pool full. Swap only the required same-color
            // debits, keeping the earliest eligible restricted units spent.
            while credited[index] > cap + usize::from(plan.pool_used[index]) {
                if plan.pool_used[index] >= initial[index] {
                    return Some(id);
                }
                let restricted = &state.players[player.index()].restricted_mana_pool.0;
                let Some(position) = plan
                    .restricted_pool_used
                    .iter()
                    .rposition(|&unit| restricted[unit].color.pool_index() == index)
                else {
                    return Some(id);
                };
                plan.restricted_pool_used.remove(position);
                plan.pool_used[index] += 1;
            }
            peak[index] += extra;
            plan.tap_bonus_needs_wide_commit |= peak[index] > cap;
        }
    }
    None
}

/// Delve (702.65a): "For each generic mana in this spell's total cost, you
/// may exile a card from your graveyard rather than pay that mana." Delve
/// is not an alternative or additional cost -- it applies to `cost`'s total
/// generic amount exactly as `can_pay` would see it (after any
/// `CardDef::generic_cost_reduction` the caller already folded in), and
/// exiling is simply another way to pay, atomic with the rest of the mana
/// payment (matching XMage's `DelveAbility`/`AlternateManaPaymentAbility`,
/// not `CostComponent::ExileOtherCardsFromOwnGraveyard`'s separate-component
/// shape used by Escape).
///
/// Mana payment plans are already an opaque, engine-chosen detail with no
/// dedicated RL decision (`can_pay`/`solve` pick one deterministic plan, not
/// a menu the policy selects from) -- delve counts are chosen the same way,
/// deterministically, rather than opening a new decision/action kind:
///
/// Enumerates `k` (cards exiled) from `0` to `min(graveyard size, printed
/// generic)` in ascending order and returns the first plan whose remaining
/// cost -- every colored/hybrid/phyrexian pip untouched, generic reduced by
/// `k` -- is payable from ordinary mana sources. This prefers paying with
/// mana over the graveyard (a `k=0` plan wins whenever the printed cost is
/// already affordable outright) and only increases `k` when a smaller one
/// can't be paid, so a spell is offered as castable via the *smallest*
/// delve count that makes it affordable -- never a larger, unnecessary one.
///
/// The `k` cards actually exiled are always the *oldest* `k` entries of the
/// caster's graveyard (index `0..k`, i.e. `PlayerState::graveyard`'s
/// existing push-order/insertion order -- the first card that entered the
/// graveyard is exiled first). This fixed, card-name-free order keeps the
/// plan space to exactly one candidate per `k` instead of `C(graveyard, k)`,
/// and matches the minimum-exile, oldest-first policy of the live spell
/// quote, which also accounts for reserved cards and cost modifiers.
pub fn delve_payment_plan(
    cost: &Cost,
    x_value: u8,
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
) -> Option<(PaymentPlan, Vec<ObjectId>)> {
    let graveyard = &state.players[player.index()].graveyard;
    let max_k = graveyard.len().min(usize::from(cost.generic));
    or_last_resort(
        || {
            (0..=max_k).find_map(|k| {
                let reduced = Cost {
                    pips: cost.pips,
                    generic: cost.generic - k as u8,
                    x_count: cost.x_count,
                };
                can_pay_spell(&reduced, x_value, player, state, creature_spell)
                    .map(|plan| (plan, graveyard[..k].to_vec()))
            })
        },
        Option::is_some,
    )
}

/// The planner and the printed tap program share the pool's byte limit.
pub(crate) fn conditional_tap_yield(
    value: crate::card_def::DynamicValueDef,
    controller: PlayerId,
    state: &GameState,
) -> u8 {
    crate::engine::evaluate_dynamic_value(state, value, controller).clamp(0, i32::from(u8::MAX))
        as u8
}

pub fn gather_sources(player: PlayerId, state: &GameState) -> Vec<ManaSource> {
    gather_sources_for_spell(player, state, false)
}

/// `gather_sources`, adding creature-spell-only mana when `creature_spell`.
pub fn gather_sources_for_spell(
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
) -> Vec<ManaSource> {
    gather_sources_for_spell_restrictions_v1(
        player,
        state,
        creature_spell,
        false,
        &[],
        false,
        false,
        false,
        #[cfg(feature = "popular-202612-fixtures")]
        false,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
fn restriction_permits(
    state: &GameState,
    source: crate::state::ObjectLinkV4,
    restriction: crate::card_def::ManaSpendRestrictionDef,
    creature_spell: bool,
    legendary_spell: bool,
    spell_subtypes: &[u16],
    all_creature_types: bool,
    artifact_spell: bool,
    colorless_eldrazi_spell: bool,
    noncreature_spell: bool,
    #[cfg(feature = "popular-202612-fixtures")] instant_or_sorcery: bool,
) -> bool {
    match restriction {
        crate::card_def::ManaSpendRestrictionDef::Unrestricted => true,
        crate::card_def::ManaSpendRestrictionDef::CreatureSpell
        | crate::card_def::ManaSpendRestrictionDef::CreatureSpellOrCreatureAbility => {
            creature_spell
        }
        crate::card_def::ManaSpendRestrictionDef::LegendarySpell => legendary_spell,
        crate::card_def::ManaSpendRestrictionDef::SpellWithSubtype(subtype) => {
            subtype.is_in_subtype_ids(spell_subtypes)
        }
        crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(Some(chosen)) => {
            creature_spell
                && (all_creature_types
                    || spell_subtypes.iter().any(|id| {
                        crate::card_def::Subtype::from_stable_id(*id)
                            .and_then(crate::creature_types_v60::canonical_native_type)
                            == Some(chosen)
                    }))
        }
        crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(None) => false,
        crate::card_def::ManaSpendRestrictionDef::CreatureSpellOfChosenTypeV1 => {
            creature_spell
                && crate::eternal_cards_v1::e3::cavern_type_at_entry(state, source)
                    .is_some_and(|ty| ty.is_in_subtype_ids(spell_subtypes))
        }
        crate::card_def::ManaSpendRestrictionDef::ArtifactSpellV1 => artifact_spell,
        crate::card_def::ManaSpendRestrictionDef::ColorlessEldraziSpellV1 => {
            colorless_eldrazi_spell
        }
        // Chandra, Chill of Compliance's mana pays only noncreature spells.
        crate::card_def::ManaSpendRestrictionDef::NoncreatureSpellV1 => noncreature_spell,
        // The Mightstone and Weakstone's mana pays an artifact spell here;
        // every payment that is not part of casting a spell takes it through
        // `plan_noncast_payment_v1` or `plan_activation_mana_v1`.
        crate::card_def::ManaSpendRestrictionDef::PowerstoneV1 => artifact_spell,
        #[cfg(feature = "popular-202612-fixtures")]
        crate::card_def::ManaSpendRestrictionDef::InstantOrSorcerySpellV1 => instant_or_sorcery,
    }
}

/// Also return the physical Caverns whose restricted mana can pay this
/// spell. Keep that information local to planning, including Convoke aliases.
#[allow(clippy::too_many_arguments)]
fn gather_sources_for_spell_restrictions_v1(
    player: PlayerId,
    state: &GameState,
    creature_spell: bool,
    legendary_spell: bool,
    spell_subtypes: &[u16],
    all_creature_types: bool,
    artifact_spell: bool,
    colorless_eldrazi_spell: bool,
    #[cfg(feature = "popular-202612-fixtures")] instant_or_sorcery: bool,
) -> (Vec<ManaSource>, Vec<ObjectId>) {
    let mut sources = Vec::new();
    let mut caverns = Vec::new();
    #[cfg(feature = "eternal-fixtures")]
    let gloom = crate::eternal_premodern_p3b_v1::statics::gloom_active(state);
    for &id in &state.players[player.index()].battlefield {
        let obj = state.objects.get(id);
        // Like a printed filter cost, a Gloom tax requires an explicit
        // activation. Exclude the source before any granted-color lookup
        // can reenter the planner to price that very tap.
        #[cfg(feature = "eternal-fixtures")]
        if gloom && crate::eternal_premodern_p3b_v1::statics::gloom_activation_tax(state, id) > 0 {
            continue;
        }
        if crate::continuous_characteristics_v1::land_grants_colorless_mana(state, id) {
            if !obj.tapped
                && !crate::engine::creature_summoning_sick(
                    state,
                    id,
                    &crate::card_def::CARD_DEFS[obj.card_def as usize],
                )
            {
                sources.push(ManaSource {
                    id,
                    choices: vec![ManaColor::C],
                    yield_per_tap: 1,
                    #[cfg(feature = "eternal-fixtures")]
                    granted_colors: 1 << ManaColor::C.pool_index(),
                    #[cfg(feature = "popular-202612-fixtures")]
                    tablet_double: false,
                });
            }
            continue;
        }
        let (granted_colors, separate) = crate::standard_legends_v1::mana_grants_v1(state, id);
        // A permanent whose printed abilities an effect removed and that has
        // granted mana abilities (Blood Moon, Harbinger of the Seas,
        // Spreading Seas, Alpine Moon): nothing of its printed definition
        // applies, neither its colors, its restricted mana, its yield nor its
        // own gates. It is planned for exactly the colors tapping it by hand
        // adds, one mana a tap, so the two paths cannot disagree. Eternal
        // build only: every other build keeps the expression below.
        if cfg!(feature = "eternal-fixtures")
            && !granted_colors.is_empty()
            && !crate::continuous_characteristics_v1::printed_abilities_active(state, id)
        {
            let choices = crate::engine::available_mana_ability_choices(player, id, state);
            if !choices.is_empty() {
                sources.push(ManaSource {
                    id,
                    #[cfg(feature = "eternal-fixtures")]
                    granted_colors: choices
                        .iter()
                        .fold(0, |mask, color| mask | (1 << color.pool_index())),
                    choices,
                    yield_per_tap: 1,
                    #[cfg(feature = "popular-202612-fixtures")]
                    tablet_double: false,
                });
            }
            continue;
        }
        if obj.tapped
            || (granted_colors.is_empty()
                && !crate::continuous_characteristics_v1::printed_abilities_active(state, id))
        {
            continue;
        }
        let def = crate::full_text_v1::mana_definition(state, id)
            .expect("battlefield mana source has a catalog definition");
        // `produces_mana` also covers one-shot production such as
        // Burning-Tree Emissary's ETB trigger. The generated
        // primary mana-choice contract is the narrower repeatable tap-source
        // contract, including an incarnation-local chosen color. A creature
        // source also obeys summoning sickness for the tap symbol in its
        // activation cost.
        if crate::engine::creature_summoning_sick(state, id, def) {
            continue;
        }
        if !crate::standard_cards_v1::mana_abilities_active(state, id, def) {
            #[cfg(feature = "eternal-fixtures")]
            if (!granted_colors.is_empty() || !separate.is_empty())
                && crate::engine::object_has_type(state, id, crate::card_def::CardType::Land)
            {
                let choices = granted_colors
                    .into_iter()
                    .chain(separate.as_slice().iter().copied())
                    .collect();
                sources.push(ManaSource {
                    id,
                    choices,
                    yield_per_tap: 1,
                    granted_colors: u8::MAX,
                    #[cfg(feature = "popular-202612-fixtures")]
                    tablet_double: false,
                });
            }
            continue;
        }
        // An Academy with zero artifacts cannot fund a spell with its
        // printed ability. The land can still tap for a different ability.
        let yield_per_tap = def.conditional_tap_yield.map_or(1, |value| {
            conditional_tap_yield(value, obj.controller, state)
        });
        let printable = def.is_automatic_payment_mana_source() && yield_per_tap > 0;
        #[cfg(feature = "eternal-fixtures")]
        let printable =
            printable && !crate::eternal_premodern_p1a_v1::statics::mana_ability_blocked(state, id);
        let mut choices = if printable {
            def.primary_mana_ability_choices(obj.mana_choice_color())
        } else {
            Vec::new()
        };
        #[cfg(feature = "popular-202612-fixtures")]
        if let Some(mask) = crate::popular_w04_v1::amber_mask(state, player, def) {
            choices.retain(|&color| crate::card_def::mana_color_mask(color) & mask != 0);
        }
        // Reflecting Pool's colors (Premodern wave P2c).
        #[cfg(feature = "eternal-fixtures")]
        for color in crate::eternal_premodern_p2c_v1::statics::pool_colors(state, id) {
            if !choices.contains(&color) {
                choices.push(color);
            }
        }
        // The Tainted lands' Swamp-gated colors (Premodern wave P2a).
        #[cfg(feature = "eternal-fixtures")]
        for &color in crate::eternal_premodern_p2a_v1::statics::tainted_colors(state, id) {
            if !choices.contains(&color) {
                choices.push(color);
            }
        }
        {
            for restricted in def.restricted_mana_abilities {
                let Some(restriction) =
                    resolved_source_restriction_v60(state, id, restricted.restriction)
                else {
                    continue;
                };
                let source = crate::state::ObjectLinkV4 {
                    object: id,
                    zone_change_count: obj.zone_change_count,
                };
                if !restriction_permits(
                    state,
                    source,
                    restriction,
                    creature_spell,
                    legendary_spell,
                    spell_subtypes,
                    all_creature_types,
                    artifact_spell,
                    colorless_eldrazi_spell,
                    false,
                    #[cfg(feature = "popular-202612-fixtures")]
                    instant_or_sorcery,
                ) {
                    continue;
                }
                for &color in restricted.colors {
                    if !choices.contains(&color) {
                        choices.push(color);
                    }
                }
                // Generic payment takes the first choice. Use Cavern's
                // restricted ability whenever possible, keeping ordinary
                // colorless available for an explicit {C} pip.
                if def.name == crate::eternal_cards_v1::e3::CAVERN_OF_SOULS
                    && choices.first() == Some(&ManaColor::C)
                {
                    caverns.push(id);
                    choices.rotate_left(1);
                }
            }
        }
        if !choices.is_empty() || !granted_colors.is_empty() || !separate.is_empty() {
            let yield_per_tap = yield_per_tap.max(1);
            // Eldrazi Temple's "{T}: Add {C}{C}" for a colorless Eldrazi spell.
            #[cfg(feature = "eternal-fixtures")]
            let yield_per_tap = crate::eternal_legacy_e5b_v1::eldrazi_spell_yield(
                state,
                id,
                colorless_eldrazi_spell,
            )
            .unwrap_or(yield_per_tap);
            #[cfg(feature = "popular-202612-fixtures")]
            let tablet_double =
                instant_or_sorcery && crate::popular_w07_v1::tablet_choice(state, id, &choices);
            #[cfg(feature = "popular-202612-fixtures")]
            let yield_per_tap = if tablet_double {
                choices = vec![ManaColor::R];
                2
            } else {
                yield_per_tap
            };
            // Apply Damping Sphere to the multi-mana ability only. A
            // second ability with a yield of one retains its own color.
            #[cfg(feature = "eternal-fixtures")]
            let yield_per_tap =
                if yield_per_tap >= 2 && crate::eternal_sideboard_s1g_v1::damps(state, id) {
                    choices.clear();
                    choices.push(ManaColor::C);
                    1
                } else {
                    yield_per_tap
                };
            #[cfg(feature = "eternal-fixtures")]
            let mut granted_mask = 0u8;
            for color in granted_colors
                .into_iter()
                .chain(separate.as_slice().iter().copied())
            {
                // If a restricted tap was admitted for this spell, keep it
                // (in particular Cavern's protection). Prefer the free tap
                // to removing a mining counter or scheduling a return.
                #[cfg(feature = "eternal-fixtures")]
                if matches!(
                    def.name,
                    crate::eternal_premodern_p1a_v1::GEMSTONE_MINE
                        | crate::eternal_premodern_p2c_v1::UNDISCOVERED_PARADISE
                ) {
                    choices.retain(|&c| c != color);
                    choices.insert(0, color);
                    granted_mask |= 1 << color.pool_index();
                }
                if !choices.contains(&color) {
                    choices.push(color);
                    #[cfg(feature = "eternal-fixtures")]
                    {
                        granted_mask |= 1 << color.pool_index();
                    }
                }
            }
            sources.push(ManaSource {
                #[cfg(feature = "eternal-fixtures")]
                granted_colors: granted_mask,
                id,
                choices,
                yield_per_tap,
                #[cfg(feature = "popular-202612-fixtures")]
                tablet_double,
            });
        }
    }
    // Contamination: a land tapped for mana produces one {B} instead
    // (Premodern wave P2a).
    #[cfg(feature = "eternal-fixtures")]
    for source in &mut sources {
        if crate::eternal_premodern_p2a_v1::statics::produces_only_black(state, source.id) {
            if source.granted_colors != 0 {
                source.granted_colors = 1 << ManaColor::B.pool_index();
            }
            source.choices = vec![ManaColor::B];
            source.yield_per_tap = 1;
        }
    }
    (sources, caverns)
}

/// Solves a mana cost while reserving permanents for other components of the
/// same cost. Heap Gate uses this to reserve both itself and the other Gate
/// that must remain untapped until the complete cost is paid. Every caller
/// pays a cost that is not part of casting a spell (a mana ability's cost,
/// turning a permanent face up, an ability's convoke remainder, the
/// payments of `can_pay`), so `plan_noncast_payment_v1` admits its mana.
pub fn can_pay_excluding_sources(
    cost: &Cost,
    x_value: u8,
    player: PlayerId,
    state: &GameState,
    excluded: &[ObjectId],
) -> Option<PaymentPlan> {
    plan_noncast_total_v1(
        cost.pips,
        cost.generic_for_x(x_value),
        player,
        state,
        excluded,
    )
}

/// A resolution-time amount (for example, Shanna's X) can exceed 255
/// without being a spell cost or changing the mana it may spend.
pub(crate) fn plan_noncast_total_v1(
    pips: &[Pip],
    generic: u32,
    player: PlayerId,
    state: &GameState,
    excluded: &[ObjectId],
) -> Option<PaymentPlan> {
    plan_noncast_payment_v1(state, player, |state| {
        let sources = gather_sources(player, state)
            .into_iter()
            .filter(|source| !excluded.contains(&source.id))
            .collect::<Vec<_>>();
        plan_owned_from_sources_v1(pips, generic, player, state, &sources, TapPayment::Other)
    })
}

/// One-source convenience wrapper for paid mana abilities whose own tap cost
/// must not also pay their mana component.
pub fn can_pay_excluding_source(
    cost: &Cost,
    x_value: u8,
    player: PlayerId,
    state: &GameState,
    excluded: ObjectId,
) -> Option<PaymentPlan> {
    can_pay_excluding_sources(cost, x_value, player, state, &[excluded])
}

/// Exact backtracking solve. Colored/hybrid/phyrexian pips are satisfied
/// first (pool mana preferred over tapping a new source, since spending
/// pool never removes a source), then any leftover pool + untapped sources
/// pay the generic amount. Paying pips before generic is what makes the
/// generic pass safe to do greedily: by the time it runs, every colored
/// requirement is already locked in, so which specific leftover
/// source/color pays generic can never strand a pip.
pub fn solve(
    cost: &Cost,
    x_value: u8,
    pool: [u8; 6],
    sources: &[ManaSource],
) -> Option<PaymentPlan> {
    solve_with_policy(
        cost.pips,
        GenericCost::new(cost.generic_for_x(x_value)),
        &FloatingPool::ordinary(pool),
        sources,
        i64::MAX,
        PipManaPolicyV72::Ordinary,
        PipPass::Other,
    )
}

/// Only the spell and activation planners own the whole choice of payers.
/// Other callers can have a further payment pass outside this solver.
#[derive(Clone, Copy)]
enum TapPayment {
    SpellOrActivation,
    Other,
    /// The caller chose the only payer, or allows none.
    #[cfg(feature = "eternal-fixtures")]
    ChosenPayer,
}

#[derive(Clone, Copy)]
enum PipPass<'a> {
    Other,
    Direct(&'a std::cell::Cell<bool>),
    WithGeneric,
}

impl TapPayment {
    fn plan(self, quote: impl Fn(PipPass<'_>) -> Option<TapSolution<()>>) -> Option<PaymentPlan> {
        #[cfg(feature = "eternal-fixtures")]
        if matches!(self, Self::ChosenPayer) {
            return quote(PipPass::Other).map(|solution| solution.plan);
        }
        or_last_resort(|| self.search(&quote), Option::is_some)
    }

    fn search(
        self,
        quote: &impl Fn(PipPass<'_>) -> Option<TapSolution<()>>,
    ) -> Option<PaymentPlan> {
        // A shortfall on one balance or inventory must not displace a
        // successful capped payment, deferred grant or generic redirect.
        let shortfall = std::cell::Cell::new(false);
        if !matches!(self, Self::SpellOrActivation) {
            // As a last resort, an echo or a similar payment can choose which
            // mana makes room for a trigger, and it stays within the player's
            // life. It never uses the shortfall retry below.
            let pass = if last_resort::trying() {
                PipPass::Direct(&shortfall)
            } else {
                PipPass::Other
            };
            return quote(pass).map(|solution| solution.plan);
        }
        if let Some(solution) = quote(PipPass::Direct(&shortfall)) {
            return Some(solution.plan);
        }
        if !shortfall.get() {
            return None;
        }
        // One replay reserves enough for generic. The original life
        // budget, balances and tap limits apply.
        quote(PipPass::WithGeneric).map(|solution| solution.plan)
    }
}

fn solve_in_state(
    pips: &[Pip],
    generic: u32,
    pool: &FloatingPool,
    sources: &[ManaSource],
    state: &GameState,
    player: PlayerId,
    payment: TapPayment,
) -> Option<PaymentPlan> {
    payment.plan(|pass| solve_unaliased(pips, generic, pool, sources, state, player, pass))
}

fn solve_unaliased(
    pips: &[Pip],
    generic: u32,
    pool: &FloatingPool,
    sources: &[ManaSource],
    state: &GameState,
    player: PlayerId,
    pass: PipPass<'_>,
) -> Option<TapSolution<()>> {
    let policy = PipManaPolicyV72::for_state(state);
    let life = state.players[player.index()].life;
    // As in the combined spell search, reject unaffordable Phyrexian
    // branches before they can discard a payer or displace a deferred
    // grant, even with no generic cost. Until their last resort, other
    // payments keep the final life check alone so both resolution passes
    // retain their choices.
    let (redirect_pool, life_budget) = match pass {
        PipPass::Direct(_) | PipPass::WithGeneric => (Some(pool), i64::from(life.max(0))),
        PipPass::Other => (None, i64::MAX),
    };
    let mut solution = solve_with_tap_bonuses(
        state,
        player,
        sources,
        None,
        redirect_pool,
        generic,
        |candidates, cost| {
            solve_with_policy(pips, cost, pool, candidates, life_budget, policy, pass)
                .map(|plan| (plan, ()))
        },
    )?;
    tap_leaving_lands_last(state, &mut solution.plan);
    life_payment_affordable(solution.plan.life_paid, life).then_some(solution)
}

/// Each source supplies its first-choice generic yield and, if eligible,
/// its yield for the single colored pip. Only that payer changes yield.
/// Two linear scans suffice even when identical grants alternate with
/// different payers.
fn first_payer_preserving_generic(
    generic: u32,
    floating: &[u32; 6],
    mut yields: impl Iterator<Item = (u8, Option<u8>)> + Clone,
) -> Option<usize> {
    let capacity = yields.clone().fold(
        floating.iter().map(|&n| u64::from(n)).sum::<u64>(),
        |total, (amount, _)| total.saturating_add(u64::from(amount)),
    );
    yields.position(|(usual, colored)| {
        colored.is_some_and(|amount| {
            (capacity - u64::from(usual)).saturating_add(u64::from(amount)) > u64::from(generic)
        })
    })
}

/// `solve` with the spending permission `policy` grants the pips.
fn solve_with_policy(
    pips: &[Pip],
    generic_needed: GenericCost<'_>,
    pool: &FloatingPool,
    sources: &[ManaSource],
    life_budget: i64,
    policy: PipManaPolicyV72,
    pass: PipPass<'_>,
) -> Option<PaymentPlan> {
    let mut plan = PaymentPlan::default();
    let mut pool_remaining = pool.available;
    let mut used = vec![false; sources.len()];

    let single_color = match (pips, policy) {
        ([Pip::Colored(color)], PipManaPolicyV72::Ordinary) => Some(*color),
        _ => None,
    };
    let mut pip_start = 0;
    let pip_cost = if let (PipPass::WithGeneric, Some(color)) = (pass, single_color) {
        // Skip only for the pip. Generic still sees the entire inventory,
        // including the earlier land's higher printed yield.
        if pool_remaining[color.pool_index()] == 0 {
            let yields = sources.iter().map(|source| {
                let colored = source
                    .choices
                    .contains(&color)
                    .then(|| source.yield_for(color));
                (source.generic_yield(), colored)
            });
            pip_start =
                first_payer_preserving_generic(generic_needed.amount, &pool_remaining, yields)?;
        }
        None
    } else if matches!(pass, PipPass::WithGeneric) {
        // Every missing mana needs a two-life substitution. Count only
        // sources still in this inventory, at their best possible yield.
        let capacity = sources
            .iter()
            .filter(|source| !source.choices.is_empty())
            .fold(
                pool_remaining.iter().map(|&n| u64::from(n)).sum::<u64>(),
                |total, source| total.saturating_add(u64::from(source.yield_per_tap.max(1))),
            );
        let total = u64::from(generic_needed.amount).saturating_add(pips.len() as u64);
        let minimum_life = i32::try_from(total.saturating_sub(capacity).saturating_mul(2)).ok()?;
        if i64::from(minimum_life) > life_budget {
            return None;
        }
        Some(GenericCost {
            replay_minimum_life: Some(minimum_life),
            ..generic_needed
        })
    } else {
        None
    };
    if !solve_pips_with_mana_policy_v72(
        pips,
        0,
        &sources[pip_start..],
        &mut used[pip_start..],
        &mut pool_remaining,
        &mut plan,
        life_budget,
        pip_cost,
        None,
        policy,
        &[],
    ) {
        return None;
    }

    let pip_taps = plan.taps.len();
    if pip_cost.is_none()
        && !pay_generic(
            generic_needed,
            sources,
            &mut used,
            &mut pool_remaining,
            &mut plan,
        )
    {
        if let PipPass::Direct(shortfall) = pass {
            // Outside the Phyrexian retry, reconsider only pips that
            // actually spent a lower-yield grant. A failed surplus
            // credit leaves a nonempty pool and stays outside all retries.
            let lost_yield = || {
                plan.taps[..pip_taps].iter().any(|&(id, color)| {
                    sources
                        .iter()
                        .find(|source| source.id == id)
                        .is_some_and(|source| source.yield_for(color) < source.generic_yield())
                })
            };
            if pool_remaining == [0; 6] {
                if pips.iter().any(|pip| pip.accepts_life()) {
                    shortfall.set(true);
                } else if lost_yield() {
                    // A single colored pip has always had its own retry.
                    // Several pips, a hybrid pip, or mana of any color wait
                    // until the other alternatives have failed.
                    if single_color.is_some() || last_resort::trying() {
                        shortfall.set(true);
                    } else {
                        last_resort::missed();
                    }
                }
            }
        }
        return None;
    }

    #[cfg(feature = "popular-202612-fixtures")]
    record_tablet_yields(&mut plan, sources, None, &pool_remaining)?;
    pool.record_spending(pool_remaining, &mut plan, sources, None)?;
    Some(plan)
}

/// A selected spell's remaining life budget participates in pip backtracking,
/// so rejecting a Phyrexian life branch can still find a legal mana allocation.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn solve_pips_with_life_budget_v1(
    pips: &[Pip],
    idx: usize,
    sources: &[ManaSource],
    used: &mut [bool],
    pool_remaining: &mut [u32; 6],
    plan: &mut PaymentPlan,
    max_life_payment: i64,
    generic_needed: Option<u32>,
    source_choices: Option<&SpellSourceChoicesV1>,
) -> bool {
    solve_pips_with_mana_policy_v72(
        pips,
        idx,
        sources,
        used,
        pool_remaining,
        plan,
        max_life_payment,
        generic_needed.map(GenericCost::new),
        source_choices,
        PipManaPolicyV72::Ordinary,
        &[],
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PipManaPolicyV72 {
    Ordinary,
    AnyType,
    /// Mana may be spent as though it were mana of any color, so any mana
    /// pays a colored, hybrid or Phyrexian symbol; a {C} symbol still asks
    /// for colorless mana (Mycosynth Lattice, eternal wave S1f).
    AnyColor,
}
impl PipManaPolicyV72 {
    /// The permission every payment has in `state`: a Mycosynth Lattice
    /// lets players spend mana as though it were mana of any color.
    fn for_state(state: &GameState) -> Self {
        if crate::eternal_sideboard_s1f_v1::any_color_spending(state) {
            Self::AnyColor
        } else {
            Self::Ordinary
        }
    }

    /// A spell's permission: Tinybones's grant or a permission-scoped
    /// `any_mana_type` grant spends mana as though it were mana of any type,
    /// which includes any color and colorless.
    fn for_spell(
        state: &GameState,
        grant: Option<&crate::engine::tinybones_v72::ManaGrantV72>,
        any_type_mana: bool,
    ) -> Self {
        if grant.is_some() || any_type_mana {
            Self::AnyType
        } else {
            Self::for_state(state)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_pips_with_mana_policy_v72(
    pips: &[Pip],
    idx: usize,
    sources: &[ManaSource],
    used: &mut [bool],
    pool_remaining: &mut [u32; 6],
    plan: &mut PaymentPlan,
    max_life_payment: i64,
    generic_needed: Option<GenericCost<'_>>,
    source_choices: Option<&SpellSourceChoicesV1>,
    policy: PipManaPolicyV72,
    caverns: &[ObjectId],
) -> bool {
    if !last_resort::take_symbol_step() {
        return false;
    }
    if let Some(generic) = generic_needed.filter(|_| idx == 0 || last_resort::checks_capacity()) {
        // Only what is still unpaid counts. A long search checks this at each
        // step, because an earlier tap may have made less than it could.
        let pips = &pips[idx..];
        // Reject an impossible total before permuting interchangeable pip
        // sources. Wide X probes otherwise enumerate every GGG assignment
        // before discovering that the remaining Forests cannot pay X.
        // Phyrexian pips may use life. Counting every unused source at its
        // full yield, including Convoke aliases, overestimates capacity.
        // A feasible branch therefore retains its exact original order. A
        // source that left no room for its triggers has no choices anymore.
        let minimum_mana = pips.iter().fold(u64::from(generic.amount), |total, pip| {
            total.saturating_add(u64::from(!pip.accepts_life()))
        });
        let unused = || {
            sources.iter().enumerate().filter_map(|(i, source)| {
                let convoke = source_choices.is_some_and(|choices| choices.convoke[i]);
                (!used[i] && (convoke || !source.choices.is_empty())).then_some(source)
            })
        };
        let capacity = unused().fold(
            pool_remaining
                .iter()
                .map(|&amount| u64::from(amount))
                .sum::<u64>(),
            |total, source| total.saturating_add(u64::from(source.yield_per_tap.max(1))),
        );
        if minimum_mana > capacity {
            return false;
        }
        // The same holds for each color that only mana of that color can pay.
        // The direct retry has its own way to stop early.
        let too_little = |color: ManaColor| {
            let symbols = pips.iter().filter(|&&pip| pip == Pip::Colored(color));
            let floating = u64::from(pool_remaining[color.pool_index()]);
            let missing = (symbols.count() as u64).saturating_sub(floating);
            missing > 0
                && missing
                    > unused()
                        .filter(|source| source.choices.contains(&color))
                        .map(|source| u64::from(source.yield_for(color)))
                        .sum::<u64>()
        };
        if policy == PipManaPolicyV72::Ordinary
            && generic.replay_minimum_life.is_none()
            && GENERIC_POOL_PAYMENT_ORDER.into_iter().any(too_little)
        {
            return false;
        }
    }
    #[cfg(test)]
    if let Some(visits) = generic_needed.and_then(|cost| cost.replay_visits) {
        visits.set(visits.get() + 1);
    }
    // A direct retry can already know that an earlier Phyrexian pip
    // had to use life. Do not permute every later colored source first.
    let replay_minimum = generic_needed.and_then(|cost| cost.replay_minimum_life);
    if let Some(minimum) = replay_minimum.filter(|&minimum| minimum > plan.life_paid) {
        let missing = (minimum - plan.life_paid) / 2;
        if pips[idx..].iter().filter(|pip| pip.accepts_life()).count() < missing as usize {
            return false;
        }
    }
    let Some(pip) = pips.get(idx) else {
        let Some(generic) = generic_needed else {
            return true;
        };
        return finish_spell_generic_payment_v1(
            generic,
            sources,
            used,
            pool_remaining,
            plan,
            source_choices,
        );
    };

    let candidate_colors: Vec<ManaColor> = match *pip {
        Pip::Colored(c) => vec![c],
        Pip::Hybrid(a, b) => vec![a, b],
        Pip::Phyrexian(c) => vec![c],
        Pip::PhyrexianAnyColor(_) => GENERIC_POOL_PAYMENT_ORDER.to_vec(),
    };

    let mana_colors = match policy {
        PipManaPolicyV72::AnyType => &GENERIC_POOL_PAYMENT_ORDER[..],
        PipManaPolicyV72::AnyColor if *pip != Pip::Colored(ManaColor::C) => {
            &GENERIC_POOL_PAYMENT_ORDER[..]
        }
        PipManaPolicyV72::Ordinary | PipManaPolicyV72::AnyColor => &candidate_colors[..],
    };

    // Prefer floating mana, but backtrack if Phyrexian life payment must
    // preserve that mana for the spell's generic requirement.
    for &c in mana_colors {
        let pi = c.pool_index();
        if pool_remaining[pi] > 0 {
            pool_remaining[pi] -= 1;
            if solve_pips_with_mana_policy_v72(
                pips,
                idx + 1,
                sources,
                used,
                pool_remaining,
                plan,
                max_life_payment,
                generic_needed,
                source_choices,
                policy,
                caverns,
            ) {
                return true;
            }
            pool_remaining[pi] += 1;
        }
    }

    // Reserve an eligible Cavern for colored or generic payment when
    // another source can pay {C}. Keep its ordinary tap as a fallback
    // in the same backtracking search, without disturbing generic order.
    let cavern_can_protect = |i: usize| {
        if let Some(choices) = source_choices {
            !choices.convoke[i] && caverns.contains(&choices.aliases[i])
        } else {
            caverns.contains(&sources[i].id)
        }
    };
    let order = (!caverns.is_empty() && mana_colors == [ManaColor::C]).then(|| {
        let mut order = (0..sources.len()).collect::<Vec<_>>();
        order.sort_by_key(|&i| cavern_can_protect(i));
        order
    });
    let skip_equal = generic_needed.is_some() && source_choices.is_none() && caverns.is_empty();
    let mut failed: Option<&ManaSource> = None;
    for i in (0..sources.len()).map(|i| order.as_ref().map_or(i, |order| order[i])) {
        if used[i] {
            continue;
        }
        // Once every color failed, the next identical unused source leaves
        // the same ordered inventory up to swapping two IDs. The search
        // checks physical tap bonuses only after a successful leaf.
        // Keep the first success and never skip across a different payer.
        if failed.is_some_and(|source| source.same_payment_options(&sources[i])) {
            continue;
        }
        let colors = if source_choices.is_some_and(|choices| choices.convoke[i]) {
            &candidate_colors[..]
        } else if !caverns.is_empty()
            && mana_colors == GENERIC_POOL_PAYMENT_ORDER
            && cavern_can_protect(i)
        {
            // When any mana can pay this pip, use Cavern's colored-first
            // order just as we do for generic payment.
            &sources[i].choices[..]
        } else {
            mana_colors
        };
        for &c in colors {
            if !sources[i].choices.contains(&c) {
                continue;
            }
            // One mana of the tap pays this pip; a multi-yield source's
            // remaining mana joins the running pool (so later pips and the
            // generic pass can spend it). Record ordinary surplus now.
            // Tablet's second unit is split into direct spend or restricted
            // surplus once the successful path is known. Both updates are
            // undone on backtrack, exactly like the tap itself. `extra` is
            // zero for every single-yield source, which keeps this branch
            // bit-identical to its pre-yield form for the whole pool.
            let extra = sources[i].yield_for(c).saturating_sub(1);
            let pi = c.pool_index();
            let (surplus, billed) = (plan.surplus[pi], plan.extra_spent.len());
            let credit = sources[i].ordinary_credit(extra);
            if plan
                .credit_extra(pi, credit, pool_remaining[pi], sources, source_choices)
                .is_none()
            {
                plan.surplus[pi] = surplus;
                plan.extra_spent.truncate(billed);
                continue;
            }
            set_spell_source_used_v1(used, i, true, source_choices);
            plan.taps.push((sources[i].id, c));
            pool_remaining[pi] += u32::from(extra);
            if solve_pips_with_mana_policy_v72(
                pips,
                idx + 1,
                sources,
                used,
                pool_remaining,
                plan,
                max_life_payment,
                generic_needed,
                source_choices,
                policy,
                caverns,
            ) {
                return true;
            }
            plan.surplus[pi] = surplus;
            plan.extra_spent.truncate(billed);
            pool_remaining[pi] -= u32::from(extra);
            plan.taps.pop();
            set_spell_source_used_v1(used, i, false, source_choices);
        }
        if skip_equal {
            failed = Some(&sources[i]);
        }
    }

    // Phyrexian pips may also be paid with 2 life instead of mana.
    if pip.accepts_life() && i64::from(plan.life_paid) + 2 <= max_life_payment {
        plan.life_paid += 2;
        if solve_pips_with_mana_policy_v72(
            pips,
            idx + 1,
            sources,
            used,
            pool_remaining,
            plan,
            max_life_payment,
            generic_needed,
            source_choices,
            policy,
            caverns,
        ) {
            return true;
        }
        plan.life_paid -= 2;
    }

    false
}

/// A failed terminal branch leaves pip-search state untouched. When a Convoke
/// alternative has not used a creature for a pip, try each unused creature
/// for one generic before paying the rest. Trying each alias matters when a
/// different creature must retain its multi-yield mana ability.
fn finish_spell_generic_payment_v1(
    generic: GenericCost<'_>,
    sources: &[ManaSource],
    used: &mut [bool],
    pool: &mut [u32; 6],
    plan: &mut PaymentPlan,
    choices: Option<&SpellSourceChoicesV1>,
) -> bool {
    let requires_creature = choices.is_some_and(|choices| {
        choices.require_convoke
            && !plan
                .taps
                .iter()
                .any(|(id, _)| choices.convoke[id.0 as usize])
    });
    if requires_creature && generic.amount == 0 {
        return false;
    }
    let candidates = if requires_creature { sources.len() } else { 1 };
    for index in 0..candidates {
        if requires_creature && (used[index] || !choices.unwrap().convoke[index]) {
            continue;
        }
        let mut candidate_plan = plan.clone();
        let mut candidate_pool = *pool;
        let mut candidate_used = used.to_vec();
        let mut remaining = generic;
        if requires_creature {
            set_spell_source_used_v1(&mut candidate_used, index, true, choices);
            candidate_plan.taps.push((
                sources[index].id,
                sources[index]
                    .choices
                    .first()
                    .copied()
                    .unwrap_or(ManaColor::C),
            ));
            remaining.amount -= 1;
        }
        if pay_generic_with_source_choices_v1(
            remaining,
            sources,
            &mut candidate_used,
            &mut candidate_pool,
            &mut candidate_plan,
            choices,
        ) {
            *plan = candidate_plan;
            *pool = candidate_pool;
            used.copy_from_slice(&candidate_used);
            return true;
        }
    }
    false
}

#[derive(Clone, Copy)]
struct GenericCost<'a> {
    amount: u32,
    limits: Option<&'a [(usize, u32)]>,
    // Some(0) still marks a direct replay. A grant may yield less than
    // the printed ability counted in the initial capacity bound.
    replay_minimum_life: Option<i32>,
    #[cfg(test)]
    replay_visits: Option<&'a std::cell::Cell<usize>>,
}

impl GenericCost<'_> {
    fn new(amount: u32) -> Self {
        Self {
            amount,
            limits: None,
            replay_minimum_life: None,
            #[cfg(test)]
            replay_visits: None,
        }
    }
}

fn pay_generic(
    needed: GenericCost<'_>,
    sources: &[ManaSource],
    used: &mut [bool],
    pool_remaining: &mut [u32; 6],
    plan: &mut PaymentPlan,
) -> bool {
    pay_generic_with_source_choices_v1(needed, sources, used, pool_remaining, plan, None)
}

fn pay_generic_with_source_choices_v1(
    cost: GenericCost<'_>,
    sources: &[ManaSource],
    used: &mut [bool],
    pool_remaining: &mut [u32; 6],
    plan: &mut PaymentPlan,
    source_choices: Option<&SpellSourceChoicesV1>,
) -> bool {
    let mut needed = cost.amount;
    if let Some(limits) = cost.limits {
        // Pips and any required convoker are already fixed. Reserve only
        // the necessary floating debits, then keep the usual order. Even
        // when the limits cannot all be met, spend the same total here so
        // the retry cannot change pip backtracking or add another tap.
        for &(index, limit) in limits {
            let amount = &mut pool_remaining[index];
            let spent = needed.min(amount.saturating_sub(limit));
            *amount -= spent;
            needed -= spent;
        }
    }
    for color in GENERIC_POOL_PAYMENT_ORDER {
        let pi = color.pool_index();
        let amt = &mut pool_remaining[pi];
        let spent = needed.min(*amt);
        *amt -= spent;
        needed -= spent;
    }
    let order = source_choices.map(|_| {
        let mut order = (0..sources.len()).collect::<Vec<_>>();
        // With colored pips already solved, the largest yield for an alias
        // dominates its one-unit Convoke alternative for generic payment.
        order.sort_by_key(|&index| std::cmp::Reverse(sources[index].yield_per_tap));
        order
    });
    for i in (0..sources.len()).map(|index| order.as_ref().map_or(index, |order| order[index])) {
        if needed == 0 {
            break;
        }
        if used[i] {
            continue;
        }
        let color = sources[i].choices.first().copied().or_else(|| {
            source_choices
                .filter(|choices| choices.convoke[i])
                .map(|_| ManaColor::C)
        });
        if let Some(c) = color {
            set_spell_source_used_v1(used, i, true, source_choices);
            plan.taps.push((sources[i].id, c));
            // Generic mana is colorless in requirement, not in production:
            // one tap of a multi-yield source pays up to `yield` of the
            // outstanding generic at once. Anything it produces past the
            // remaining requirement joins the running pool and the plan's
            // surplus. For a single-yield source `spent` is 1 and `extra`
            // is 0, which is the pre-yield behavior exactly.
            let produced = sources[i].yield_for(c);
            let spent = u8::try_from(u32::from(produced).min(needed)).expect("bounded by yield");
            needed -= u32::from(spent);
            // Generic taps pay several units directly here. Pip taps
            // credit the running pool first. Finalize their spent credits
            // and Tablet's extra mana once the successful path is known.
            let direct_extra = sources[i].ordinary_credit(spent - 1);
            if direct_extra != 0 {
                let id = source_choices.map_or(sources[i].id, |choices| choices.aliases[i]);
                plan.extra_spent.push((id, direct_extra));
            }
            let extra = produced - spent;
            if extra > 0 {
                let pi = c.pool_index();
                let credit = sources[i].ordinary_credit(extra);
                // Nothing was left in the pool when this source was tapped.
                let unspent = pool_remaining[pi];
                pool_remaining[pi] += u32::from(extra);
                if plan
                    .credit_extra(pi, credit, unspent, sources, source_choices)
                    .is_none()
                {
                    return false;
                }
            }
        }
    }
    needed == 0
}

/// Additional floating mana a creature source can spend on its abilities,
/// including activations from hand or graveyard.
fn permits_creature_ability(
    state: &GameState,
    source: ObjectId,
    unit: &RestrictedManaUnitV1,
) -> bool {
    use crate::card_def::ManaSpendRestrictionDef as Restriction;
    match unit.restriction {
        Restriction::CreatureSpellOrCreatureAbility => true,
        Restriction::ChosenCreatureTypeV60(Some(chosen)) => {
            authenticated_restricted_unit_v60(state, unit)
                && crate::creature_types_v60::matches_effective_creature(state, source, chosen)
                    == Ok(true)
        }
        // The Eternal lands share their spell restriction. Only Courtyard
        // also pays for abilities of creatures of the chosen type.
        Restriction::CreatureSpellOfChosenTypeV1 => {
            crate::eternal_e9b_v1::chooses_creature_type(unit.source_card_def)
                && crate::eternal_cards_v1::e3::cavern_type_at_entry(state, unit.source)
                    .is_some_and(|chosen| {
                        crate::engine::has_effective_subtype(state, source, chosen)
                    })
        }
        _ => false,
    }
}

/// If the usual generic payment would leave too little room for a tap
/// and its triggers, reserve the necessary ordinary debits first. Spending
/// a tagged unit never frees a slot in the ordinary pool.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn pay_generic_with_room(
    mut generic: u8,
    pool: [u8; 6],
    incoming: [usize; 6],
) -> Option<PaymentPlan> {
    let mut plan = PaymentPlan::default();
    for (index, &amount) in incoming.iter().enumerate() {
        let free = usize::from(u8::MAX - pool[index]);
        let debit = u8::try_from(amount.saturating_sub(free)).ok()?;
        if debit > pool[index] {
            return None;
        }
        generic = generic.checked_sub(debit)?;
        plan.pool_used[index] = debit;
    }
    for color in GENERIC_POOL_PAYMENT_ORDER {
        let index = color.pool_index();
        let debit = generic.min(pool[index] - plan.pool_used[index]);
        plan.pool_used[index] += debit;
        generic -= debit;
    }
    (generic == 0).then_some(plan)
}

/// A tap trigger can require a particular ordinary slot to be freed.
/// Test that debit with the same spending permissions as the normal plan.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn pay_from_ordinary_color_v1(
    cost: &Cost,
    player: PlayerId,
    state: &GameState,
    index: usize,
) -> Option<PaymentPlan> {
    let mut pool = [0; 6];
    pool[index] = state.players[player.index()].mana_pool[index];
    solve_in_state(
        cost.pips,
        cost.generic_for_x(0),
        &FloatingPool::ordinary(pool),
        &[],
        state,
        player,
        TapPayment::ChosenPayer,
    )
}

/// Retry a single land without its multi-mana ability. Keep the ordinary
/// solver's color permissions, grant provenance and tap observers.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn pay_from_granted_tap_v1(
    cost: &Cost,
    player: PlayerId,
    state: &GameState,
    payer: ObjectId,
) -> Option<PaymentPlan> {
    let mut land = gather_sources(player, state)
        .into_iter()
        .find(|source| source.id == payer)?;
    land.retain_granted_choices();
    solve_in_state(
        cost.pips,
        cost.generic_for_x(0),
        &FloatingPool::ordinary([0; 6]),
        &[land],
        state,
        player,
        TapPayment::ChosenPayer,
    )
}

pub(crate) fn plan_activation_mana_v1(
    cost: &Cost,
    x: u8,
    player: PlayerId,
    state: &GameState,
    source: ObjectId,
    excluded: &[ObjectId],
) -> Option<PaymentPlan> {
    plan_activation_from_inventory(cost, x, player, state, source, |s| {
        gather_sources(player, s)
            .into_iter()
            .filter(|land| !excluded.contains(&land.id))
            .collect()
    })
}

/// If the subsequent mana ability would overflow, retry its cost with
/// one-mana grants on the affected payers. Keep the same eligible units,
/// order, physical sources and trigger checks as any other activation.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn retry_activation_with_grants(
    cost: &Cost,
    player: PlayerId,
    state: &GameState,
    source: ObjectId,
    excluded: &[ObjectId],
    grants: &[ObjectId],
) -> Option<PaymentPlan> {
    plan_activation_from_inventory(cost, 0, player, state, source, |s| {
        gather_sources(player, s)
            .into_iter()
            .filter(|land| !excluded.contains(&land.id))
            .filter_map(|land| {
                if grants.contains(&land.id) {
                    land.grants_after_overflow(s, land.id)
                } else {
                    Some(land)
                }
            })
            .collect()
    })
}

fn plan_activation_from_inventory(
    cost: &Cost,
    x: u8,
    player: PlayerId,
    state: &GameState,
    source: ObjectId,
    inventory: impl FnOnce(&GameState) -> Vec<ManaSource>,
) -> Option<PaymentPlan> {
    let eligible =
        crate::engine::object_has_type(state, source, crate::card_def::CardType::Creature);
    let has_courtyard = state.players[player.index()].battlefield.iter().any(|id| {
        crate::banner_of_kinship_v1::entry::owns_courtyard(state.objects.get(*id).card_def)
    }) || crate::eternal_e9b_v1::controls_courtyard(state, player);
    // The Mightstone and Weakstone's mana pays for any ability of any source
    // (Vintage Cube wave C3c), as it pays every other noncast payment.
    let powerstone = state.players[player.index()]
        .restricted_mana_pool
        .0
        .iter()
        .any(noncast_payment_admits_v1);
    if (!eligible && !powerstone)
        || (state.players[player.index()]
            .restricted_mana_pool
            .0
            .is_empty()
            && !has_courtyard)
    {
        return plan_noncast_payment_v1(state, player, |s| {
            plan_owned_from_sources_v1(
                cost.pips,
                cost.generic_for_x(x),
                player,
                s,
                &inventory(s),
                TapPayment::SpellOrActivation,
            )
        });
    }
    // Eligible units can pay for this activation, but never occupy ordinary
    // pool slots. Keep the real pool for tap bonuses and split the restricted
    // debit before checking how much room the payment will free.
    let mut pool = FloatingPool::ordinary(state.players[player.index()].mana_pool);
    pool.eligible = state.players[player.index()]
        .restricted_mana_pool
        .0
        .iter()
        .enumerate()
        .filter(|(_, unit)| {
            // Arena of Glory's units have a source tag for haste, but no
            // spending restriction. The ordinary planner admits them too.
            unit.restriction == crate::card_def::ManaSpendRestrictionDef::Unrestricted
                || noncast_payment_admits_v1(unit)
                || (eligible && permits_creature_ability(state, source, unit))
        })
        .map(|(index, unit)| (index, unit.color))
        .collect::<Vec<_>>();
    for &(_, color) in &pool.eligible {
        let amount = &mut pool.available[color.pool_index()];
        *amount = amount.checked_add(1)?;
    }
    let mut sources = inventory(state);
    for mana_source in sources.iter_mut().filter(|_| eligible) {
        // The eternal catalog's Secluded Courtyard (wave E9b).
        if crate::eternal_e9b_v1::courtyard_permits_ability(state, mana_source.id, source) {
            for color in [
                ManaColor::W,
                ManaColor::U,
                ManaColor::B,
                ManaColor::R,
                ManaColor::G,
            ] {
                if !mana_source.choices.contains(&color) {
                    mana_source.choices.push(color);
                }
            }
            continue;
        }
        let object = state.objects.get(mana_source.id);
        if !crate::banner_of_kinship_v1::entry::owns_courtyard(object.card_def) {
            continue;
        }
        let Some(crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(Some(chosen))) =
            resolved_source_restriction_v60(
                state,
                mana_source.id,
                crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(None),
            )
        else {
            continue;
        };
        if crate::creature_types_v60::matches_effective_creature(state, source, chosen) != Ok(true)
        {
            continue;
        }
        for color in [
            ManaColor::W,
            ManaColor::U,
            ManaColor::B,
            ManaColor::R,
            ManaColor::G,
        ] {
            if !mana_source.choices.contains(&color) {
                mana_source.choices.push(color);
            }
        }
    }
    solve_in_state(
        cost.pips,
        cost.generic_for_x(x),
        &pool,
        &sources,
        state,
        player,
        TapPayment::SpellOrActivation,
    )
}

#[cfg(all(test, feature = "eternal-fixtures"))]
mod conditional_tap_1325;

#[cfg(test)]
mod tests {
    use super::*;

    fn src(id: u32, choices: &[ManaColor]) -> ManaSource {
        ManaSource {
            id: ObjectId(id),
            choices: choices.to_vec(),
            yield_per_tap: 1,
            #[cfg(feature = "eternal-fixtures")]
            granted_colors: 0,
            #[cfg(feature = "popular-202612-fixtures")]
            tablet_double: false,
        }
    }

    #[test]
    fn wide_x_total_rejects_impossible_forest_payments_and_preserves_exact_paid_plan() {
        use crate::{policy_observation_v6::tests::put, state::Zone};
        let forest = crate::card_def::card_id_by_name("Forest").unwrap();
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut state = GameState::new_from_libraries_with_starting_player_v1(
                &[forest; 4],
                &[forest; 4],
                crate::rl::card_name,
                110_299,
                player,
            );
            let sources = (0..259)
                .map(|_| put(&mut state, player, "Forest", Zone::Battlefield))
                .collect::<Vec<_>>();
            let before = state.clone();
            let pips = [Pip::Colored(ManaColor::G); 3];
            let paid = plan_spell_mana_total_v1(&pips, 256, player, &state, false, &[], 0).unwrap();
            assert_eq!(
                paid.taps,
                sources
                    .iter()
                    .map(|&id| (id, ManaColor::G))
                    .collect::<Vec<_>>()
            );
            assert_eq!(paid.pool_used, [0; 6]);
            assert_eq!(paid.surplus, [0; 6]);
            assert_eq!(paid.life_paid, 0);
            for x in [257, 258, 259, 32768, 65535, u32::MAX] {
                assert!(
                    plan_spell_mana_total_v1(&pips, x, player, &state, false, &[], 0).is_none(),
                    "X={x}"
                );
            }
            // A Phyrexian pip can use life while all259 Forests pay generic.
            // Treating every pip as a mana requirement would reject this.
            let paid = plan_spell_mana_total_v1(
                &[Pip::Phyrexian(ManaColor::G)],
                259,
                player,
                &state,
                false,
                &[],
                0,
            )
            .unwrap();
            assert_eq!(
                paid.taps,
                sources
                    .iter()
                    .map(|&id| (id, ManaColor::G))
                    .collect::<Vec<_>>()
            );
            assert_eq!(paid.life_paid, 2);
            assert_eq!(paid.pool_used, [0; 6]);
            assert_eq!(paid.surplus, [0; 6]);
            assert_eq!(state, before);
        }
    }

    #[test]
    fn a_multi_yield_source_pays_several_pips_with_one_tap() {
        let mut tower = src(0, &[ManaColor::C]);
        tower.yield_per_tap = 3;
        let cost = Cost {
            pips: &[],
            generic: 3,
            x_count: 0,
        };
        let plan = solve(&cost, 0, [0; 6], &[tower]).expect("payable");
        assert_eq!(plan.taps.len(), 1);
        assert_eq!(plan.surplus, [0; 6]);
        assert_eq!(plan.tap_amount(ObjectId(0)), 3);
        assert_eq!(plan.spent_from_taps(), 3);
    }

    #[test]
    fn multi_mana_taps_split_direct_spend_from_pip_credits() {
        for color in ManaColor::ALL {
            for produced in 1..=8 {
                let mut source = src(42, &[color]);
                source.yield_per_tap = produced;
                for generic in 1..=produced {
                    let cost = Cost {
                        generic,
                        ..Cost::zero()
                    };
                    let plan = solve(&cost, 0, [0; 6], std::slice::from_ref(&source)).unwrap();
                    assert_eq!(plan.taps, [(source.id, color)]);
                    assert_eq!(plan.tap_amount(source.id), generic);
                    assert_eq!(plan.spent_from_taps(), usize::from(generic));
                    assert_eq!(plan.surplus[color.pool_index()], produced - generic);
                    assert_eq!(plan.pool_used, [0; 6]);
                }
            }
        }
        let mut source = src(42, &[ManaColor::C]);
        source.yield_per_tap = 3;
        let cost = Cost {
            pips: &[Pip::Colored(ManaColor::C)],
            generic: 2,
            x_count: 0,
        };
        let plan = solve(&cost, 0, [0; 6], std::slice::from_ref(&source)).unwrap();
        assert_eq!(plan.tap_amount(source.id), 1);
        assert_eq!(plan.spent_from_taps(), 1);
        assert_eq!(plan.surplus[ManaColor::C.pool_index()], 2);
        assert_eq!(plan.pool_used[ManaColor::C.pool_index()], 2);
    }

    #[test]
    fn wide_debits_charge_only_spent_credits_to_the_physical_sources_in_tap_order() {
        let color = ManaColor::U;
        let blue = color.pool_index();
        // Token 0 is the unused Convoke alternative for the first land.
        let choices = SpellSourceChoicesV1 {
            aliases: vec![ObjectId(42), ObjectId(42), ObjectId(17)],
            convoke: vec![true, false, false],
            require_convoke: false,
        };
        let mut sources = [src(0, &[color]), src(1, &[color]), src(2, &[color])];
        sources[1].yield_per_tap = 2;
        sources[2].yield_per_tap = 3;
        let mut pool = FloatingPool::ordinary([0; 6]);
        pool.available[blue] = 256;
        pool.eligible.push((4, color));
        for kept in 0..=2u8 {
            let mut plan = PaymentPlan {
                taps: vec![(ObjectId(1), color), (ObjectId(2), color)],
                ..PaymentPlan::default()
            };
            plan.surplus[blue] = 3;
            let mut remaining = [0; 6];
            remaining[blue] = u32::from(kept);
            pool.record_spending(remaining, &mut plan, &sources, Some(&choices))
                .unwrap();
            assert_eq!(plan.restricted_pool_used, [4]);
            assert_eq!(plan.pool_used[blue], 255);
            assert_eq!(plan.tap_amount(ObjectId(42)), 2);
            assert_eq!(plan.tap_amount(ObjectId(17)), 3 - kept);
            assert_eq!(plan.surplus[blue], kept);
            assert_eq!(plan.spent_from_taps(), usize::from(5 - kept));
        }
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn direct_nonspell_payment_can_spend_both_mine_units_at_the_byte_limit() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::Zone;
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(player);
            let mine = put(&mut state, player, "Urza's Mine", Zone::Battlefield);
            for name in ["Urza's Tower", "Urza's Power Plant"] {
                let land = put(&mut state, player, name, Zone::Battlefield);
                state.objects.get_mut(land).tapped = true;
            }
            state.players[player.index()].mana_pool[ManaColor::C.pool_index()] = 254;
            let cost = Cost {
                pips: &[],
                generic: 1,
                x_count: 1,
            };
            let plan = can_pay(&cost, 255, player, &state).unwrap();
            assert_eq!(plan.taps, [(mine, ManaColor::C)]);
            assert_eq!(plan.tap_amount(mine), 2);
            assert_eq!(crate::engine::pay_plan(&mut state, player, &plan), 256);
            assert!(state.objects.get(mine).tapped);
            assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
        }
    }

    /// What `quote` finds, with the payer sets and symbol steps that its
    /// last resort used.
    #[cfg(feature = "eternal-fixtures")]
    fn with_extra_work<T>(quote: impl FnOnce() -> T) -> (T, (u32, u32)) {
        let (found, [_, payer_sets, symbol_steps]) = count_work(quote);
        (found, (payer_sets, symbol_steps))
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1413_quotes_without_a_full_pool_do_no_extra_work() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::Zone;
        use ManaColor::{B, G, U, W};
        let figure = Cost {
            pips: &[Pip::Hybrid(G, W); 3],
            generic: 3,
            x_count: 0,
        };
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(player);
            for name in ["Zirda, the Dawnwaker", "Basalt Monolith"] {
                put(&mut state, player, name, Zone::Battlefield);
            }
            let source = put(&mut state, player, "Figure of Fable", Zone::Battlefield);
            for name in ["Island", "Swamp", "Tolarian Academy", "Island"] {
                put(&mut state, player, name, Zone::Battlefield);
            }
            // No permanent here makes green or white. Blue and black are
            // payable, but the ordinary board has too little mana for ten.
            let payable = Cost {
                pips: &[Pip::Colored(B), Pip::Colored(U)],
                generic: 1,
                x_count: 0,
            };
            let too_large = Cost {
                generic: 10,
                ..payable
            };
            for colorless in [0, 250, 255] {
                state.players[player.index()].mana_pool = [0, 0, 0, 0, 0, colorless];
                for (cost, paid) in [
                    (&figure, false),
                    (&payable, true),
                    (&too_large, colorless != 0),
                ] {
                    let (found, work) = with_extra_work(|| {
                        [
                            can_pay(cost, 0, player, &state),
                            can_pay_owned(cost.pips, cost.generic, player, &state),
                            can_pay_spell(cost, 0, player, &state, false),
                            can_pay_combined_spell(&[cost], 0, player, &state, false),
                            plan_activation_mana_v1(cost, 0, player, &state, source, &[]),
                        ]
                        .map(|plan| plan.is_some())
                    });
                    assert_eq!(found, [paid; 5], "{cost:?} with {colorless} colorless");
                    assert_eq!(work, (0, 0), "{cost:?} with {colorless} colorless");
                }
            }
        }
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1413_extra_work_stops_at_its_limits() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::{ObjectLinkV4, Zone};
        use ManaColor::{B, G, R, U, W};
        for player in [PlayerId::P0, PlayerId::P1] {
            // Eighteen Swamps, each with different triggers that add three to
            // five green. Any two of them add at least six.
            let mut state = ready_state_for(player);
            // Utopia Sprawl enchants a Forest.
            put(
                &mut state,
                player.opponent(),
                "Yavimaya, Cradle of Growth",
                Zone::Battlefield,
            );
            let mut swamps = Vec::new();
            for growths in 3..=5 {
                for sprawls in [&[][..], &[W], &[U], &[B], &[R], &[W, U]] {
                    let swamp = put(&mut state, player, "Swamp", Zone::Battlefield);
                    let host = ObjectLinkV4 {
                        object: swamp,
                        zone_change_count: 0,
                    };
                    let auras =
                        std::iter::repeat_n(None, growths).chain(sprawls.iter().copied().map(Some));
                    for color in auras {
                        let name = match color {
                            None => "Wild Growth",
                            Some(_) => "Utopia Sprawl",
                        };
                        let aura = put(&mut state, player, name, Zone::Battlefield);
                        let link = &mut state.objects.get_mut(aura).v4;
                        link.attached_to = Some(host);
                        link.chosen_color = color;
                        state.objects.get_mut(swamp).attachments.push(aura);
                    }
                    swamps.push(swamp);
                }
            }
            let two_black = Cost {
                pips: &[Pip::Colored(B); 2],
                ..Cost::zero()
            };
            let quote = |state: &GameState| {
                with_extra_work(|| can_pay_spell(&two_black, 0, player, state, false))
            };
            state.players[player.index()].mana_pool = [0, 0, 0, 0, 249, 0];
            let (plan, work) = quote(&state);
            assert_eq!(plan.unwrap().taps, [(swamps[0], B), (swamps[1], B)]);
            assert_eq!(work, (0, 0));
            // One green less room: no pair fits, and there are 153 pairs.
            state.players[player.index()].mana_pool = [0, 0, 0, 0, 250, 0];
            let (plan, (payer_sets, symbol_steps)) = quote(&state);
            assert_eq!(plan, None);
            assert_eq!(payer_sets, 128);
            assert!((1..1_000).contains(&symbol_steps), "{symbol_steps}");

            // Academy makes two blue, or one green with Yavimaya. Sixteen
            // symbols need Academy's green, which leaves nothing for the
            // generic mana. The lands alternate, so few orders are equal.
            let mut state = ready_state_for(player);
            for name in ["Tolarian Academy", "Yavimaya, Cradle of Growth"] {
                put(&mut state, player, name, Zone::Battlefield);
            }
            for _ in 0..7 {
                for name in ["Savannah", "Forest"] {
                    put(&mut state, player, name, Zone::Battlefield);
                }
            }
            for _ in 0..2 {
                put(&mut state, player, "Myr Enforcer", Zone::Battlefield);
            }
            let sixteen = Cost {
                pips: &[Pip::Hybrid(G, W); 16],
                generic: 1,
                x_count: 0,
            };
            let (plan, work) =
                with_extra_work(|| can_pay_spell(&sixteen, 0, player, &state, false));
            assert_eq!(plan, None);
            assert_eq!(work, (0, 16_384));
            let fifteen = Cost {
                pips: &[Pip::Hybrid(G, W); 15],
                ..sixteen
            };
            let (plan, (payer_sets, symbol_steps)) =
                with_extra_work(|| can_pay_spell(&fifteen, 0, player, &state, false));
            assert_eq!(plan.unwrap().taps.len(), 16);
            assert_eq!((payer_sets, symbol_steps), (0, 0));
        }
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1413_an_unpaid_cost_with_academys_green_is_tried_once_more() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::Zone;
        use ManaColor::G;
        for player in [PlayerId::P0, PlayerId::P1] {
            // Academy makes two blue, or one green with Yavimaya.
            let mut state = ready_state_for(player);
            let [academy, yavimaya, myr, _] = [
                "Tolarian Academy",
                "Yavimaya, Cradle of Growth",
                "Myr Enforcer",
                "Myr Enforcer",
            ]
            .map(|name| put(&mut state, player, name, Zone::Battlefield));
            let count = |quote: &dyn Fn() -> Option<PaymentPlan>| {
                let runs = std::cell::Cell::new(0u32);
                let (plan, work) = with_extra_work(|| {
                    let counted = || {
                        runs.set(runs.get() + 1);
                        quote()
                    };
                    or_last_resort(counted, Option::is_some)
                });
                (plan.map(|plan| plan.taps), runs.get(), work)
            };
            // Both lands must make green, so no generic mana is payable. The
            // last try takes three steps to find that Academy's second mana
            // is missing. Its one replay tries both orders of the lands in
            // five steps, or stops at the first if the total is too large.
            for (generic, runs, symbol_steps) in [(0, 1, 0), (1, 2, 8), (2, 2, 4)] {
                let cost = Cost {
                    pips: &[Pip::Colored(G); 2],
                    generic,
                    x_count: 0,
                };
                let taps = (generic == 0).then(|| vec![(academy, G), (yavimaya, G)]);
                let spell = || can_pay_spell(&cost, 0, player, &state, false);
                let activation = || plan_activation_mana_v1(&cost, 0, player, &state, myr, &[]);
                let expected = (taps.clone(), runs, (0, symbol_steps));
                assert_eq!(count(&spell), expected, "spell with {generic} generic");
                assert_eq!(count(&activation), expected, "ability with {generic}");
                // The search for a whole spell already tries every order.
                let whole = || can_pay_combined_spell(&[&cost], 0, player, &state, false);
                assert_eq!(count(&whole), (taps, 1, (0, 0)), "whole with {generic}");
            }
        }
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1413_an_impossible_total_or_color_is_refused_at_once() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::{ObjectLinkV4, Zone};
        use ManaColor::{G, U};
        const BLUE: &[Pip] = &[Pip::Colored(U); 21];
        for player in [PlayerId::P0, PlayerId::P1] {
            for islands in [6u8, 18] {
                let count = usize::from(islands);
                let steps = u32::from(islands);
                // Academy makes three blue and one green for each Wild Growth.
                // With 254 Growths there is room for one more green, and with
                // 256 there is never room.
                for (growths, blue, generic, paid, expected) in [
                    // All mana is needed, so the green is spent.
                    (254, count + 3, 20, true, steps + 4),
                    // Two green stay in the pool. The usual search finds that
                    // payment, tries to spend more green, and then sees that
                    // the Islands alone are one blue short.
                    (254, count + 1, 18, false, 2 * (steps + 2) + 1),
                    // The Islands and the pool are one mana short.
                    (256, count, 21, false, steps + 2),
                ] {
                    let mut state = ready_state_for(player);
                    let mut taps = (0..islands)
                        .map(|_| (put(&mut state, player, "Island", Zone::Battlefield), U))
                        .collect::<Vec<_>>();
                    let academy = put(&mut state, player, "Tolarian Academy", Zone::Battlefield);
                    taps.push((academy, U));
                    for _ in 0..3 {
                        put(&mut state, player, "Myr Enforcer", Zone::Battlefield);
                    }
                    for _ in 0..growths {
                        let growth = put(&mut state, player, "Wild Growth", Zone::Battlefield);
                        state.objects.get_mut(growth).v4.attached_to = Some(ObjectLinkV4 {
                            object: academy,
                            zone_change_count: 0,
                        });
                        state.objects.get_mut(academy).attachments.push(growth);
                    }
                    state.players[player.index()].mana_pool[G.pool_index()] = 20;
                    let cost = Cost {
                        pips: &BLUE[..blue],
                        generic,
                        x_count: 0,
                    };
                    let (plan, [usual, ..]) =
                        count_work(|| can_pay_combined_spell(&[&cost], 0, player, &state, false));
                    assert_eq!(plan.map(|plan| plan.taps), paid.then_some(taps));
                    assert_eq!(
                        usual, expected,
                        "{islands} Islands, {blue} blue, {generic} generic"
                    );
                }
            }
        }
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue1413_equal_lands_are_tried_once_for_each_symbol() {
        use ManaColor::{G, U};
        const BLUE: &[Pip] = &[Pip::Colored(U); 19];
        for islands in [6u32, 18] {
            // The last land makes five green or one blue. Every symbol needs
            // its blue, and then the generic mana is three short.
            let mut sources = (0..islands).map(|id| src(id, &[U])).collect::<Vec<_>>();
            let mut cradle = src(islands, &[G, U]);
            cradle.yield_per_tap = 5;
            cradle.granted_colors = 1 << U.pool_index();
            sources.push(cradle);
            let (paid, [usual, ..]) = count_work(|| {
                solve_pips_with_life_budget_v1(
                    &BLUE[..sources.len()],
                    0,
                    &sources,
                    &mut vec![false; sources.len()],
                    &mut [0, 0, 0, 0, 15, 0],
                    &mut PaymentPlan::default(),
                    0,
                    Some(18),
                    None,
                )
            });
            assert!(!paid);
            // For each symbol, the last land or one of the equal Islands.
            assert_eq!(usual, 2 + islands * (islands + 1) / 2 + 2 * islands);
        }
    }

    #[test]
    fn unspent_multi_yield_mana_is_recorded_as_surplus() {
        let mut tower = src(0, &[ManaColor::C]);
        tower.yield_per_tap = 3;
        let cost = Cost {
            pips: &[],
            generic: 1,
            x_count: 0,
        };
        let plan = solve(&cost, 0, [0; 6], &[tower]).expect("payable");
        assert_eq!(plan.taps.len(), 1);
        assert_eq!(plan.surplus[ManaColor::C.pool_index()], 2);
    }

    #[cfg(feature = "popular-202612-fixtures")]
    #[test]
    fn solve_separates_a_tablet_credit_from_the_floating_pool() {
        let red = ManaColor::R;
        let mut tablet = src(9, &[red]);
        tablet.yield_per_tap = 2;
        tablet.tablet_double = true;
        for generic in [0, 1] {
            let cost = Cost {
                pips: &[Pip::Colored(ManaColor::R)],
                generic,
                x_count: 0,
            };
            let plan = solve(&cost, 0, [0; 6], std::slice::from_ref(&tablet)).unwrap();
            assert_eq!(plan.taps, [(tablet.id, red)]);
            assert_eq!(plan.pool_used, [0; 6]);
            assert_eq!(plan.surplus[red.pool_index()], 1 - generic);
            assert_eq!(plan.spent_from_taps(), 1 + usize::from(generic));
            assert_eq!(plan.tablet_surplus.contains(&tablet.id), generic == 0);
            assert_eq!(plan.tap_amount(tablet.id), 1 + generic);
        }
    }

    #[cfg(feature = "popular-202612-fixtures")]
    #[test]
    fn convoke_binds_unspent_red_to_the_second_tablet() {
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::state::Zone;
        let mut state = ready_state();
        let player = PlayerId::P0;
        let first = put(&mut state, player, "Tablet of Discovery", Zone::Battlefield);
        let second = put(&mut state, player, "Tablet of Discovery", Zone::Battlefield);
        let elf = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
        let red = ManaColor::R;
        state.players[0].mana_pool[red.pool_index()] = 1;
        // The pips spend the floating red and both units from the first
        // Tablet. The Elf and the second Tablet pay the generic remainder.
        for generic in [2, 3] {
            let (plan, convoked) = plan_spell_mana_total_with_convoke_subtypes_with_grant_v72(
                &[Pip::Colored(red); 3],
                generic,
                player,
                &state,
                false,
                &[],
                0,
                false,
                &[],
                false,
                None,
                false,
                false,
                false,
                false,
                true,
                true,
            )
            .unwrap();
            assert_eq!(convoked, [elf]);
            assert_eq!(plan.taps, [(first, red), (second, red)]);
            assert_eq!(plan.pool_used[red.pool_index()], 1);
            if generic == 2 {
                assert_eq!(plan.extra_spent, [(first, 1)]);
                assert_eq!(plan.tablet_surplus, [second]);
            } else {
                assert_eq!(plan.extra_spent, [(first, 1), (second, 1)]);
                assert!(plan.tablet_surplus.is_empty());
            }
        }
    }

    #[test]
    fn simple_same_color_cost_is_satisfied() {
        let cost = Cost {
            pips: &[Pip::Colored(ManaColor::R)],
            generic: 0,
            x_count: 0,
        };
        let sources = vec![src(0, &[ManaColor::R])];
        let plan = solve(&cost, 0, [0; 6], &sources).expect("should pay");
        assert_eq!(plan.taps, vec![(ObjectId(0), ManaColor::R)]);
    }

    #[test]
    fn insufficient_mana_returns_none() {
        let cost = Cost {
            pips: &[Pip::Colored(ManaColor::R), Pip::Colored(ManaColor::R)],
            generic: 0,
            x_count: 0,
        };
        let sources = vec![src(0, &[ManaColor::R])];
        assert_eq!(solve(&cost, 0, [0; 6], &sources), None);
    }

    #[test]
    fn generic_paid_by_leftover_any_color_source() {
        let cost = Cost {
            pips: &[Pip::Colored(ManaColor::R)],
            generic: 1,
            x_count: 0,
        };
        let sources = vec![src(0, &[ManaColor::R]), src(1, &[ManaColor::G])];
        let plan = solve(&cost, 0, [0; 6], &sources).expect("should pay");
        assert_eq!(plan.taps.len(), 2);
    }

    #[test]
    fn generic_pool_payment_matches_xmage_and_preserves_red_before_green() {
        let cost = Cost {
            pips: &[Pip::Colored(ManaColor::R)],
            generic: 2,
            x_count: 0,
        };
        let mut pool = [0u8; 6];
        pool[ManaColor::R.pool_index()] = 3;
        pool[ManaColor::G.pool_index()] = 1;

        let plan = solve(&cost, 0, pool, &[]).expect("R3 G1 pays {2}{R}");
        assert_eq!(plan.pool_used[ManaColor::R.pool_index()], 2);
        assert_eq!(plan.pool_used[ManaColor::G.pool_index()], 1);
    }

    #[test]
    fn pool_mana_is_used_before_tapping_new_sources() {
        let cost = Cost {
            pips: &[Pip::Colored(ManaColor::R)],
            generic: 0,
            x_count: 0,
        };
        let mut pool = [0u8; 6];
        pool[ManaColor::R.pool_index()] = 1;
        let sources = vec![src(0, &[ManaColor::R])];
        let plan = solve(&cost, 0, pool, &sources).expect("should pay");
        assert!(
            plan.taps.is_empty(),
            "should have used pool mana, not tapped a source"
        );
        assert_eq!(plan.pool_used[ManaColor::R.pool_index()], 1);
    }

    #[test]
    fn hybrid_pip_can_be_paid_by_either_color() {
        let cost = Cost {
            pips: &[Pip::Hybrid(ManaColor::R, ManaColor::G)],
            generic: 0,
            x_count: 0,
        };
        let sources = vec![src(0, &[ManaColor::G])];
        let plan = solve(&cost, 0, [0; 6], &sources).expect("should pay via G");
        assert_eq!(plan.taps, vec![(ObjectId(0), ManaColor::G)]);
    }

    #[test]
    fn phyrexian_pip_can_be_paid_with_life() {
        let cost = Cost {
            pips: &[Pip::Phyrexian(ManaColor::B)],
            generic: 0,
            x_count: 0,
        };
        let plan = solve(&cost, 0, [0; 6], &[]).expect("should pay via life");
        assert_eq!(plan.life_paid, 2);
        assert!(plan.taps.is_empty());
    }

    #[test]
    fn direct_phyrexian_shortfall_keeps_generic_and_extra_life_in_one_budget() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::Zone;
        use ManaColor::R;

        let cost = Cost {
            pips: &[Pip::Phyrexian(R)],
            generic: 1,
            ..Cost::zero()
        };
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(player);
            let source = put(&mut state, player, "Island", Zone::Battlefield);
            state.objects.get_mut(source).tapped = true;
            for (red, life) in [(1, 1), (1, 2), (1, 3), (2, 3)] {
                let pool = [0, 0, 0, red, 0, 0];
                state.players[player.index()].mana_pool = pool;
                state.players[player.index()].life = life;
                let before = state.clone();
                let expected = (red == 2 || life >= 2).then_some(PaymentPlan {
                    pool_used: pool,
                    life_paid: if red == 1 { 2 } else { 0 },
                    ..Default::default()
                });
                assert_eq!(can_pay_spell(&cost, 0, player, &state, false), expected);
                assert_eq!(
                    can_pay_combined_spell(&[&cost], 0, player, &state, false),
                    expected
                );
                assert_eq!(
                    plan_activation_mana_v1(&cost, 0, player, &state, source, &[source]),
                    expected
                );
                assert_eq!(
                    plan_spell_mana_total_v1(cost.pips, 1, player, &state, false, &[], 1),
                    expected.clone().filter(|plan| plan.life_paid < life)
                );
                // Resolution first quotes the ordinary inventory. Its next
                // pass may add a one-shot source instead of spending life.
                let other = expected.filter(|plan| plan.life_paid == 0);
                assert_eq!(can_pay(&cost, 0, player, &state), other);
                assert_eq!(can_pay_owned(cost.pips, 1, player, &state), other);
                assert_eq!(solve(&cost, 0, pool, &[]), other);
                assert_eq!(state, before);
            }
        }
    }

    #[test]
    fn direct_wide_x_requires_life_before_assigning_the_three_green_pips() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::Zone;
        use ManaColor::G;

        let cost = Cost {
            pips: &[
                Pip::Phyrexian(G),
                Pip::Colored(G),
                Pip::Colored(G),
                Pip::Colored(G),
            ],
            generic: 1,
            x_count: 1,
        };
        let player = PlayerId::P0;
        let mut state = ready_state_for(player);
        state.players[player.index()].life = 2;
        let taps = (0..259)
            .map(|_| (put(&mut state, player, "Forest", Zone::Battlefield), G))
            .collect::<Vec<_>>();
        // At X=254 the first plan fits. At X=255 every land is needed
        // for GGG and the 256 generic, so the first pip must cost life.
        for (x, life_paid) in [(254, 0), (255, 2)] {
            let plan = can_pay_spell(&cost, x, player, &state, false).unwrap();
            assert_eq!(plan.taps, taps);
            assert_eq!(plan.life_paid, life_paid);
            assert_eq!(plan.pool_used, [0; 6]);
            assert_eq!(plan.surplus, [0; 6]);
        }
        assert_eq!(
            plan_activation_mana_v1(&cost, 255, player, &state, taps[0].0, &[taps[0].0]),
            None
        );
    }

    #[test]
    fn single_pip_recovery_visits_separated_grants_at_most_twice() {
        let check = |yields: &[(u8, Option<u8>)], generic, floating, expected: Option<usize>| {
            let visits = std::cell::Cell::new(0usize);
            let counted = yields
                .iter()
                .copied()
                .inspect(|_| visits.set(visits.get() + 1));
            assert_eq!(
                first_payer_preserving_generic(generic, &floating, counted),
                expected
            );
            assert_eq!(
                visits.get(),
                yields.len() + expected.map_or(yields.len(), |i| i + 1)
            );
        };
        for count in [6, 258] {
            // A three-mana land, an unrelated payer, a removed source,
            // a two-mana land and another unrelated payer. Both grants
            // produce one. No two equivalent payers are adjacent.
            let mut yields = Vec::new();
            for _ in 0..count {
                yields.extend([(3, Some(1)), (1, None), (0, None), (2, Some(1)), (1, None)]);
            }
            let capacity = count * 7;
            check(&yields, capacity - 1, [0; 6], None);
            check(&yields, capacity - 1, [0, 0, 1, 0, 0, 0], Some(3));
            yields.push((1, Some(1)));
            check(&yields, capacity, [0; 6], Some(yields.len() - 1));
        }
    }

    #[test]
    fn ordinary_shortfalls_without_a_lost_yield_do_not_replay() {
        use ManaColor::{G, U};
        let mut sources = vec![src(0, &[G]), src(1, &[U, G])];
        sources[1].yield_per_tap = 3;
        for pips in [
            &[Pip::Colored(G)][..],
            &[Pip::Colored(U)],
            &[Pip::Hybrid(U, G)],
            &[Pip::Colored(G), Pip::Colored(G)],
        ] {
            let retry = std::cell::Cell::new(false);
            assert_eq!(
                solve_with_policy(
                    pips,
                    GenericCost::new(4),
                    &FloatingPool::ordinary([0; 6]),
                    &sources,
                    20,
                    PipManaPolicyV72::Ordinary,
                    PipPass::Direct(&retry),
                ),
                None
            );
            assert!(!retry.get());
        }
    }

    #[test]
    fn direct_replay_visits_each_run_of_unused_payers_once_per_pip() {
        use ManaColor::{G, W};
        let pips = [
            Pip::Phyrexian(G),
            Pip::Colored(G),
            Pip::Colored(G),
            Pip::Colored(G),
            Pip::Colored(W),
        ];
        let replay = |sources: &[ManaSource], generic| {
            let visits = std::cell::Cell::new(0);
            let plan = solve_with_policy(
                &pips,
                GenericCost {
                    replay_visits: Some(&visits),
                    ..GenericCost::new(generic)
                },
                &FloatingPool::ordinary([0; 6]),
                sources,
                2,
                PipManaPolicyV72::Ordinary,
                PipPass::WithGeneric,
            );
            (plan, visits.get())
        };
        for count in [6, 12] {
            let mut sources = (1..=count).map(|id| src(id, &[G])).collect::<Vec<_>>();
            // No white. Check the root and four levels each for the
            // mana and life branches, regardless of the run length.
            assert_eq!(replay(&sources, count - 5), (None, 9));

            // A dual land first must survive all four green symbols.
            // At depth d there are d ways to have used it and one to
            // have saved it. Only that last path reaches the paid leaf.
            sources.insert(0, src(0, &[G, W]));
            let (plan, visits) = replay(&sources, count - 4);
            assert_eq!(visits, 1 + 2 + 3 + 4 + 5 + 1);
            let mut taps = (1..=count).map(|id| (ObjectId(id), G)).collect::<Vec<_>>();
            taps.insert(4, (ObjectId(0), W));
            assert_eq!(
                plan,
                Some(PaymentPlan {
                    taps,
                    ..Default::default()
                })
            );
        }
    }

    #[test]
    fn direct_phyrexian_shortfall_respects_prior_life_and_reserved_sources() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::Zone;
        use ManaColor::{R, U};

        let cost = Cost {
            pips: &[Pip::Phyrexian(U), Pip::PhyrexianAnyColor(R)],
            x_count: 1,
            ..Cost::zero()
        };
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(player);
            let mountain = put(&mut state, player, "Mountain", Zone::Battlefield);
            let island = put(&mut state, player, "Island", Zone::Battlefield);
            for life in [3, 4] {
                state.players[player.index()].life = life;
                let before = state.clone();
                // The first pip already needs two life without the Island.
                // Paying the second with life would leave the Mountain for X.
                let expected = (life == 4).then_some(PaymentPlan {
                    life_paid: 4,
                    taps: vec![(mountain, R)],
                    ..Default::default()
                });
                assert_eq!(
                    plan_activation_mana_v1(&cost, 1, player, &state, island, &[island]),
                    expected
                );
                assert_eq!(
                    plan_spell_mana_total_v1(cost.pips, 1, player, &state, false, &[island], 0),
                    expected
                );
                // With the Island available the first pip takes U, then
                // the Mountain pays generic. Keep this physical tap order.
                let payable = Some(PaymentPlan {
                    life_paid: 2,
                    taps: vec![(island, U), (mountain, R)],
                    ..Default::default()
                });
                assert_eq!(can_pay_spell(&cost, 1, player, &state, false), payable);
                assert_eq!(
                    can_pay_combined_spell(&[&cost], 1, player, &state, false),
                    payable
                );
                assert_eq!(
                    plan_activation_mana_v1(&cost, 1, player, &state, island, &[]),
                    payable
                );
                assert_eq!(can_pay_spell(&cost, 255, player, &state, false), None);
                assert_eq!(state, before);
            }
        }
    }

    #[test]
    fn spell_and_activation_backtrack_hybrid_mana_within_the_phyrexian_life_budget() {
        use crate::policy_observation_v6::tests::{put, ready_state_for};
        use crate::state::Zone;
        use ManaColor::{R, U, W};

        let cost = Cost {
            pips: &[Pip::Hybrid(U, R), Pip::Phyrexian(U), Pip::Phyrexian(W)],
            ..Cost::zero()
        };
        let pool = [0, 1, 0, 1, 0, 0];
        let first = PaymentPlan {
            pool_used: [0, 1, 0, 0, 0, 0],
            life_paid: 4,
            ..Default::default()
        };
        assert_eq!(solve(&cost, 0, pool, &[]).unwrap(), first);
        for player in [PlayerId::P0, PlayerId::P1] {
            let mut state = ready_state_for(player);
            let source = put(&mut state, player, "Island", Zone::Battlefield);
            state.objects.get_mut(source).tapped = true;
            state.players[player.index()].mana_pool = pool;
            for life in [1, 2, 3, 4] {
                state.players[player.index()].life = life;
                // Only white has to cost life. Revisit the hybrid pip to
                // keep blue for the second pip when four life is too much.
                let expected = match life {
                    1 => None,
                    2 | 3 => Some(PaymentPlan {
                        pool_used: pool,
                        life_paid: 2,
                        ..Default::default()
                    }),
                    _ => Some(first.clone()),
                };
                assert_eq!(can_pay_spell(&cost, 0, player, &state, false), expected);
                assert_eq!(
                    can_pay_combined_spell(&[&cost], 0, player, &state, false),
                    expected
                );
                assert_eq!(
                    plan_activation_mana_v1(&cost, 0, player, &state, source, &[source]),
                    expected
                );
                // The noncast planner checks life only after choosing its pips.
                assert_eq!(
                    can_pay(&cost, 0, player, &state),
                    (life == 4).then(|| first.clone())
                );
            }
        }
    }

    /// The scenario greedy gets wrong: pip 0 (W) is satisfiable by either
    /// source; pip 1 (U) is satisfiable ONLY by the dual. A first-fit
    /// greedy that considers sources in declaration order [dual, w_only]
    /// assigns the dual to the W pip (since it's tried first and can
    /// produce W), stranding the U pip. Exact backtracking must retry with
    /// w_only for the W pip, freeing the dual for U.
    #[test]
    fn backtracking_is_required_for_modal_sources() {
        let cost = Cost {
            pips: &[Pip::Colored(ManaColor::W), Pip::Colored(ManaColor::U)],
            generic: 0,
            x_count: 0,
        };
        let dual = src(0, &[ManaColor::W, ManaColor::U]);
        let w_only = src(1, &[ManaColor::W]);
        let sources = vec![dual, w_only];

        let plan = solve(&cost, 0, [0; 6], &sources).expect("a valid assignment exists");
        let paid_colors: Vec<ManaColor> = plan.taps.iter().map(|(_, c)| *c).collect();
        assert!(paid_colors.contains(&ManaColor::W));
        assert!(paid_colors.contains(&ManaColor::U));
        // The dual (id 0) must have been the one to pay U, since w_only
        // (id 1) cannot.
        assert!(plan.taps.contains(&(ObjectId(0), ManaColor::U)));
    }

    #[test]
    fn x_cost_adds_to_generic_requirement() {
        let cost = Cost {
            pips: &[],
            generic: 0,
            x_count: 1,
        };
        let sources = vec![src(0, &[ManaColor::R]), src(1, &[ManaColor::R])];
        assert!(solve(&cost, 2, [0; 6], &sources).is_some());
        assert!(solve(&cost, 3, [0; 6], &sources).is_none());
    }

    #[test]
    fn repeated_x_symbols_each_add_the_chosen_value() {
        let cost = Cost {
            pips: &[],
            generic: 1,
            x_count: 2,
        };
        let sources = (0..5)
            .map(|id| src(id, &[ManaColor::R]))
            .collect::<Vec<_>>();
        assert!(solve(&cost, 2, [0; 6], &sources).is_some());
        assert!(solve(&cost, 3, [0; 6], &sources).is_none());
    }

    #[test]
    fn spell_total_generic_modifiers_include_kicker_and_x_before_one_floor() {
        let forest = crate::card_def::card_id_by_name("Forest").unwrap();
        let mut state = GameState::new_from_libraries(&[forest], &[forest], |_| "Forest".into(), 1);
        let base = Cost {
            pips: &[Pip::Colored(ManaColor::U)],
            generic: 0,
            x_count: 2,
        };
        let kicker = Cost {
            pips: &[Pip::Colored(ManaColor::R)],
            generic: 4,
            x_count: 0,
        };
        for (x, increase, reduction, needed) in
            [(0, 0, 1, 3), (2, 0, 1, 7), (2, 3, 5, 6), (0, 2, 9, 0)]
        {
            state.players[0].mana_pool = [0, 1, 0, 1, 0, needed];
            let payment = can_pay_combined_spell_with_generic_modifiers_v1(
                &[&base, &kicker],
                x,
                PlayerId::P0,
                &state,
                false,
                increase,
                reduction,
            )
            .expect("complete selected cost should be exactly payable");
            assert_eq!(payment.pool_used, state.players[0].mana_pool);
            if needed > 0 {
                state.players[0].mana_pool[5] -= 1;
                assert!(can_pay_combined_spell_with_generic_modifiers_v1(
                    &[&base, &kicker],
                    x,
                    PlayerId::P0,
                    &state,
                    false,
                    increase,
                    reduction,
                )
                .is_none());
            }
            // Generic reduction cannot replace either colored requirement.
            state.players[0].mana_pool = [0, 0, 0, 1, 0, 255];
            assert!(can_pay_combined_spell_with_generic_modifiers_v1(
                &[&base, &kicker],
                x,
                PlayerId::P0,
                &state,
                false,
                increase,
                reduction,
            )
            .is_none());
        }
    }

    #[test]
    fn spell_total_generic_modifiers_do_not_truncate_large_combined_costs() {
        let forest = crate::card_def::card_id_by_name("Forest").unwrap();
        let mut state = GameState::new_from_libraries(&[forest], &[forest], |_| "Forest".into(), 2);
        state.players[0].mana_pool[5] = 254;
        let cost = Cost {
            pips: &[],
            generic: 255,
            x_count: 0,
        };
        let payment = can_pay_combined_spell_with_generic_modifiers_v1(
            &[&cost, &cost],
            0,
            PlayerId::P0,
            &state,
            false,
            0,
            256,
        )
        .expect("510 minus256 generic needs254");
        assert_eq!(payment.pool_used[5], 254);
        assert!(can_pay_combined_spell_with_generic_modifiers_v1(
            &[&cost, &cost],
            0,
            PlayerId::P0,
            &state,
            false,
            0,
            255,
        )
        .is_none());
    }

    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn ready_convoke_elf() -> (GameState, ObjectId) {
        let elf = crate::card_def::card_id_by_name("Llanowar Elves").unwrap();
        let forest = crate::card_def::card_id_by_name("Forest").unwrap();
        let mut state = GameState::new_from_libraries(&[elf], &[forest], |_| "card".into(), 946);
        let object = state.draw_card(PlayerId::P0).unwrap();
        assert!(state.move_hand_to_battlefield(PlayerId::P0, object));
        (state, object)
    }

    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn convoke_can_pay_one_of_several_colored_pips_with_a_summoning_sick_creature() {
        let (mut state, elf) = ready_convoke_elf();
        assert!(state.objects.get(elf).summoning_sick);
        state.players[0].mana_pool[4] = 1;
        let pips = [Pip::Colored(ManaColor::G), Pip::Colored(ManaColor::G)];
        let (plan, convoked) =
            plan_spell_mana_total_with_convoke_v1(&pips, 0, PlayerId::P0, &state, false, &[], 0)
                .unwrap();
        assert_eq!(convoked, vec![elf]);
        assert!(plan.taps.is_empty());
        assert_eq!(plan.pool_used[4], 1);
        assert!(!state.objects.get(elf).tapped);
        assert_eq!(state.players[0].mana_pool[4], 1);
    }

    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn convoke_uses_live_witness_colors_and_ignores_a_stale_attachment() {
        let (mut state, elf) = ready_convoke_elf();
        let witness = crate::card_def::card_id_by_name("Witness Protection").unwrap();
        let mut aura = state.objects.get(elf).clone();
        aura.card_def = witness;
        aura.name = "Witness Protection".into();
        aura.v4 = crate::state::ObjectStateV4::from_card_def(witness);
        aura.v4.attached_to = Some(crate::state::ObjectLinkV4 {
            object: elf,
            zone_change_count: state.objects.get(elf).zone_change_count,
        });
        let aura = state.objects.push(aura);
        state.players[0].battlefield.push(aura);
        state.objects.get_mut(elf).attachments.push(aura);
        let white = [Pip::Colored(ManaColor::W)];
        assert_eq!(
            state.objects.get(elf).v4.effective_color_mask,
            crate::card_def::mana_color_mask(ManaColor::G)
        );
        assert!(
            crate::engine::object_color_mask(&state, elf)
                & crate::card_def::mana_color_mask(ManaColor::W)
                != 0
        );
        let (plan, convoked) =
            plan_spell_mana_total_with_convoke_v1(&white, 0, PlayerId::P0, &state, false, &[], 0)
                .unwrap();
        assert_eq!(convoked, vec![elf]);
        assert!(plan.taps.is_empty());
        state.objects.get_mut(elf).zone_change_count += 1;
        assert!(plan_spell_mana_total_with_convoke_v1(
            &white,
            0,
            PlayerId::P0,
            &state,
            false,
            &[],
            0
        )
        .is_none());
    }

    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn convoke_cannot_tap_one_creature_for_both_mana_and_another_requirement() {
        let (mut state, elf) = ready_convoke_elf();
        state.objects.get_mut(elf).summoning_sick = false;
        assert!(gather_sources(PlayerId::P0, &state)
            .iter()
            .any(|source| source.id == elf));
        let pips = [Pip::Colored(ManaColor::G)];
        assert!(plan_spell_mana_total_with_convoke_v1(
            &pips,
            1,
            PlayerId::P0,
            &state,
            false,
            &[],
            0
        )
        .is_none());
        state.players[0].mana_pool[5] = 1;
        let (plan, convoked) =
            plan_spell_mana_total_with_convoke_v1(&pips, 1, PlayerId::P0, &state, false, &[], 0)
                .unwrap();
        assert_eq!(convoked, vec![elf]);
        assert!(plan.taps.is_empty());
        assert_eq!(plan.pool_used[5], 1);
        assert!(plan_spell_mana_total_with_convoke_v1(
            &pips,
            1,
            PlayerId::P0,
            &state,
            false,
            &[elf],
            0
        )
        .is_none());
    }

    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn colorless_creature_convokes_generic_but_cannot_pay_a_colorless_pip() {
        let (mut state, elf) = ready_convoke_elf();
        state.objects.get_mut(elf).v4.effective_color_mask = 0;
        let (plan, convoked) =
            plan_spell_mana_total_with_convoke_v1(&[], 1, PlayerId::P0, &state, false, &[], 0)
                .unwrap();
        assert_eq!(convoked, vec![elf]);
        assert!(plan.taps.is_empty());
        assert_eq!(plan.pool_used, [0; 6]);
        for color in [ManaColor::C, ManaColor::G] {
            assert!(plan_spell_mana_total_with_convoke_v1(
                &[Pip::Colored(color)],
                0,
                PlayerId::P0,
                &state,
                false,
                &[],
                0
            )
            .is_none());
        }
    }

    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn convoke_alternative_uses_a_creature_even_when_floating_mana_covers_cost() {
        let (mut state, elf) = ready_convoke_elf();
        state.players[0].mana_pool = [0, 0, 0, 0, 1, 1];
        for (pips, generic) in [(&[Pip::Colored(ManaColor::G)][..], 0), (&[][..], 1)] {
            let (plan, convoked) = plan_spell_mana_total_with_convoke_v1(
                pips,
                generic,
                PlayerId::P0,
                &state,
                false,
                &[],
                0,
            )
            .unwrap();
            assert_eq!(convoked, vec![elf]);
            assert_eq!(plan.pool_used, [0; 6]);
            assert!(plan.taps.is_empty());
            assert!(plan_spell_mana_total_with_convoke_v1(
                pips,
                generic,
                PlayerId::P0,
                &state,
                false,
                &[elf],
                0
            )
            .is_none());
        }
        assert!(
            plan_spell_mana_total_with_convoke_v1(&[], 0, PlayerId::P0, &state, false, &[], 0)
                .is_none()
        );
        assert!(!state.objects.get(elf).tapped);
        assert_eq!(state.players[0].mana_pool, [0, 0, 0, 0, 1, 1]);
    }

    #[test]
    fn cavern_uses_a_color_for_a_colorless_symbol_only_with_any_type_permission() {
        // The planner's second token is the physical Cavern. The green
        // convoker must pay the generic cost and cannot supply {C}.
        let sources = [
            src(0, &[ManaColor::G]),
            src(1, &[ManaColor::W, ManaColor::C]),
        ];
        let choices = SpellSourceChoicesV1 {
            aliases: vec![ObjectId(5), ObjectId(6)],
            convoke: vec![true, false],
            require_convoke: true,
        };
        for (policy, color) in [
            (PipManaPolicyV72::Ordinary, ManaColor::C),
            (PipManaPolicyV72::AnyColor, ManaColor::C),
            (PipManaPolicyV72::AnyType, ManaColor::W),
        ] {
            let mut plan = PaymentPlan::default();
            assert!(solve_pips_with_mana_policy_v72(
                &[Pip::Colored(ManaColor::C)],
                0,
                &sources,
                &mut [false; 2],
                &mut [0; 6],
                &mut plan,
                0,
                Some(GenericCost::new(1)),
                Some(&choices),
                policy,
                &[ObjectId(6)],
            ));
            assert_eq!(
                plan.taps,
                [(ObjectId(1), color), (ObjectId(0), ManaColor::G)]
            );
        }
    }

    #[test]
    fn any_type_mana_matching_primitive_preserves_convoke_colors_and_phyrexian_life() {
        let solve = |pips: &[Pip],
                     generic,
                     sources: &[ManaSource],
                     pool: [u8; 6],
                     choices: Option<&SpellSourceChoicesV1>,
                     life,
                     policy| {
            let mut plan = PaymentPlan::default();
            let floating = FloatingPool::ordinary(pool);
            let mut remaining = floating.available;
            let mut used = vec![false; sources.len()];
            if !solve_pips_with_mana_policy_v72(
                pips,
                0,
                sources,
                &mut used,
                &mut remaining,
                &mut plan,
                life,
                Some(GenericCost::new(generic)),
                choices,
                policy,
                &[],
            ) {
                return None;
            }
            floating.record_spending(remaining, &mut plan, sources, choices)?;
            Some(plan)
        };
        let red = [src(0, &[ManaColor::R])];
        assert!(solve(
            &[Pip::Colored(ManaColor::B)],
            0,
            &red,
            [0; 6],
            None,
            0,
            PipManaPolicyV72::Ordinary
        )
        .is_none());
        assert_eq!(
            solve(
                &[Pip::Colored(ManaColor::B)],
                0,
                &red,
                [0; 6],
                None,
                0,
                PipManaPolicyV72::AnyType
            )
            .unwrap()
            .taps,
            vec![(ObjectId(0), ManaColor::R)]
        );
        let mut colorless = [0; 6];
        colorless[ManaColor::C.pool_index()] = 1;
        assert_eq!(
            solve(
                &[Pip::Hybrid(ManaColor::W, ManaColor::U)],
                0,
                &[],
                colorless,
                None,
                0,
                PipManaPolicyV72::AnyType
            )
            .unwrap()
            .pool_used,
            colorless
        );
        let sources = [src(0, &[ManaColor::G]), src(1, &[ManaColor::R])];
        let choices = SpellSourceChoicesV1 {
            aliases: vec![ObjectId(5), ObjectId(6)],
            convoke: vec![true, false],
            require_convoke: true,
        };
        assert!(solve(
            &[Pip::Colored(ManaColor::B)],
            0,
            &sources,
            [0; 6],
            Some(&choices),
            0,
            PipManaPolicyV72::AnyType
        )
        .is_none());
        let paid = solve(
            &[Pip::Colored(ManaColor::B)],
            1,
            &sources,
            [0; 6],
            Some(&choices),
            0,
            PipManaPolicyV72::AnyType,
        )
        .unwrap();
        // The real red mana pays black; the green creature pays generic only.
        assert_eq!(paid.taps[0], (ObjectId(1), ManaColor::R));
        assert_eq!(paid.taps[1], (ObjectId(0), ManaColor::G));
        let paid = solve(
            &[Pip::Phyrexian(ManaColor::B)],
            1,
            &red,
            [0; 6],
            None,
            2,
            PipManaPolicyV72::AnyType,
        )
        .unwrap();
        assert_eq!(paid.life_paid, 2);
        assert_eq!(paid.taps, vec![(ObjectId(0), ManaColor::R)]);
        assert!(solve(
            &[Pip::Phyrexian(ManaColor::B)],
            1,
            &red,
            [0; 6],
            None,
            1,
            PipManaPolicyV72::AnyType
        )
        .is_none());
    }
    #[test]
    fn required_convoke_backtracks_to_keep_another_creatures_multi_yield_mana() {
        let mut mana_source = src(2, &[ManaColor::G]);
        mana_source.yield_per_tap = 3;
        let sources = [src(0, &[ManaColor::G]), src(1, &[]), mana_source];
        let alternatives = SpellSourceChoicesV1 {
            aliases: vec![ObjectId(50), ObjectId(51), ObjectId(50)],
            convoke: vec![true, true, false],
            require_convoke: true,
        };
        let mut plan = PaymentPlan::default();
        let mut pool = [0; 6];
        let mut used = [false; 3];
        assert!(solve_pips_with_life_budget_v1(
            &[],
            0,
            &sources,
            &mut used,
            &mut pool,
            &mut plan,
            20,
            Some(4),
            Some(&alternatives)
        ));
        assert_eq!(
            plan.taps,
            vec![(ObjectId(1), ManaColor::C), (ObjectId(2), ManaColor::G)]
        );
        assert_eq!(used, [true; 3]);
        assert_eq!(plan.surplus, [0; 6]);
    }

    #[test]
    fn convoke_alias_generic_payment_uses_a_multi_yield_mana_alternative() {
        let mut mana_source = src(1, &[ManaColor::G]);
        mana_source.yield_per_tap = 3;
        let sources = [src(0, &[ManaColor::G]), mana_source];
        let alternatives = SpellSourceChoicesV1 {
            aliases: vec![ObjectId(50), ObjectId(50)],
            convoke: vec![true, false],
            require_convoke: false,
        };
        let mut plan = PaymentPlan::default();
        let mut pool = [0; 6];
        let mut used = [false; 2];
        assert!(solve_pips_with_life_budget_v1(
            &[],
            0,
            &sources,
            &mut used,
            &mut pool,
            &mut plan,
            20,
            Some(3),
            Some(&alternatives)
        ));
        assert_eq!(plan.taps, vec![(ObjectId(1), ManaColor::G)]);
        assert_eq!(plan.tap_amount(ObjectId(50)), 3);
        assert_eq!(plan.spent_from_taps(), 3);
        assert_eq!(used, [true; 2]);
        assert_eq!(plan.surplus, [0; 6]);
        let mut plan = PaymentPlan::default();
        let mut used = [false; 2];
        assert!(!solve_pips_with_life_budget_v1(
            &[],
            0,
            &sources,
            &mut used,
            &mut pool,
            &mut plan,
            20,
            Some(4),
            Some(&alternatives)
        ));
        assert_eq!(used, [false; 2]);
        assert_eq!(plan, PaymentPlan::default());
    }

    #[test]
    fn spell_total_backtracks_to_life_when_floating_red_must_pay_generic() {
        let forest = crate::card_def::card_id_by_name("Forest").unwrap();
        let mut state = GameState::new_from_libraries(&[forest], &[forest], |_| "Forest".into(), 5);
        state.players[0].life = 2;
        state.players[0].mana_pool[3] = 1;
        let pips = [Pip::Phyrexian(ManaColor::R)];
        let plan = plan_spell_mana_total_v1(&pips, 1, PlayerId::P0, &state, false, &[], 0)
            .expect("Two life pays the pip and floating R pays the generic tax");
        assert_eq!(plan.life_paid, 2);
        assert_eq!(plan.pool_used[3], 1);
        assert!(plan_spell_mana_total_v1(&pips, 1, PlayerId::P0, &state, false, &[], 1).is_none());
        state.players[0].life = 3;
        assert!(plan_spell_mana_total_v1(&pips, 1, PlayerId::P0, &state, false, &[], 1).is_some());
        assert_eq!(state.players[0].mana_pool[3], 1, "planning never pays mana");
        assert_eq!(state.players[0].life, 3, "planning never pays life");
    }

    #[test]
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    fn spell_life_budget_backtracks_from_phyrexian_life_to_dual_source_mana() {
        let aquifer = crate::card_def::card_id_by_name("Contaminated Aquifer").unwrap();
        let swamp = crate::card_def::card_id_by_name("Swamp").unwrap();
        let mut state =
            GameState::new_from_libraries(&[aquifer, swamp], &[swamp], |_| "land".into(), 4);
        let first = state.draw_card(PlayerId::P0).unwrap();
        let second = state.draw_card(PlayerId::P0).unwrap();
        state.move_hand_to_battlefield(PlayerId::P0, first);
        state.move_hand_to_battlefield(PlayerId::P0, second);
        let (aquifer, swamp) = if state.objects.get(first).card_def == aquifer {
            (first, second)
        } else {
            (second, first)
        };
        state.objects.get_mut(aquifer).tapped = false;
        state.players[0].battlefield = vec![aquifer, swamp];
        state.players[0].life = 2;
        let pips = [Pip::Colored(ManaColor::B), Pip::Phyrexian(ManaColor::U)];
        let plan = plan_spell_mana_total_v1(&pips, 0, PlayerId::P0, &state, false, &[], 1)
            .expect("Swamp pays B, Aquifer pays U, and one life pays the additional cost");
        assert_eq!(plan.life_paid, 0);
        assert_eq!(
            plan.taps,
            vec![(swamp, ManaColor::B), (aquifer, ManaColor::U)]
        );
    }

    #[test]
    fn spell_total_plan_reserves_tap_sources_and_combines_life_requirements() {
        let forest = crate::card_def::card_id_by_name("Forest").unwrap();
        let mut state = GameState::new_from_libraries(&[forest], &[forest], |_| "Forest".into(), 3);
        let land = state.draw_card(PlayerId::P0).unwrap();
        state.move_hand_to_battlefield(PlayerId::P0, land);
        let green = [Pip::Colored(ManaColor::G)];
        assert!(plan_spell_mana_total_v1(&green, 0, PlayerId::P0, &state, false, &[], 0).is_some());
        assert!(
            plan_spell_mana_total_v1(&green, 0, PlayerId::P0, &state, false, &[land], 0).is_none()
        );

        let phyrexian = [Pip::Phyrexian(ManaColor::B)];
        state.players[0].life = 5;
        let plan =
            plan_spell_mana_total_v1(&phyrexian, 0, PlayerId::P0, &state, false, &[], 3).unwrap();
        assert_eq!(plan.life_paid, 2);
        assert!(
            plan_spell_mana_total_v1(&phyrexian, 0, PlayerId::P0, &state, false, &[], 4).is_none()
        );
        state.players[0].life = -1;
        assert!(plan_spell_mana_total_v1(&[], 0, PlayerId::P0, &state, false, &[], 0).is_some());
        assert!(plan_spell_mana_total_v1(&[], 0, PlayerId::P0, &state, false, &[], 1).is_none());
    }

    #[test]
    fn can_pay_combined_needs_both_costs_paid_from_the_same_pool() {
        // Goblin Bushwhacker's shape: base {R}, Kicker {R} -- exactly 2
        // untapped Mountains covers both combined; 1 Mountain covers
        // neither the combined check nor a double-count of the same source.
        use crate::state::GameState;
        let mountain = crate::card_def::card_id_by_name("Mountain").expect("Mountain in CARD_DEFS");
        let base = Cost {
            pips: &[Pip::Colored(ManaColor::R)],
            generic: 0,
            x_count: 0,
        };
        let kicker = Cost {
            pips: &[Pip::Colored(ManaColor::R)],
            generic: 0,
            x_count: 0,
        };

        let mut one_mountain =
            GameState::new_from_libraries(&[mountain], &[mountain], |_| "Mountain".to_string(), 1);
        let land = one_mountain.draw_card(PlayerId::P0).unwrap();
        one_mountain.move_hand_to_battlefield(PlayerId::P0, land);
        assert!(
            can_pay_combined(&[&base, &kicker], 0, PlayerId::P0, &one_mountain).is_none(),
            "1 Mountain can't pay 2 {{R}} pips at once"
        );

        let mut two_mountains = GameState::new_from_libraries(
            &[mountain, mountain],
            &[mountain],
            |_| "Mountain".to_string(),
            1,
        );
        let l0 = two_mountains.draw_card(PlayerId::P0).unwrap();
        let l1 = two_mountains.draw_card(PlayerId::P0).unwrap();
        two_mountains.move_hand_to_battlefield(PlayerId::P0, l0);
        two_mountains.move_hand_to_battlefield(PlayerId::P0, l1);
        let plan = can_pay_combined(&[&base, &kicker], 0, PlayerId::P0, &two_mountains)
            .expect("2 Mountains should pay both {R} pips");
        assert_eq!(plan.taps.len(), 2);
    }
}
