//! Mana replacements change production, but the player still chooses the
//! ability whose cost, restrictions and tap observers apply.
use super::*;
use crate::eternal_cube_c9a_v1::BADGERMOLE_CUB;
use crate::eternal_cube_c9c_v1::NISSA;
use crate::eternal_e9b_v1::WILD_GROWTH;
use crate::eternal_pauper_e6b_v1::UTOPIA_SPRAWL;
use crate::state::GameObject;
use card_def::ManaSpendRestrictionDef as Restriction;
use ReplacedManaAbilityV1::{Printed, Restricted};

pub(super) struct Menu {
    pub colors: ManaColorSetV1,
    // The same activation can have different outputs depending on which
    // creature it sacrifices. None keeps the printed amount and color.
    alternatives: Vec<(ReplacedManaChoiceV1, Option<ManaColor>)>,
    // Keep the original selector behind the ordinary B or C action.
    implicit: Option<(ManaColor, ManaColor)>,
    sacrifices: Vec<Sacrifice>,
    plain: bool,
}

impl Menu {
    pub(super) fn into_alternatives(self) -> Vec<ReplacedManaChoiceV1> {
        self.alternatives
            .into_iter()
            .map(|(action, _)| action)
            .collect()
    }

    /// Resolve exactly the same choices that were offered, before paying
    /// anything. Return the original ability color and any replacement.
    pub(super) fn resolve(
        &self,
        choice: ManaColor,
        selected: Option<ReplacedManaAbilityV1>,
        targets: &[ObjectId],
    ) -> Result<(ManaColor, Option<ManaColor>), String> {
        match selected {
            Some(ability) if targets.len() <= 1 => {
                let selected = (ability, targets.first().copied());
                self.alternatives
                    .iter()
                    .find(|(action, _)| *action == selected)
                    .map(|(_, output)| (ability.original_color(), *output))
                    .ok_or_else(|| "that replaced mana ability or cost is not available".into())
            }
            None if self.colors.contains(choice) => {
                match self.implicit.filter(|&(_, output)| choice == output) {
                    Some((color, output)) if targets.is_empty() => Ok((color, Some(output))),
                    Some(_) => Err("the replacement tap takes no cost target".into()),
                    None if !self.sacrifices.is_empty() && !targets.is_empty() => self
                        .sacrifices
                        .iter()
                        .find(|row| targets == [row.victim] && row.selectors.contains(choice))
                        .map(|row| (choice, row.output))
                        .ok_or_else(|| "that sacrifice cannot produce mana here".into()),
                    None => Ok((choice, None)),
                }
            }
            _ => Err("that replaced mana ability or cost is not available".into()),
        }
    }
}

/// Compare the effects that remain after replacement. In particular a
/// painland's two damaging colors collapse together, but not into its free tap.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Tap {
    cost: ManaAbilityCostDef,
    mana_cost: Cost,
    damage: u8,
    restriction: Option<Restriction>,
    empty: bool,
    printed_observer: bool,
    // Don't ask for room for Badgermole Cub's {G} when the source is
    // sacrificed for its own mana (`OutputRoomV1::Ignored`).
    ignores_cub: bool,
}

const PLAIN: Tap = Tap {
    cost: ManaAbilityCostDef::TapSelf,
    mana_cost: Cost::zero(),
    damage: 0,
    restriction: None,
    empty: false,
    printed_observer: false,
    ignores_cub: false,
};

