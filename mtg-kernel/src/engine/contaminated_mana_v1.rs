//! Contamination replaces a land's mana. Keep the underlying activation
//! for costs, restrictions and tap observers, even when every output is B.
use super::*;
use card_def::ManaSpendRestrictionDef as Restriction;
use ReplacedManaAbilityV1::{Printed, Restricted};

#[derive(Default)]
pub(super) struct Menu {
    // Unchanged action for the first tap without an object cost.
    pub implicit: Option<ManaColor>,
    pub alternatives: Vec<ReplacedManaChoiceV1>,
    plain: bool,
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
}

const PLAIN: Tap = Tap {
    cost: ManaAbilityCostDef::TapSelf,
    mana_cost: Cost::zero(),
    damage: 0,
    restriction: None,
    empty: false,
    printed_observer: false,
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

impl Tap {
    fn fits(
        self,
        state: &GameState,
        player: PlayerId,
        source: ObjectId,
        printed: bool,
        target: Option<ObjectId>,
    ) -> bool {
        if self.empty {
            return true;
        }
        let initial = state.players[player.index()].mana_pool;
        // Even a full ordinary pool can accept a restricted unit. A filter
        // pays first. Its payment's direct taps cancel against the cost,
        // but their surplus and independent triggers remain in the pool.
        let mut pool = initial.map(usize::from);
        if self.mana_cost != Cost::zero() {
            let Some(plan) =
                mana::can_pay_excluding_source(&self.mana_cost, 0, player, state, source)
            else {
                return false;
            };
            for (index, amount) in pool.iter_mut().enumerate() {
                *amount += usize::from(plan.surplus[index]);
                *amount -= usize::from(plan.pool_used[index]);
            }
            for &(id, _) in &plan.taps {
                let bonus = crate::eternal_pauper_e6b_v1::tap_bonus(
                    state,
                    id,
                    !plan.granted_taps.contains(&id),
                );
                for (amount, extra) in pool.iter_mut().zip(bonus) {
                    *amount += extra;
                }
            }
        }
        if self.restriction.is_none() {
            pool[ManaColor::B.pool_index()] += 1;
        }
        let cap = usize::from(u8::MAX);
        // The observer runs only if the source survived its own cost.
        if self.cost == ManaAbilityCostDef::TapAndSacrificeSelf || target == Some(source) {
            return pool.into_iter().all(|n| n <= cap);
        }
        let permanents = state
            .players
            .iter()
            .map(|p| p.battlefield.len())
            .sum::<usize>();
        if pool.iter().all(|&n| n + permanents <= cap) {
            return true;
        }
        // Sacrifice precedes the tap observers. Only near the limit do
        // we need their exact battlefield, e.g. a Cub sacrificed to the
        // land it animated. Project membership without firing events.
        let mut after_cost;
        let observers =
            if let (ManaAbilityCostDef::TapSelfSacrificeControlledCreatureV1, Some(victim)) =
                (self.cost, target)
            {
                after_cost = state.clone();
                for seat in &mut after_cost.players {
                    seat.battlefield.retain(|&id| id != victim);
                }
                &after_cost
            } else {
                state
            };
        crate::eternal_pauper_e6b_v1::tap_bonus(observers, source, printed)
            .into_iter()
            .zip(pool)
            .all(|(extra, current)| current + extra <= cap)
    }
}

pub(super) fn separate_grant(state: &GameState, player: PlayerId, source: ObjectId) -> bool {
    if !PLAIN.fits(state, player, source, false, None) {
        return false;
    }
    let mut raw = ManaColorSetV1::new();
    available_mana_ability_choices_unreplaced_into(player, source, state, &mut raw);
    !menu(state, player, source, &raw).plain
}

pub(super) fn menu(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    raw: &ManaColorSetV1,
) -> Menu {
    let mut result = Menu::default();
    let Some(def) = crate::full_text_v1::mana_definition(state, source) else {
        return result;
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
    let mut offer = |ability, tap: Tap, printed: bool, targets: Vec<ObjectId>| {
        if seen.contains(&tap) {
            return;
        }
        seen.push(tap);
        if !targets.is_empty() {
            for target in targets {
                if tap.fits(state, player, source, printed, Some(target)) {
                    result.alternatives.push((ability, Some(target)));
                }
            }
        } else {
            // A full pool must not silently switch a free action to a paid
            // one. Even if the first tap cannot fit, keep the other selectors.
            let implicit = first && matches!(ability, Printed(_));
            first = false;
            if !tap.fits(state, player, source, printed, None) {
                return;
            }
            result.plain |= tap == PLAIN;
            if let (true, Printed(color)) = (implicit, ability) {
                result.implicit = Some(color);
            } else {
                result.alternatives.push((ability, None));
            }
        }
    };

    // Use the same payable colors and order as the unreplaced menu. A
    // grant in that menu always precedes the printed rows.
    for &color in raw.as_slice() {
        if moon || grants.contains(&color) {
            offer(Printed(color), PLAIN, false, Vec::new());
            continue;
        }
        let mut tap = PLAIN;
        let rich = if primary.contains(color) {
            tap.printed_observer =
                matches!(
                    def.name,
                    crate::eternal_premodern_p1a_v1::GEMSTONE_MINE
                        | crate::eternal_premodern_p2c_v1::UNDISCOVERED_PARADISE
                ) || crate::eternal_pauper_e8b_v1::depletion_counters(state, source) != 0;
            if def.mana_ability_def.is_none() {
                tap.empty = def
                    .conditional_tap_yield
                    .is_some_and(|value| evaluate_dynamic_value(state, value, player) == 0);
            }
            def.mana_ability_def
        } else if let Some(additional) =
            active_additional_mana_choice(state, player, source, def, color)
        {
            tap.mana_cost = crate::eternal_cube_c4a_v1::reduce_artifact_activation(
                state,
                source,
                additional.mana_cost,
            );
            Some(additional.ability)
        } else {
            // Only a restricted ability offers this color.
            continue;
        };
        if let Some(rich) = rich {
            tap.cost = rich.cost;
            tap.damage = rich.controller_damage;
            tap.restriction = printed_restriction(def.name, rich.cost);
            tap.empty = match rich.amount {
                ManaAbilityAmountDef::FixedColorsV1(colors) => colors.is_empty(),
                amount => {
                    rich_mana_ability_amount_for_source_v1(amount, player, source, state) == Ok(0)
                }
            };
        }
        let targets = unreplaced_mana_cost_targets(player, source, color, state);
        offer(Printed(color), tap, true, targets);
    }

    // Plaza's conditional plain tap can share every original color with
    // its restricted ability. Keep the restriction independently addressable.
    if !moon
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
                        Restricted(color),
                        Tap {
                            restriction: Some(restriction),
                            ..PLAIN
                        },
                        true,
                        Vec::new(),
                    );
                }
            }
        }
    }
    result
}
