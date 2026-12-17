//! Mana replacements change production, but the player still chooses the
//! ability whose cost, restrictions and tap observers apply.
use super::*;
use card_def::ManaSpendRestrictionDef as Restriction;
use ReplacedManaAbilityV1::{Printed, Restricted};

pub(super) struct Menu {
    pub colors: ManaColorSetV1,
    pub alternatives: Vec<ReplacedManaChoiceV1>,
    // Keep the original selector behind the ordinary B or C action.
    implicit: Option<ManaColor>,
    output: ManaColor,
    plain: bool,
}

impl Menu {
    /// Resolve exactly the same choices that were offered, before paying
    /// anything. Return the original ability color and any replacement.
    pub(super) fn resolve(
        &self,
        choice: ManaColor,
        selected: Option<ReplacedManaAbilityV1>,
        targets: &[ObjectId],
    ) -> Result<(ManaColor, Option<ManaColor>), String> {
        match selected {
            Some(ability)
                if targets.len() <= 1
                    && self
                        .alternatives
                        .contains(&(ability, targets.first().copied())) =>
            {
                Ok((ability.original_color(), Some(self.output)))
            }
            None if self.colors.contains(choice) => {
                match self.implicit.filter(|_| choice == self.output) {
                    Some(color) if targets.is_empty() => Ok((color, Some(self.output))),
                    Some(_) => Err("the replacement tap takes no cost target".into()),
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
        output: ManaColor,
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
            pool[output.pool_index()] += 1;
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Replacement {
    Contamination,
    DampingSphere,
}

impl Replacement {
    pub(super) fn applies(self, multiple: bool) -> bool {
        self == Self::Contamination || multiple
    }

    fn output(self) -> ManaColor {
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
                if PLAIN.fits(state, player, source, color, false, None) {
                    result.push(color);
                }
            }
        } else if PLAIN.fits(state, player, source, self.output(), false, None) {
            let mut raw = ManaColorSetV1::new();
            available_mana_ability_choices_unreplaced_into(player, source, state, &mut raw);
            if !menu(state, player, source, &raw, self).plain {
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

pub(super) fn menu(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    raw: &ManaColorSetV1,
    replacement: Replacement,
) -> Menu {
    let output = replacement.output();
    let mut result = Menu {
        colors: ManaColorSetV1::new(),
        alternatives: Vec::new(),
        implicit: None,
        output,
        plain: false,
    };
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
    let mut offer = |result: &mut Menu,
                     ability,
                     tap: Tap,
                     printed: bool,
                     targets: Vec<ObjectId>,
                     multiple: bool| {
        // An existing C keeps its own action. Remember its cost and effects
        // when grouping subsequent abilities that Sphere reduces to C.
        if !replacement.applies(multiple) {
            if let Printed(color) = ability {
                if color == ManaColor::C {
                    first = false;
                    seen.push(tap);
                    if !tap.fits(state, player, source, color, printed, None) {
                        return;
                    }
                }
                result.colors.push(color);
            }
            return;
        }
        if seen.contains(&tap) {
            return;
        }
        seen.push(tap);
        if !targets.is_empty() {
            for target in targets {
                if tap.fits(state, player, source, output, printed, Some(target)) {
                    result.alternatives.push((ability, Some(target)));
                }
            }
        } else {
            // A full pool must not silently switch a free action to a paid
            // one. Even if the first tap cannot fit, keep the other selectors.
            let implicit = first && matches!(ability, Printed(_));
            first = false;
            if !tap.fits(state, player, source, output, printed, None) {
                return;
            }
            result.plain |= tap == PLAIN;
            if let (true, Printed(color)) = (implicit, ability) {
                result.implicit = Some(color);
                result.colors.push(output);
            } else {
                result.alternatives.push((ability, None));
            }
        }
    };

    // Use the same payable colors and order as the unreplaced menu. A
    // grant in that menu always precedes the printed rows.
    for &color in raw.as_slice() {
        if moon || grants.contains(&color) {
            offer(&mut result, Printed(color), PLAIN, false, Vec::new(), false);
            continue;
        }
        let mut tap = PLAIN;
        let mut multiple = false;
        let rich = if primary.contains(color) {
            tap.printed_observer =
                matches!(
                    def.name,
                    crate::eternal_premodern_p1a_v1::GEMSTONE_MINE
                        | crate::eternal_premodern_p2c_v1::UNDISCOVERED_PARADISE
                ) || crate::eternal_pauper_e8b_v1::depletion_counters(state, source) != 0;
            if let (None, Some(value)) = (def.mana_ability_def, def.conditional_tap_yield) {
                let amount = evaluate_dynamic_value(state, value, player);
                tap.empty = amount == 0;
                multiple = amount >= 2;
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
            // A restricted tap for one keeps its own color under Sphere.
            if replacement == Replacement::DampingSphere {
                result.colors.push(color);
            }
            continue;
        };
        if let Some(rich) = rich {
            tap.cost = rich.cost;
            tap.damage = rich.controller_damage;
            tap.restriction = printed_restriction(def.name, rich.cost);
            let amount = match rich.amount {
                ManaAbilityAmountDef::FixedColorsV1(colors) => Some(colors.len()),
                ManaAbilityAmountDef::EachControlledPermanentColor => {
                    Some(crate::bloom_tender_mana_v1::colors(state, player).len())
                }
                amount => rich_mana_ability_amount_for_source_v1(amount, player, source, state)
                    .ok()
                    .map(usize::from),
            };
            tap.empty = amount == Some(0);
            multiple = amount.is_some_and(|n| n >= 2) && mana_ability_cost_taps_source(rich.cost);
        }
        let targets = if replacement.applies(multiple) {
            unreplaced_mana_cost_targets(player, source, color, state)
        } else {
            Vec::new()
        };
        offer(&mut result, Printed(color), tap, true, targets, multiple);
    }

    // Plaza's conditional plain tap can share every original color with
    // its restricted ability. Keep the restriction independently addressable.
    if replacement == Replacement::Contamination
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
                        Vec::new(),
                        false,
                    );
                }
            }
        }
    }
    result
}