/// These taps carry a spending rule outside restricted_mana_abilities.
pub(super) fn printed_restriction(name: &str, cost: ManaAbilityCostDef) -> Option<Restriction> {
    match (name, cost) {
        (crate::eternal_vintage_v1::MISHRAS_WORKSHOP, ManaAbilityCostDef::TapSelf) => {
            Some(Restriction::ArtifactSpellV1)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        (crate::popular_w05_v1::GREAT_HALL, ManaAbilityCostDef::TapSelfPayLife(1)) => {
            Some(Restriction::InstantOrSorcerySpellV1)
        }
        _ => None,
    }
}

/// Whether the mana that this printed tap makes moves from the ordinary pool
/// to the restricted one before other permanents add theirs. So it needs room
/// only until then. These are the sources of `record_floating_mana` and of the
/// functions named `restrict_produced_mana`.
pub(super) fn own_mana_moves_out(
    state: &GameState,
    source: ObjectId,
    cost: ManaAbilityCostDef,
) -> bool {
    let live = state.objects.get(source);
    let name = card_def::CARD_DEFS[usize::from(live.card_def)].name;
    printed_restriction(name, cost).is_some()
        || match name {
            crate::eternal_cube_c3c_v1::MIGHTSTONE
            | crate::eternal_sideboard_s1q_v1::POWERSTONE_TOKEN => true,
            // Barracks of the Thousand.
            "Thousand Moons Smithy" => live.v4.face_index == 1,
            _ => false,
        }
}

// Tower and Quarry have a fixed printed yield and a creature cost. The
// selector belongs to the ability as announced. What it adds depends on
// which abilities are still active after paying that particular cost.
struct Sacrifice {
    victim: ObjectId,
    selectors: ManaColorSetV1,
    output: Option<ManaColor>,
}

struct CreatureCost {
    colors: &'static [ManaColor],
    amount: u8,
    preview_all: bool,
}

fn projected_creature_cost(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
) -> Option<CreatureCost> {
    // Only printed additional abilities can have this cost. Leave other
    // sources (including Lumberjack's Forest cost) on the ordinary path.
    let object = state.objects.try_get(source)?;
    let def = card_def::CARD_DEFS.get(usize::from(object.card_def))?;
    let ability = def.additional_mana_abilities.iter().find(|ability| {
        ability.ability.cost == ManaAbilityCostDef::TapSelfSacrificeControlledCreatureV1
    })?;
    let ManaAbilityAmountDef::Fixed(amount) = ability.ability.amount else {
        return None;
    };
    // As in Tap::fits, each permanent can add at most one bonus mana.
    // Avoid a clone per creature when the pool has room and nothing can
    // replace the printed yield. Even an inactive replacement can return.
    let permanents = state
        .players
        .iter()
        .map(|p| p.battlefield.len())
        .sum::<usize>();
    let preview_all = state.players[player.index()]
        .mana_pool
        .iter()
        .any(|&n| usize::from(n) + usize::from(amount) + permanents > usize::from(u8::MAX))
        || state
            .players
            .iter()
            .flat_map(|p| &p.battlefield)
            .any(|&id| {
                matches!(
                    card_def::CARD_DEFS[state.objects.get(id).card_def as usize].name,
                    crate::eternal_premodern_p2a_v1::CONTAMINATION
                        | crate::eternal_sideboard_s1g_v1::DAMPING_SPHERE
                )
            });

    // Leave both the color list and the target list alone on an
    // ordinary board. No need to allocate a second menu in that case.
    if !preview_all
        && state.engine.linked_exile_records.is_empty()
        && crate::eternal_legacy_e8a_v1::read_state(state)
            .is_none_or(|e8a| e8a.cloak_exiles.is_empty())
    {
        return None;
    }
    Some(CreatureCost {
        colors: ability.colors,
        amount,
        preview_all,
    })
}

/// How many cards can return from exile when `victim` leaves.
fn returnable_cards(state: &GameState, victim: ObjectId) -> usize {
    let generation = state.objects.get(victim).zone_change_count;
    let linked = state.engine.linked_exile_records.iter().filter(|record| {
        record.source.source == victim && record.source.zone_change_count == generation
    });
    let cloaked = crate::eternal_legacy_e8a_v1::read_state(state).map_or(0, |e8a| {
        let records = e8a.cloak_exiles.iter().filter(|record| {
            record.to_battlefield
                && record.source.object == victim
                && record.source.zone_change_count == generation
        });
        records.count()
    });
    linked.count() + cloaked
}

// Run the same payment on a disposable world. Merely removing the victim
// from a battlefield list leaves the Wasp's sting active and misses cards
// that return immediately from under Temporary Lockdown.
fn preview_sacrifice(state: &GameState, source: ObjectId, victim: ObjectId) -> Option<GameState> {
    let mut after = state.clone();
    let meter = step_bound_v1::PreviewMeterV1::detached();
    meter.run(&mut after, |world| {
        event::try_propose_and_commit(world, ProposedEvent::tap(source)).ok()?;
        commit_sacrifice(world, &[victim]);
        Some(())
    })?;
    (!meter.crossed() && after.engine.halted.is_none()).then_some(after)
}

fn sacrifices(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    cost: CreatureCost,
    victims: Vec<ObjectId>,
    room: OutputRoomV1,
) -> Vec<Sacrifice> {
    let tap = Tap {
        cost: ManaAbilityCostDef::TapSelfSacrificeControlledCreatureV1,
        ignores_cub: room == OutputRoomV1::Ignored,
        ..PLAIN
    };
    victims
        .into_iter()
        .filter_map(|victim| {
            let mut selectors = ManaColorSetV1::new();
            if !cost.preview_all && returnable_cards(state, victim) == 0 {
                for &color in cost.colors {
                    selectors.push(color);
                }
                return Some(Sacrifice {
                    victim,
                    selectors,
                    output: None,
                });
            }
            let after = preview_sacrifice(state, source, victim)?;
            // A land tapped and sacrificed to itself is still the land that
            // was tapped for mana. Its tap observers no longer see it.
            let output = replacement(if victim == source { state } else { &after }, source)
                .filter(|effect| effect.applies(cost.amount >= 2))
                .map(Replacement::output);
            for &color in cost.colors {
                let production = output.map_or((color, usize::from(cost.amount)), |c| (c, 1));
                if tap.fits_after(
                    state,
                    &after,
                    player,
                    source,
                    production,
                    true,
                    Some(victim),
                ) {
                    selectors.push(color);
                }
                // Under Contamination only the first Quarry selector is needed.
                if output.is_some() {
                    break;
                }
            }
            (!selectors.is_empty()).then_some(Sacrifice {
                victim,
                selectors,
                output,
            })
        })
        .collect()
}

pub(super) fn filter_cost_targets(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    color: ManaColor,
    targets: Vec<ObjectId>,
) -> Vec<ObjectId> {
    if targets.is_empty() {
        return targets;
    }
    let Some(cost) = projected_creature_cost(state, player, source) else {
        return targets;
    };
    sacrifices(state, player, source, cost, targets, OutputRoomV1::Required)
        .into_iter()
        .filter(|row| row.selectors.contains(color))
        .map(|row| row.victim)
        .collect()
}

/// A payment's directly spent taps cancel against the cost. Surplus and
/// triggered mana remain, and spending a tagged unit frees no ordinary slot.
pub(super) fn pool_after_payment(
    state: &GameState,
    player: PlayerId,
    plan: &mana::PaymentPlan,
) -> [usize; 6] {
    let mut pool = state.players[player.index()].mana_pool.map(usize::from);
    for (index, amount) in pool.iter_mut().enumerate() {
        *amount += usize::from(plan.surplus[index]);
        *amount -= usize::from(plan.pool_used[index]);
    }
    for &(id, _) in &plan.taps {
        let bonus =
            crate::eternal_pauper_e6b_v1::tap_bonus(state, id, !plan.granted_taps.contains(&id));
        for (amount, extra) in pool.iter_mut().zip(bonus) {
            *amount += extra;
        }
    }
    pool
}

/// The ordinary mana action covers both the chapter I tap on Urza's
/// Saga and grants such as Valgavoth's Lair's chosen color. The source's
/// current types and colors determine the tax, even after a copy or a
/// replacement. A trigger on the tap is not another activation.
fn taxed_tap_payment(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    output: ManaColor,
    printed: bool,
) -> Result<Option<mana::PaymentPlan>, &'static str> {
    // Quote the same tap-only cost as an immediate creature mana ability.
    // This includes Gloom and Gadgeteer, and exempts Peacekeeper and Zirda.
    let Some(cost) = activation_total_mana_cost_with_x(
        None,
        &[CostComponent::Tap],
        player,
        source,
        state,
        0,
        Modifiers::Mana,
    ) else {
        return Ok(None);
    };
    let mut incoming = crate::eternal_pauper_e6b_v1::tap_bonus(state, source, printed);
    incoming[output.pool_index()] += 1;
    let mut excluded = vec![source];
    let mut deferred = Vec::new();
    let mut retry = false;
    loop {
        let plan = if retry {
            mana::retry_activation_with_grants(&cost, player, state, source, &excluded, &deferred)
        } else {
            mana::plan_activation_mana_v1(&cost, 0, player, state, source, &excluded)
        };
        let Some(plan) = plan else {
            if retry || deferred.is_empty() {
                return Err("cannot pay Gloom's activation tax");
            }
            // Exhaust the ordinary payment order before bringing back
            // overflowing lands solely for their smaller granted taps.
            retry = true;
            excluded.retain(|id| !deferred.contains(id));
            continue;
        };
        let pool = pool_after_payment(state, player, &plan);
        let Some(index) = (0..6).find(|&i| pool[i] + incoming[i] > usize::from(u8::MAX)) else {
            return Ok(Some(plan));
        };
        // A different floating debit can leave room for the incoming
        // colors even when the normal payment spends a tagged unit first.
        if let Some(plan) = mana::pay_generic_with_room(
            cost.generic,
            state.players[player.index()].mana_pool,
            incoming,
        ) {
            return Ok(Some(plan));
        }
        // Only the last generic payer can leave surplus. A bonus from
        // any tapped payer can also use up the last slot. Retry without
        // that payer, excluding it at most once per pass.
        let payer = plan.taps.iter().rev().find(|&&(id, color)| {
            (color.pool_index() == index && plan.surplus[index] != 0)
                || crate::eternal_pauper_e6b_v1::tap_bonus(
                    state,
                    id,
                    !plan.granted_taps.contains(&id),
                )[index]
                    != 0
        });
        let &(payer, _) = payer.ok_or("no room for the taxed tap and its triggers")?;
        if !retry && plan.surplus[index] != 0 {
            deferred.push(payer);
        }
        excluded.push(payer);
    }
}

/// None leaves the existing untaxed menu and its choice order intact.
pub(super) fn taxed_tap_fits(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    output: ManaColor,
    printed: bool,
) -> Option<bool> {
    match taxed_tap_payment(state, player, source, output, printed) {
        Ok(None) => None,
        Ok(Some(_)) => Some(true),
        Err(_) => Some(false),
    }
}

pub(super) fn pay_tap_tax(
    state: &mut GameState,
    player: PlayerId,
    source: ObjectId,
    output: ManaColor,
    printed: bool,
) -> Result<bool, String> {
    if let Some(plan) = taxed_tap_payment(state, player, source, output, printed)? {
        pay_plan(state, player, &plan);
        if stop_crossed_at_v1(state, source) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Arena of Glory's exert tap uses the activated-ability menu. Its own
/// mana is tagged for haste, so only the observers need ordinary room.
pub(crate) fn arena_exert_payment(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
) -> Option<mana::PaymentPlan> {
    let live = state.objects.get(source);
    let def = &card_def::CARD_DEFS[usize::from(live.card_def)];
    if live.zone != Zone::Battlefield
        || live.controller != player
        || live.tapped
        || creature_summoning_sick(state, source, def)
    {
        return None;
    }
    let cost =
        activation_mana_payment(def.activated_abilities.first()?.cost, player, source, state)?;
    let bonus = crate::eternal_pauper_e6b_v1::tap_bonus(state, source, true);
    let overflow = |pool: [usize; 6]| {
        pool.into_iter()
            .zip(bonus)
            .position(|(amount, extra)| amount + extra > usize::from(u8::MAX))
    };
    // Exert costs one mana. If Arena's own trigger alone would overflow,
    // that one payment must free an ordinary slot of the affected color.
    let initial = state.players[player.index()].mana_pool;
    if let Some(index) = overflow(initial.map(usize::from)) {
        let plan = mana::pay_from_ordinary_color_v1(&cost, player, state, index)?;
        return overflow(pool_after_payment(state, player, &plan))
            .is_none()
            .then_some(plan);
    }
    let mut excluded = vec![source];
    loop {
        let plan = mana::plan_activation_mana_v1(&cost, 0, player, state, source, &excluded)?;
        let Some(index) = overflow(pool_after_payment(state, player, &plan)) else {
            return Some(plan);
        };
        let payer = plan.taps.first()?.0;
        // A land whose printed yield leaves too much surplus can still
        // pay the same cost with a granted one-mana tap.
        if plan.surplus[index] != 0 {
            let grant = mana::pay_from_granted_tap_v1(&cost, player, state, payer);
            if let Some(grant) =
                grant.filter(|p| overflow(pool_after_payment(state, player, p)).is_none())
            {
                return Some(grant);
            }
        }
        excluded.push(payer);
    }
}

pub(crate) fn arena_exert_output(state: &GameState, source: ObjectId) -> (ManaColor, usize) {
    // Both replacements apply to the printed pair. Neither applies to
    // the additional mana from another permanent.
    match replacement(state, source) {
        Some(effect) => (effect.output(), 1),
        None => (ManaColor::R, 2),
    }
}

/// Badgermole Cub's {G} for a source that leaves as part of its own {T}
/// cost (#1619). `before` still has the source on the battlefield. The Cubs
/// are counted in `after`, where the cost is paid.
fn departed_tap_bonus(
    before: &GameState,
    after: &GameState,
    player: PlayerId,
    source: ObjectId,
) -> [usize; 6] {
    let mut bonus = [0; 6];
    if object_has_type(before, source, CardType::Creature) {
        bonus[ManaColor::G.pool_index()] =
            crate::eternal_cube_c9a_v1::badgermole_sacrifice_mana(after, player, source);
    }
    bonus
}

/// `departed_tap_bonus` before the source is sacrificed. That can bring a
/// Cub back: The Wondrous Wasp's sting ends, or a card returns from exile.
pub(super) fn sacrificed_tap_bonus(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
) -> [usize; 6] {
    let no_cubs = face_up(state, BADGERMOLE_CUB).next().is_none();
    if (no_cubs && returnable_cards(state, source) == 0)
        || !object_has_type(state, source, CardType::Creature)
    {
        return [0; 6];
    }
    let after = preview_sacrifice(state, source, source);
    departed_tap_bonus(state, after.as_ref().unwrap_or(state), player, source)
}

/// Whether the green pool surely has room for the {G} of Badgermole Cubs for
/// each of `treasures`, with all the other mana this payment adds (#1619).
///
/// It uses only what every player can see. A payer that leaves can bring back
/// the cards it exiled and end the loss of abilities it caused, which can make
/// another payer a creature. So every payer counts as a creature, every
/// face-up Cub adds {G}, and so does every card that can come back. Those
/// cards are only counted, never read.
pub(super) fn cub_mana_surely_fits(
    state: &GameState,
    player: PlayerId,
    ordinary: &mana::PaymentPlan,
    treasures: &[(ObjectId, ManaColor)],
) -> bool {
    let payers = treasures.iter().chain(&ordinary.taps);
    let returning = payers.map(|&(id, _)| returnable_cards(state, id));
    let cubs = face_up(state, BADGERMOLE_CUB).count() + returning.sum::<usize>();
    if cubs == 0 {
        // No {G} to make room for. This is the same payment either way.
        return true;
    }
    let cap = usize::from(u8::MAX);
    let green = ManaColor::G;
    let mut pool = usize::from(state.players[player.index()].mana_pool[green.pool_index()]);
    for &(_, color) in treasures {
        // The Treasure's own mana is spent after the Cubs' {G} is added.
        if pool + usize::from(color == green) + cubs > cap {
            return false;
        }
        pool += cubs;
    }
    let nissas = face_up(state, NISSA).count();
    for &(id, color) in &ordinary.taps {
        if color == green {
            pool += usize::from(ordinary.tap_amount(id));
        }
        pool += cubs + nissas + green_auras(state, id);
    }
    pool + usize::from(ordinary.surplus[green.pool_index()]) <= cap
}

/// The face-up permanents named `name`, with or without their abilities.
fn face_up<'a>(state: &'a GameState, name: &'a str) -> impl Iterator<Item = &'a GameObject> {
    let battlefields = state.players.iter().flat_map(|seat| &seat.battlefield);
    battlefields
        .map(move |&id| state.objects.get(id))
        .filter(move |live| {
            live.v4.face_down_v1.is_none()
                && card_def::CARD_DEFS[usize::from(live.card_def)].name == name
        })
}

/// The Auras on `land` that add {G} when it is tapped for mana.
fn green_auras(state: &GameState, land: ObjectId) -> usize {
    let host = Some(ObjectLinkV4 {
        object: land,
        zone_change_count: state.objects.get(land).zone_change_count,
    });
    let sprawls =
        face_up(state, UTOPIA_SPRAWL).filter(|sprawl| sprawl.v4.chosen_color == Some(ManaColor::G));
    face_up(state, WILD_GROWTH)
        .chain(sprawls)
        .filter(|aura| aura.v4.attached_to == host)
        .count()
}

impl Tap {
    fn fits(
        self,
        state: &GameState,
        player: PlayerId,
        source: ObjectId,
        production: (ManaColor, usize),
        printed: bool,
        target: Option<ObjectId>,
    ) -> bool {
        self.fits_after(state, state, player, source, production, printed, target)
    }

    /// `fits` where `state` may already have paid the cost. `before` is the
    /// game in which the source is still on the battlefield.
    #[allow(clippy::too_many_arguments)]
    fn fits_after(
        self,
        before: &GameState,
        state: &GameState,
        player: PlayerId,
        source: ObjectId,
        production: (ManaColor, usize),
        printed: bool,
        target: Option<ObjectId>,
    ) -> bool {
        if self.empty {
            return true;
        }
        if self == PLAIN && production.1 == 1 {
            if let Some(fits) = taxed_tap_fits(state, player, source, production.0, printed) {
                return fits;
            }
        }
        let mut pool = if self.mana_cost == Cost::zero() {
            state.players[player.index()].mana_pool.map(usize::from)
        } else {
            let Some(plan) =
                mana::can_pay_excluding_source(&self.mana_cost, 0, player, state, source)
            else {
                return false;
            };
            pool_after_payment(state, player, &plan)
        };
        if self.restriction.is_none() {
            let (color, amount) = production;
            pool[color.pool_index()] += amount;
        }
        let cap = usize::from(u8::MAX);
        let fullest = pool.into_iter().max().unwrap_or(0);
        if surely_fits_v1(state, |most| fullest + most <= cap) {
            return true;
        }
        if printed && self.restriction.is_none() && own_mana_moves_out(state, source, self.cost) {
            let (color, amount) = production;
            let own = &mut pool[color.pool_index()];
            if *own > cap {
                return false;
            }
            *own -= amount;
        }
        // Most observers run only if the source survived its own cost.
        // Badgermole Cub still sees a creature that was tapped for mana.
        let sacrificed = self.cost == ManaAbilityCostDef::TapAndSacrificeSelf;
        let bonus = if self.ignores_cub && (sacrificed || target == Some(source)) {
            [0; 6]
        } else if sacrificed {
            sacrificed_tap_bonus(state, player, source)
        } else if target == Some(source) {
            departed_tap_bonus(before, state, player, source)
        } else {
            crate::eternal_pauper_e6b_v1::tap_bonus(state, source, printed)
        };
        if pool
            .into_iter()
            .zip(bonus)
            .all(|(n, extra)| n + extra <= cap)
        {
            return true;
        }
        // Like `mana_payment_with_room`: paying with the full color can make
        // the room that the usual payment doesn't (#1661).
        if self.mana_cost.generic == 0 || !self.mana_cost.pips.is_empty() {
            return false;
        }
        let mut incoming = bonus;
        incoming[production.0.pool_index()] += production.1;
        let floating = state.players[player.index()].mana_pool;
        mana::pay_generic_with_room(self.mana_cost.generic, floating, incoming).is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Replacement {
    Contamination,
    DampingSphere,
}

impl Replacement {
    pub(super) fn applies(self, multiple: bool) -> bool {
        self == Self::Contamination || multiple
    }

    pub(super) fn output(self) -> ManaColor {
        match self {
            Self::Contamination => ManaColor::B,
            Self::DampingSphere => ManaColor::C,
        }
    }

    pub(super) fn separate_grants(
        self,
        state: &GameState,
        player: PlayerId,
        source: ObjectId,
        extra: &ManaColorSetV1,
    ) -> ManaColorSetV1 {
        let mut result = ManaColorSetV1::new();
        // Sphere leaves each one-mana grant alone. Its own color and the
        // independent triggers still need room, even on a restricted land.
        if self == Self::DampingSphere {
            for &color in extra.as_slice() {
                if PLAIN.fits(state, player, source, (color, 1), false, None) {
                    result.push(color);
                }
            }
        } else if PLAIN.fits(state, player, source, (self.output(), 1), false, None) {
            let mut raw = ManaColorSetV1::new();
            let room = OutputRoomV1::Required;
            available_mana_ability_choices_unreplaced_into(player, source, state, &mut raw, room);
            if !menu(state, player, source, &raw, room).is_some_and(|menu| menu.plain) {
                result.push(self.output());
            }
        }
        result
    }
}

pub(super) fn replacement(state: &GameState, source: ObjectId) -> Option<Replacement> {
    // Once Contamination has reduced the output to one B, Sphere no longer
    // applies. In the opposite order Contamination still gives one B.
    if crate::eternal_premodern_p2a_v1::statics::produces_only_black(state, source) {
        Some(Replacement::Contamination)
    } else if crate::eternal_sideboard_s1g_v1::damps(state, source) {
        Some(Replacement::DampingSphere)
    } else {
        None
    }
}

// Sphere needs the original {C} selector even when it cannot fit, so a
// paid tap cannot take the free tap's place.
pub(super) fn menu_checks_tap(
    state: &GameState,
    source: ObjectId,
    color: ManaColor,
    amount: u8,
) -> bool {
    replacement(state, source)
        .is_some_and(|effect| color == ManaColor::C || effect.applies(amount >= 2))
}

/// Whether a plain tap for one mana of `color` has room for it and for what
/// other permanents add (#1683). With `OutputRoomV1::Ignored` only that one
/// mana counts. A replacement can change the color that needs room, so then
/// the replacement menu checks its output instead.
pub(super) fn plain_tap_fits(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    color: ManaColor,
    printed: bool,
    room: OutputRoomV1,
) -> bool {
    let fits = if room == OutputRoomV1::Required {
        PLAIN.fits(state, player, source, (color, 1), printed, None)
    } else {
        taxed_tap_fits(state, player, source, color, printed)
            .unwrap_or(state.players[player.index()].mana_pool[color.pool_index()] < u8::MAX)
    };
    fits || menu_checks_tap(state, source, color, 1)
}

/// Whether a printed tap for restricted mana has room. That mana needs none in
/// the ordinary pool, but what other permanents add does (#1683).
pub(super) fn restricted_tap_fits(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    restriction: Restriction,
) -> bool {
    let tap = Tap {
        restriction: Some(restriction),
        ..PLAIN
    };
    tap.fits(state, player, source, (ManaColor::C, 1), true, None)
}

pub(super) fn conditional_tap_fits(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    color: ManaColor,
    amount: u8,
) -> bool {
    amount == 0
        || menu_checks_tap(state, source, color, amount)
        || PLAIN.fits(
            state,
            player,
            source,
            (color, usize::from(amount)),
            true,
            None,
        )
}

pub(super) fn menu(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    raw: &ManaColorSetV1,
    room: OutputRoomV1,
) -> Option<Menu> {
    if raw.is_empty() {
        return None;
    }
    let replacement = replacement(state, source);
    let sacrifice = projected_creature_cost(state, player, source)
        .filter(|_| crate::continuous_characteristics_v1::printed_abilities_active(state, source));
    if replacement.is_none() && sacrifice.is_none() {
        return None;
    }
    let def = crate::full_text_v1::mana_definition(state, source)?;
    let mut result = Menu {
        colors: ManaColorSetV1::new(),
        alternatives: Vec::new(),
        implicit: None,
        sacrifices: sacrifice
            .filter(|cost| cost.colors.iter().any(|&color| raw.contains(color)))
            .map_or_else(Vec::new, |cost| {
                sacrifices(
                    state,
                    player,
                    source,
                    cost,
                    sacrificeable_mana_cost_creatures(player, state),
                    room,
                )
            }),
        plain: false,
    };
    let grants = crate::standard_legends_v1::katilda_mana_colors(state, source);
    let moon = crate::continuous_characteristics_v1::land_grants_colorless_mana(state, source);
    let mut primary = ManaColorSetV1::new();
    def.primary_mana_ability_choices_into(
        state.objects.get(source).mana_choice_color(),
        &mut primary,
    );
    let mut seen = Vec::new();
    let mut first = true;
    let mut offer = |result: &mut Menu, ability, tap: Tap, printed: bool, amount: Option<usize>| {
        let multiple = amount.is_some_and(|n| n >= 2) && mana_ability_cost_taps_source(tap.cost);
        // An existing C keeps its own action. Remember its cost and effects
        // when grouping subsequent abilities that Sphere reduces to C.
        let Some(effect) = replacement.filter(|effect| effect.applies(multiple)) else {
            if let Printed(color) = ability {
                if color == ManaColor::C || replacement.is_none() {
                    first = false;
                    seen.push(tap);
                    if !tap.fits(state, player, source, (color, 1), printed, None) {
                        return;
                    }
                }
                result.colors.push(color);
            }
            return;
        };
        let output = effect.output();
        let duplicate = seen.contains(&tap);
        if !duplicate {
            seen.push(tap);
        }
        let targets = if let (true, Printed(color)) = (printed, ability) {
            unreplaced_mana_cost_targets(player, source, color, state)
        } else {
            Vec::new()
        };
        if !targets.is_empty() {
            for target in targets {
                if !duplicate && tap.fits(state, player, source, (output, 1), printed, Some(target))
                {
                    result
                        .alternatives
                        .push(((ability, Some(target)), Some(output)));
                }
            }
        } else if !duplicate {
            // A full pool must not silently switch a free action to a paid
            // one. Even if the first tap cannot fit, keep the other selectors.
            let implicit = first && matches!(ability, Printed(_));
            first = false;
            if !tap.fits(state, player, source, (output, 1), printed, None) {
                return;
            }
            result.plain |= tap == PLAIN;
            if let (true, Printed(color)) = (implicit, ability) {
                result.implicit = Some((color, output));
                result.colors.push(output);
            } else {
                result.alternatives.push(((ability, None), Some(output)));
            }
        }
    };

    // Use the same payable colors and order as the unreplaced menu. A
    // grant in that menu always precedes the printed rows.
    for &color in raw.as_slice() {
        if moon || grants.contains(&color) {
            offer(&mut result, Printed(color), PLAIN, false, Some(1));
            continue;
        }
        let mut tap = PLAIN;
        let mut amount = Some(1);
        let rich = if primary.contains(color) {
            tap.printed_observer =
                matches!(
                    def.name,
                    crate::eternal_premodern_p1a_v1::GEMSTONE_MINE
                        | crate::eternal_premodern_p2c_v1::UNDISCOVERED_PARADISE
                ) || crate::eternal_pauper_e8b_v1::depletion_counters(state, source) != 0;
            if let (None, Some(value)) = (def.mana_ability_def, def.conditional_tap_yield) {
                amount = usize::try_from(evaluate_dynamic_value(state, value, player)).ok();
            }
            def.mana_ability_def
        } else if let Some(additional) =
            active_additional_mana_choice(state, player, source, def, color)
        {
            if additional.ability.cost == ManaAbilityCostDef::TapSelfSacrificeControlledCreatureV1 {
                // Keep the action form chosen before the cost, including the
                // separate rows under Sphere or Contamination (#1323).
                let multiple =
                    matches!(additional.ability.amount, ManaAbilityAmountDef::Fixed(n) if n >= 2);
                let mut rows = result
                    .sacrifices
                    .iter()
                    .filter(|row| row.selectors.contains(color));
                if replacement.is_some_and(|effect| effect.applies(multiple)) {
                    result
                        .alternatives
                        .extend(rows.map(|row| ((Printed(color), Some(row.victim)), row.output)));
                } else if rows.next().is_some() {
                    result.colors.push(color);
                }
                continue;
            }
            tap.mana_cost = crate::eternal_cube_c4a_v1::reduce_artifact_activation(
                state,
                source,
                additional.mana_cost,
            );
            Some(additional.ability)
        } else {
            // A restricted tap for one keeps its own color under Sphere.
            if replacement == Some(Replacement::DampingSphere) {
                result.colors.push(color);
            }
            continue;
        };
        if let Some(rich) = rich {
            tap.cost = rich.cost;
            tap.ignores_cub = room == OutputRoomV1::Ignored
                && rich.cost == ManaAbilityCostDef::TapAndSacrificeSelf;
            tap.damage = rich.controller_damage;
            tap.restriction = printed_restriction(def.name, rich.cost);
            amount = match rich.amount {
                ManaAbilityAmountDef::FixedColorsV1(colors) => Some(colors.len()),
                ManaAbilityAmountDef::EachControlledPermanentColor => {
                    Some(crate::bloom_tender_mana_v1::colors(state, player).len())
                }
                amount => rich_mana_ability_amount_for_source_v1(amount, player, source, state)
                    .ok()
                    .map(usize::from),
            };
        }
        tap.empty = amount == Some(0);
        offer(&mut result, Printed(color), tap, true, amount);
    }

    // Plaza's conditional plain tap can share every original color with
    // its restricted ability. Keep the restriction independently addressable.
    if replacement == Some(Replacement::Contamination)
        && !moon
        && !def.restricted_mana_abilities.is_empty()
        && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
        && crate::standard_cards_v1::mana_abilities_active(state, source, def)
    {
        for ability in def.restricted_mana_abilities {
            if let Some(&color) = ability
                .colors
                .iter()
                .find(|&&c| raw.contains(c) && !grants.contains(&c))
            {
                if let Some(restriction) =
                    mana::resolved_source_restriction_v60(state, source, ability.restriction)
                {
                    offer(
                        &mut result,
                        Restricted(color),
                        Tap {
                            restriction: Some(restriction),
                            ..PLAIN
                        },
                        true,
                        Some(1),
                    );
                }
            }
        }
    }
    Some(result)
}
