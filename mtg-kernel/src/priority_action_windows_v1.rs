//! Per-seat priority-window rules for training (priority windows S0).
//!
//! `HarnessSurfaceV2` in `HarnessV2` mode passes for a player at every
//! priority window in upkeep, draw, beginning of combat, combat damage, end
//! of combat and the end step, after the player's own fresh stack item, and
//! after a player's one combat action per round. A seat on an action-window
//! rule is handed such a window instead whenever it has something to do
//! there ([`offer_v1`]). The HarnessV2 bookkeeping still runs in full for
//! every seat, so the surface columns of the model input keep their trained
//! meaning, and a seat that passes at every such window plays today's game.
//!
//! [`SeatPriorityWindowsV1::ActionWindowsV1`] also replaces today's rule for
//! mana-only windows (a window whose only options besides Pass are mana
//! abilities): it is offered only when tapping could make something castable
//! ([`mana_enables_action_v1`]), in every step.
//!
//! The mana test searches the activations autopay does not make (the engine's
//! own autopay source list decides), each run by the engine on a cloned
//! state. A printed cost of tapping two permanents (Birchlore Rangers) is
//! activated with each pair that can pay it, as the legal-action menu lists
//! it.
//!
//! Hand-blind: every test reads only the acting player's own legal options as
//! the rules engine lists them. Nothing here is a judgment about what is
//! worth casting.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;

use crate::engine::{self, Action, Decision};
use crate::ids::{ObjectId, PlayerId};
use crate::state::{GameState, Step};

/// Session and replay configuration for ordinary Pauper episodes with
/// explicit per-seat access to all engine priority windows.
pub mod pauper_full_v1;

/// Only the checked Pauper session builder can issue this rule. The shared
/// episode and search configuration readers retain their existing vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PauperFullSeatV1(());

/// One seat's priority-window rule. The episode field is absent for today's
/// surface; `HarnessV2` is the same thing spelled out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SeatPriorityWindowsV1 {
    /// Today's surface exactly. It passes a window whose only choice is to plot
    /// a card (#1708).
    #[default]
    #[serde(rename = "harness-v2")]
    HarnessV2,
    /// A window wherever the seat has a real action, in every step and while
    /// holding priority, plus mana-only windows that pass the mana test. That
    /// test looks for a castable spell or a usable ability after tapping. It
    /// doesn't look for a plot or a land to play after tapping, for a payment
    /// that a resolving spell or ability will ask for, or at what a tap does by
    /// itself, such as a sacrifice. It can also miss what only a second source
    /// with the same card, color and cost target opens, if the first one's mana
    /// leaves no room for it. In builds without the Eternal cards it can miss
    /// what only an ordinary mana source tapped by hand opens, because
    /// automatic payment would spend another source or floating mana on a paid
    /// mana ability, or because the source is then tapped (#1708).
    #[serde(rename = "action-windows-v1")]
    ActionWindowsV1,
    /// [`Self::ActionWindowsV1`]'s test, applied only in the end step: for
    /// the non-active player, or for either player while the stack is not
    /// empty. Every other window is HarnessV2's.
    #[serde(rename = "action-windows-end-step-v1")]
    ActionWindowsEndStepV1,
    /// The shared engine-window mode requires this selection in both seats.
    #[serde(rename = "engine-windows-v1")]
    EngineWindowsV1,
    /// In memory only. Persist the episode and seat mask through
    /// [`pauper_full_v1::PauperPriorityEpisodeV1`].
    #[serde(skip)]
    PauperFullV1(PauperFullSeatV1),
}

impl SeatPriorityWindowsV1 {
    pub const fn is_harness_v2(self) -> bool {
        matches!(self, Self::HarnessV2)
    }
}

/// The candidate lists of one raw `Decision::CastSpellOrPass`.
#[derive(Clone, Copy)]
pub struct PriorityOptionsV1<'a> {
    pub player: PlayerId,
    pub castable_spells: &'a [ObjectId],
    pub mana_abilities: &'a [ObjectId],
    pub land_drops: &'a [ObjectId],
    pub activatable_abilities: &'a [(ObjectId, u8)],
    pub plot_actions: &'a [ObjectId],
}

impl PriorityOptionsV1<'_> {
    /// Raw decision buckets. At a live window, check the host as well:
    /// chapter I can share the activated-ability list with non-mana actions.
    pub fn has_real_action(&self) -> bool {
        self.has_non_activation() || !self.activatable_abilities.is_empty()
    }

    fn has_non_activation(&self) -> bool {
        !self.castable_spells.is_empty()
            || !self.land_drops.is_empty()
            || !self.plot_actions.is_empty()
    }

    pub fn is_mana_only(&self) -> bool {
        !self.has_real_action() && !self.mana_abilities.is_empty()
    }
}

/// Simulated activations allowed per window. Reaching it offers the window.
pub const MANA_TEST_ACTIVATION_CAP_V1: u32 = 64;

/// The mana test's outcome, with its cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ManaTestV1 {
    pub enables: bool,
    pub cap_reached: bool,
    pub activations: u32,
    /// Hand-only sources considered at the root.
    pub hand_only_sources: u32,
}

/// Whether the HarnessV2 window that `rule` would otherwise pass for
/// `options.player` is handed to the seat. `state` is the live state at the
/// pending decision; it is only read.
pub fn offer_v1(
    rule: SeatPriorityWindowsV1,
    state: &GameState,
    options: &PriorityOptionsV1,
) -> bool {
    match rule {
        SeatPriorityWindowsV1::HarnessV2 | SeatPriorityWindowsV1::EngineWindowsV1 => false,
        SeatPriorityWindowsV1::PauperFullV1(_) => true,
        SeatPriorityWindowsV1::ActionWindowsV1 => has_action_or_enabling_mana_v1(state, options),
        SeatPriorityWindowsV1::ActionWindowsEndStepV1 => {
            end_step_scope_v1(state, options.player)
                && has_action_or_enabling_mana_v1(state, options)
        }
    }
}

/// Whether `rule` takes back a window HarnessV2 would surface: an
/// `ActionWindowsV1` seat's mana-only window that fails the mana test.
pub fn withhold_v1(
    rule: SeatPriorityWindowsV1,
    state: &GameState,
    options: &PriorityOptionsV1,
) -> bool {
    rule == SeatPriorityWindowsV1::ActionWindowsV1
        && (!options.mana_abilities.is_empty() || !options.activatable_abilities.is_empty())
        && !has_action_or_enabling_mana_v1(state, options)
}

/// [`SeatPriorityWindowsV1::ActionWindowsEndStepV1`]'s scope.
pub fn end_step_scope_v1(state: &GameState, player: PlayerId) -> bool {
    state.step == Step::End && (player != state.active_player || !state.stack.is_empty())
}

// None means a non-mana activation is available. An overlapping Saga
// tap can be the only usable ability of the land (e.g. one open C slot).
// Include that source once, even when its printed tap is listed too.
fn mana_sources_if_only_taps<'a>(
    state: &GameState,
    player: PlayerId,
    mana: &'a [ObjectId],
    abilities: &[(ObjectId, u8)],
) -> Option<Cow<'a, [ObjectId]>> {
    if abilities.is_empty() {
        return Some(Cow::Borrowed(mana));
    }
    #[cfg(feature = "eternal-fixtures")]
    {
        let mut sources = Cow::Borrowed(mana);
        for &(id, index) in abilities {
            if index != crate::eternal_vintage_v1::SAGA_MANA_INDEX
                || !engine::separate_saga_tap(state, player, id)
            {
                return None;
            }
            if !sources.contains(&id) {
                sources.to_mut().push(id);
            }
        }
        Some(sources)
    }
    #[cfg(not(feature = "eternal-fixtures"))]
    {
        let _ = (state, player);
        None
    }
}

// Window decisions need the same search and activation budget, but never
// the diagnostic pass over the root sources.
fn has_action_or_enabling_mana_v1(state: &GameState, options: &PriorityOptionsV1) -> bool {
    if options.has_non_activation() {
        return true;
    }
    let Some(sources) = mana_sources_if_only_taps(
        state,
        options.player,
        options.mana_abilities,
        options.activatable_abilities,
    ) else {
        return true;
    };
    !sources.is_empty()
        && search_from_sources_v1(
            state,
            options.player,
            &sources,
            false,
            &mut ManaTestV1::default(),
        )
}

/// One mana activation the player could make now.
struct ManaActivationV1 {
    action: Action,
}

#[cfg(test)]
thread_local! {
    static AUTOPAY_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HAND_ONLY_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The (source, color) pairs autopay can pay with for `player` right now,
/// read from the engine itself: `mana::gather_sources_for_spell` for a
/// noncreature and for a creature spell (some sources pay creature spells
/// only). The mana test skips an activation of one of these pairs without a
/// cost target, because autopay can already use its mana for a spell. Every
/// other activation (a sacrifice or life cost, a paid filtering ability, a
/// cost that taps or sacrifices another object, mana autopay only gives a
/// spell with particular subtypes) is searched. Searching an activation
/// autopay could have made is never wrong, only slower.
///
/// Skipping one can miss a play (#1708). For a paid mana ability autopay may
/// spend another source or floating mana that a spell needs, where the player
/// could tap this source by hand and pay with its mana. And a spell can need
/// the source to be tapped: Luminous Rebuke costs less for a tapped creature.
///
/// Builds with `eternal-fixtures` skip nothing: their cards add mana on a tap
/// outside the payment planner (Utopia Sprawl, Wild Growth: the eternal hooks
/// of `engine::activate_mana_ability_for`), so a source autopay lists can make
/// more by hand there. The default build has no such hook.
fn autopay_pairs_v1(
    state: &GameState,
    player: PlayerId,
) -> Vec<(ObjectId, crate::mana::ManaColor)> {
    #[cfg(test)]
    AUTOPAY_CALLS.set(AUTOPAY_CALLS.get() + 1);
    if cfg!(feature = "eternal-fixtures") {
        return Vec::new();
    }
    let mut pairs = Vec::new();
    for creature_spell in [false, true] {
        for source in crate::mana::gather_sources_for_spell(player, state, creature_spell) {
            for &color in &source.choices {
                if !pairs.contains(&(source.id, color)) {
                    pairs.push((source.id, color));
                }
            }
        }
    }
    pairs
}

/// Whether any listed activation of `id` is one autopay cannot make.
fn hand_only_source_v1(
    state: &GameState,
    player: PlayerId,
    id: ObjectId,
    autopay: &[(ObjectId, crate::mana::ManaColor)],
) -> bool {
    #[cfg(test)]
    HAND_ONLY_CALLS.set(HAND_ONLY_CALLS.get() + 1);
    let (choices, replaced) = engine::mana_activation_choices_v1(player, id, state);
    !replaced.is_empty()
        || !engine::separate_mana_choices_v1(player, id, state).is_empty()
        || choices.into_iter().any(|choice| {
            !engine::mana_ability_cost_targets_for_choice(player, id, choice, state).is_empty()
                || !autopay.contains(&(id, choice))
        })
}

fn activations_v1(
    state: &GameState,
    player: PlayerId,
    sources: &[ObjectId],
    all_sources: bool,
) -> Vec<ManaActivationV1> {
    let mut out = Vec::new();
    let mut seen_keys = Vec::new();
    let mut seen_grants = Vec::new();
    let mut seen_replaced = Vec::new();
    let autopay = if all_sources {
        Vec::new()
    } else {
        autopay_pairs_v1(state, player)
    };
    let mut ordered = sources.to_vec();
    ordered.sort();
    let combat = &state.engine.combat;
    for id in ordered {
        // A particular attacker or blocker may be needed for a later action.
        let in_combat = combat.attackers.contains(&id)
            || combat
                .blocked_by
                .iter()
                .any(|(_, blockers)| blockers.contains(&id));
        let source = (state.objects.get(id).card_def, in_combat.then_some(id));
        let (mut choices, replaced) = engine::mana_activation_choices_v1(player, id, state);
        // Usually one color means one bare tap. Tablet also has a
        // restricted double tap in that same color.
        let single_choice = engine::single_mana_choice_v1(player, id, state, choices.len());
        // A printed cost of tapping two permanents (`ManaAbilityCostDef::
        // TapTwoControlledPermanentsWithSubtypeV1`, Birchlore Rangers): each
        // printed color with each unordered pair that can pay, exactly as
        // `rl::for_each_mana_action` lists them. No other action activates
        // that ability, and autopay never pays it, so none is skipped. What
        // is left of `choices` is the source's granted tap mana, which takes
        // the one-object path below.
        if let Some(candidates) = engine::two_object_mana_cost_candidates(state, player, id) {
            let pair_choices = engine::two_object_mana_cost_choices(state, player, id);
            for &choice in pair_choices.as_slice() {
                for (index, &first) in candidates.iter().enumerate() {
                    for &second in &candidates[index + 1..] {
                        let key = (source, choice, [Some(first), Some(second)]);
                        if !seen_keys.contains(&key) {
                            seen_keys.push(key);
                            out.push(ManaActivationV1 {
                                action: Action::ActivateManaAbilityWithTwoCostTargetsV1(
                                    id,
                                    choice,
                                    [first, second],
                                ),
                            });
                        }
                    }
                }
            }
            let granted = engine::granted_tap_mana_choices(state, id);
            choices.retain(|color| granted.contains(color));
        }
        for &choice in &choices {
            let targets = engine::mana_ability_cost_targets_for_choice(player, id, choice, state);
            if !all_sources && targets.is_empty() && autopay.contains(&(id, choice)) {
                continue;
            }
            if targets.is_empty() {
                let key = (source, choice, [None, None]);
                if !seen_keys.contains(&key) {
                    seen_keys.push(key);
                    #[cfg(feature = "popular-202612-fixtures")]
                    if choice == crate::mana::ManaColor::R
                        && crate::popular_w07_v1::tablet(state, id)
                    {
                        if crate::popular_w07_v1::tablet_single_fits(state, player, id) {
                            out.push(ManaActivationV1 {
                                action: Action::ActivateManaAbility(id),
                            });
                        }
                        out.push(ManaActivationV1 {
                            action: Action::ActivateManaAbilityChoice(id, choice),
                        });
                        continue;
                    }
                    let action = if single_choice {
                        Action::ActivateManaAbility(id)
                    } else {
                        Action::ActivateManaAbilityChoice(id, choice)
                    };
                    out.push(ManaActivationV1 { action });
                }
            } else {
                for &target in &targets {
                    let key = (source, choice, [Some(target), None]);
                    if !seen_keys.contains(&key) {
                        seen_keys.push(key);
                        out.push(ManaActivationV1 {
                            action: Action::ActivateManaAbilityWithCostTarget(id, choice, target),
                        });
                    }
                }
            }
        }
        // A paid or restricted activation of the same color cannot stand
        // in for the plain tap when exploring responses.
        for &color in engine::separate_mana_choices_v1(player, id, state).as_slice() {
            let key = (source, color);
            if !seen_grants.contains(&key) {
                seen_grants.push(key);
                #[cfg(feature = "eternal-fixtures")]
                if color == crate::mana::ManaColor::C
                    && crate::eternal_vintage_v1::has_saga_mana(state, id)
                {
                    out.push(ManaActivationV1 {
                        action: Action::ActivateAbility(
                            id,
                            crate::eternal_vintage_v1::SAGA_MANA_INDEX,
                        ),
                    });
                    continue;
                }
                out.push(ManaActivationV1 {
                    action: Action::ActivateLandTypeManaV1(id, color),
                });
            }
        }
        for (ability, target) in replaced {
            let key = (source, ability, target);
            if !seen_replaced.contains(&key) {
                seen_replaced.push(key);
                out.push(ManaActivationV1 {
                    action: Action::ActivateReplacedManaAbilityV1(id, ability, target),
                });
            }
        }
    }
    out
}

/// The mana test: is there a sequence of mana activations of hand-only
/// sources (`all_sources`: of every listed source, a measurement variant)
/// after which the engine lists a castable spell or a non-mana activated
/// ability for `player`? Each step is the engine's own: the activation is
/// applied with `engine::step` to a clone of the state and the next decision
/// is computed with `engine::advance_until_decision`. Sources of the same card
/// that are neither attacking nor blocking are grouped by color and cost-target object
/// (for a two-object cost, by color and the pair of objects tapped).
/// Attackers and blockers are tried individually. States already seen are
/// skipped. Past [`MANA_TEST_ACTIVATION_CAP_V1`]
/// activations the answer is "enables" (the window is offered).
pub fn mana_enables_action_v1(
    state: &GameState,
    player: PlayerId,
    mana_abilities: &[ObjectId],
    all_sources: bool,
) -> ManaTestV1 {
    let autopay = autopay_pairs_v1(state, player);
    let mut test = ManaTestV1 {
        hand_only_sources: mana_abilities
            .iter()
            .filter(|&&id| all_sources || hand_only_source_v1(state, player, id, &autopay))
            .count() as u32,
        ..ManaTestV1::default()
    };
    test.enables = search_from_sources_v1(state, player, mana_abilities, all_sources, &mut test);
    test
}

fn search_from_sources_v1(
    state: &GameState,
    player: PlayerId,
    mana_abilities: &[ObjectId],
    all_sources: bool,
    test: &mut ManaTestV1,
) -> bool {
    let root = activations_v1(state, player, mana_abilities, all_sources);
    if root.is_empty() {
        return false;
    }
    let mut seen = vec![state.state_hash()];
    search_v1(state, player, root, all_sources, &mut seen, test)
}

fn search_v1(
    state: &GameState,
    player: PlayerId,
    activations: Vec<ManaActivationV1>,
    all_sources: bool,
    seen: &mut Vec<u64>,
    test: &mut ManaTestV1,
) -> bool {
    for activation in activations {
        if test.activations >= MANA_TEST_ACTIVATION_CAP_V1 {
            test.cap_reached = true;
            return true;
        }
        test.activations += 1;
        let mut next = state.clone();
        if engine::step(&mut next, activation.action).is_err() {
            continue;
        }
        match engine::advance_until_decision(&mut next) {
            Decision::CastSpellOrPass {
                player: asked,
                castable_spells,
                mana_abilities,
                activatable_abilities,
                ..
            } if asked == player => {
                if !castable_spells.is_empty() {
                    return true;
                }
                let Some(sources) = mana_sources_if_only_taps(
                    &next,
                    player,
                    &mana_abilities,
                    &activatable_abilities,
                ) else {
                    return true;
                };
                let hash = next.state_hash();
                if seen.contains(&hash) {
                    continue;
                }
                seen.push(hash);
                let deeper = activations_v1(&next, player, &sources, all_sources);
                if !deeper.is_empty() && search_v1(&next, player, deeper, all_sources, seen, test) {
                    return true;
                }
            }
            // A mana ability that hands the game to anything other than this
            // player's next priority window (a trigger, a choice, the game
            // ending) is something the player can do: offer the window.
            _ => return true,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_def;
    use crate::state::Zone;
    use crate::surface::{SuppressionReason, SurfaceDecision};
    use crate::surface_v2::{HarnessSurfaceV2, PriorityModeV1, SuppressionAuditMode};

    fn game() -> GameState {
        GameState::new_from_libraries(&[], &[], |c| format!("card-{c}"), 1)
    }

    fn mana_only_options(player: PlayerId, sources: &[ObjectId]) -> PriorityOptionsV1<'_> {
        PriorityOptionsV1 {
            player,
            castable_spells: &[],
            mana_abilities: sources,
            land_drops: &[],
            activatable_abilities: &[],
            plot_actions: &[],
        }
    }

    /// The mana test answers the decision its world stands at, as the
    /// harness calls it right after its driver exposed that decision: a
    /// world a test set up by hand has that decision issued on a copy.
    fn mana_test(
        state: &GameState,
        player: PlayerId,
        sources: &[ObjectId],
        all_sources: bool,
    ) -> ManaTestV1 {
        let mut issued = state.clone();
        crate::engine::issue_standing_decision_v1(&mut issued).unwrap();
        let result = mana_enables_action_v1(&issued, player, sources, all_sources);
        if !all_sources && !sources.is_empty() {
            let options = mana_only_options(player, sources);
            let rule = SeatPriorityWindowsV1::ActionWindowsV1;
            assert_eq!(offer_v1(rule, &issued, &options), result.enables);
            assert_eq!(withhold_v1(rule, &issued, &options), !result.enables);
        }
        result
    }

    fn put(
        state: &mut GameState,
        player: PlayerId,
        name: &str,
        zone: crate::state::Zone,
    ) -> ObjectId {
        let card =
            card_def::card_id_by_name(name).unwrap_or_else(|| panic!("{name} not in CARD_DEFS"));
        let id = state.objects.push(crate::state::GameObject {
            card_def: card,
            name: name.to_string(),
            owner: player,
            controller: player,
            zone,
            tapped: false,
            summoning_sick: false,
            damage: 0,
            counters: Default::default(),
            attachments: Vec::new(),
            v4: crate::state::ObjectStateV4::from_card_def(card),
            spell_copy_origin: None,
            plotted_turn: None,
            zone_change_count: 0,
        });
        match zone {
            Zone::Battlefield => state.players[player.index()].battlefield.push(id),
            Zone::Hand => state.players[player.index()].hand.push(id),
            other => panic!("fixture zone {other:?}"),
        }
        id
    }

    /// `player` holds priority in `step` of `active`'s turn.
    fn at(state: &mut GameState, step: Step, active: PlayerId, player: PlayerId) {
        state.step = step;
        state.active_player = active;
        state.priority_player = player;
    }

    fn surface(rules: [SeatPriorityWindowsV1; 2]) -> HarnessSurfaceV2 {
        let mut surface = HarnessSurfaceV2::new();
        surface.set_action_window_seats_v1(rules).unwrap();
        surface
    }

    const P0_ACTS: [SeatPriorityWindowsV1; 2] = [
        SeatPriorityWindowsV1::ActionWindowsV1,
        SeatPriorityWindowsV1::HarnessV2,
    ];
    const P0_END_STEP: [SeatPriorityWindowsV1; 2] = [
        SeatPriorityWindowsV1::ActionWindowsEndStepV1,
        SeatPriorityWindowsV1::HarnessV2,
    ];

    /// The player asked, when the decision is a priority window in `step_now`.
    fn asked(decision: &SurfaceDecision, step_now: Step, state: &GameState) -> Option<PlayerId> {
        match decision {
            SurfaceDecision::Decision(Decision::CastSpellOrPass { player, .. })
                if state.step == step_now =>
            {
                Some(*player)
            }
            _ => None,
        }
    }

    #[test]
    fn an_instant_in_upkeep_is_offered_to_an_action_seat_only() {
        let fixture = || {
            let mut state = game();
            put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
            put(&mut state, PlayerId::P0, "Mountain", Zone::Battlefield);
            at(&mut state, Step::Upkeep, PlayerId::P0, PlayerId::P0);
            state
        };
        let mut state = fixture();
        let mut ruled = surface(P0_ACTS);
        let decision = ruled.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Upkeep, &state), Some(PlayerId::P0));
        assert_eq!(ruled.engine_window_v1(), Some(SuppressionReason::StepGated));
        assert!(ruled.suppressions().is_empty());

        let mut state = fixture();
        let mut plain = HarnessSurfaceV2::new();
        let decision = plain.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Upkeep, &state), None);
        assert_eq!(plain.suppressions()[0].reason, SuppressionReason::StepGated);
    }

    #[test]
    fn a_gated_window_with_only_lands_to_tap_is_passed_for_an_action_seat() {
        let mut state = game();
        let mountain = put(&mut state, PlayerId::P0, "Mountain", Zone::Battlefield);
        at(&mut state, Step::Upkeep, PlayerId::P0, PlayerId::P0);
        let test = mana_test(&state, PlayerId::P0, &[mountain], false);
        if !cfg!(feature = "eternal-fixtures") {
            assert_eq!(test.hand_only_sources, 0);
        }
        assert!(!test.enables);
        let mut ruled = surface(P0_ACTS);
        let decision = ruled.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Upkeep, &state), None);
        assert_eq!(ruled.suppressions()[0].reason, SuppressionReason::StepGated);
    }

    #[test]
    fn window_checks_skip_the_diagnostic_source_scan() {
        let player = PlayerId::P0;
        let mut state = game();
        let first = put(&mut state, player, "Tinder Wall", Zone::Battlefield);
        let second = put(&mut state, player, "Tinder Wall", Zone::Battlefield);
        put(&mut state, player, "Lightning Bolt", Zone::Hand);
        at(&mut state, Step::Main1, player, player);
        engine::issue_standing_decision_v1(&mut state).unwrap();
        let before = state.clone();
        let sources = [second, first];
        let options = mana_only_options(player, &sources);
        let rule = SeatPriorityWindowsV1::ActionWindowsV1;

        // Either Wall pays for Bolt immediately. The search groups them,
        // while the diagnostic must count both physical sources.
        AUTOPAY_CALLS.set(0);
        HAND_ONLY_CALLS.set(0);
        assert!(offer_v1(rule, &state, &options));
        assert_eq!((AUTOPAY_CALLS.get(), HAND_ONLY_CALLS.get()), (1, 0));
        assert!(!withhold_v1(rule, &state, &options));
        assert_eq!((AUTOPAY_CALLS.get(), HAND_ONLY_CALLS.get()), (2, 0));
        let expected = ManaTestV1 {
            enables: true,
            cap_reached: false,
            activations: 1,
            hand_only_sources: 2,
        };
        let diagnostic = mana_enables_action_v1(&state, player, &sources, false);
        assert_eq!(diagnostic, expected);
        assert_eq!(HAND_ONLY_CALLS.get(), 2);
        let all = mana_enables_action_v1(&state, player, &sources, true);
        assert_eq!(all, expected);
        assert_eq!(state, before);
    }

    #[test]
    fn exhausting_exactly_64_activations_does_not_offer_the_window() {
        let player = PlayerId::P0;
        let mut state = game();
        at(&mut state, Step::Main1, player, player);
        let mut sources = Vec::new();
        for name in ["Forest", "Island", "Mountain", "Swamp", "Llanowar Elves"] {
            sources.push(put(&mut state, player, name, Zone::Battlefield));
            if sources.len() < 4 {
                continue;
            }
            // Order is in the event history. Four distinct taps exhaust
            // 4 + 12 + 24 + 24 paths. Only a fifth source needs a 65th try.
            let capped = sources.len() == 5;
            let all = mana_test(&state, player, &sources, true);
            assert_eq!(
                all,
                ManaTestV1 {
                    enables: capped,
                    cap_reached: capped,
                    activations: 64,
                    hand_only_sources: sources.len() as u32,
                }
            );
            let ordinary = mana_test(&state, player, &sources, false);
            if cfg!(feature = "eternal-fixtures") {
                assert_eq!(ordinary, all);
            } else {
                assert_eq!(ordinary, ManaTestV1::default());
            }
        }
    }

    #[test]
    fn the_end_step_rule_offers_the_opponents_end_step_only() {
        let fixture = |step: Step, active: PlayerId| {
            let mut state = GameState::new_from_libraries_with_starting_player_v1(
                &[],
                &[],
                |c| format!("card-{c}"),
                1,
                active,
            );
            put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
            put(&mut state, PlayerId::P0, "Mountain", Zone::Battlefield);
            at(&mut state, step, active, PlayerId::P0);
            state
        };
        let mut state = fixture(Step::End, PlayerId::P1);
        let mut ruled = surface(P0_END_STEP);
        let decision = ruled.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::End, &state), Some(PlayerId::P0));
        assert_eq!(ruled.engine_window_v1(), Some(SuppressionReason::StepGated));
        for (step, active) in [(Step::End, PlayerId::P0), (Step::Upkeep, PlayerId::P0)] {
            let mut state = fixture(step, active);
            let mut ruled = surface(P0_END_STEP);
            let decision = ruled.next_decision(&mut state);
            assert_eq!(asked(&decision, step, &state), None, "{step:?}");
            assert_eq!(ruled.suppressions()[0].reason, SuppressionReason::StepGated);
        }
    }

    #[test]
    fn a_hand_only_source_that_can_pay_a_spell_passes_the_mana_test() {
        let mut state = game();
        put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
        let petal = put(&mut state, PlayerId::P0, "Lotus Petal", Zone::Battlefield);
        at(&mut state, Step::Main1, PlayerId::P0, PlayerId::P0);
        let test = mana_test(&state, PlayerId::P0, &[petal], false);
        assert_eq!(test.hand_only_sources, 1, "Lotus Petal pays only by hand");
        assert!(test.enables);
        assert!(!test.cap_reached);
        assert!(test.activations >= 1);

        // The surface keeps this mana-only main-phase window, as today.
        let mut ruled = surface(P0_ACTS);
        let decision = ruled.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Main1, &state), Some(PlayerId::P0));
        assert!(ruled.suppressions().is_empty());
    }

    #[test]
    fn a_hand_only_source_in_upkeep_is_offered_when_it_pays_an_instant() {
        let mut state = game();
        put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
        put(&mut state, PlayerId::P0, "Lotus Petal", Zone::Battlefield);
        at(&mut state, Step::Upkeep, PlayerId::P0, PlayerId::P0);
        let mut ruled = surface(P0_ACTS);
        let decision = ruled.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Upkeep, &state), Some(PlayerId::P0));
        assert_eq!(ruled.engine_window_v1(), Some(SuppressionReason::StepGated));
    }

    #[test]
    fn a_mana_only_window_that_enables_nothing_is_passed_for_an_action_seat() {
        let fixture = || {
            let mut state = game();
            put(&mut state, PlayerId::P0, "Lotus Petal", Zone::Battlefield);
            at(&mut state, Step::Main1, PlayerId::P0, PlayerId::P0);
            state
        };
        let mut state = fixture();
        let petal = state.players[0].battlefield[0];
        assert!(!mana_test(&state, PlayerId::P0, &[petal], false).enables);
        let mut ruled = surface(P0_ACTS);
        ruled.next_decision(&mut state);
        let first = &ruled.suppressions()[0];
        assert_eq!(first.reason, SuppressionReason::NoRealOption);
        assert!(
            first.auto_action.contains("mana test failed"),
            "{}",
            first.auto_action
        );

        // Today's surface asks it; so does the end-step rule (main phases
        // are today's there).
        for rules in [[SeatPriorityWindowsV1::HarnessV2; 2], P0_END_STEP] {
            let mut state = fixture();
            let mut other = surface(rules);
            let decision = other.next_decision(&mut state);
            assert_eq!(asked(&decision, Step::Main1, &state), Some(PlayerId::P0));
            assert!(other.suppressions().is_empty());
        }
    }

    #[test]
    fn rules_are_refused_with_engine_windows_and_beside_a_flagged_seat() {
        let mut engine = HarnessSurfaceV2::new_with_priority_mode_v1(
            PriorityModeV1::EngineWindowsV1,
            SuppressionAuditMode::Off,
        );
        assert!(engine.set_action_window_seats_v1(P0_ACTS).is_err());
        assert!(engine
            .set_action_window_seats_v1([SeatPriorityWindowsV1::HarnessV2; 2])
            .is_ok());

        let mut flagged = HarnessSurfaceV2::new();
        flagged.set_engine_window_seats_v1([true, false]).unwrap();
        assert!(flagged.set_action_window_seats_v1(P0_ACTS).is_err());
        assert!(flagged
            .set_action_window_seats_v1([
                SeatPriorityWindowsV1::HarnessV2,
                SeatPriorityWindowsV1::ActionWindowsV1,
            ])
            .is_ok());
        assert!(flagged.set_engine_window_seats_v1([false, true]).is_err());
    }

    #[test]
    fn full_priority_is_not_a_shared_rule_name() {
        let full = SeatPriorityWindowsV1::PauperFullV1(PauperFullSeatV1(()));
        assert!(serde_json::to_string(&full).is_err());
        for name in ["PauperFullV1", "pauper-full-v1", "full-priority-v1"] {
            assert!(
                serde_json::from_value::<SeatPriorityWindowsV1>(serde_json::json!(name)).is_err()
            );
        }
    }

    #[test]
    fn rule_names_are_the_config_strings() {
        for (rule, name) in [
            (SeatPriorityWindowsV1::HarnessV2, "\"harness-v2\""),
            (
                SeatPriorityWindowsV1::ActionWindowsV1,
                "\"action-windows-v1\"",
            ),
            (
                SeatPriorityWindowsV1::ActionWindowsEndStepV1,
                "\"action-windows-end-step-v1\"",
            ),
        ] {
            assert_eq!(serde_json::to_string(&rule).unwrap(), name);
            assert_eq!(
                serde_json::from_str::<SeatPriorityWindowsV1>(name).unwrap(),
                rule
            );
        }
    }

    /// Review finding 1: a land whose primary ability autopay uses can still
    /// have a paid ability that only a hand activation reaches (Heap Gate's
    /// colored mana); the mana test must try it.
    #[test]
    fn a_paid_ability_of_an_automatic_land_is_tried_by_the_mana_test() {
        let mut state = game();
        put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
        let gate = put(&mut state, PlayerId::P0, "Heap Gate", Zone::Battlefield);
        let island = put(&mut state, PlayerId::P0, "Island", Zone::Battlefield);
        at(&mut state, Step::Main1, PlayerId::P0, PlayerId::P0);
        let test = mana_test(&state, PlayerId::P0, &[gate, island], false);
        assert!(test.enables, "{test:?}");
        let mut ruled = surface(P0_ACTS);
        let decision = ruled.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Main1, &state), Some(PlayerId::P0));
        assert!(ruled.suppressions().is_empty());
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn empty_autopay_pairs_still_search_a_blue_sprawl_on_a_forest() {
        use crate::mana::ManaColor;

        let player = PlayerId::P0;
        let mut state = game();
        let forest = put(&mut state, player, "Forest", Zone::Battlefield);
        let sprawl = put(&mut state, player, "Utopia Sprawl", Zone::Battlefield);
        state.objects.get_mut(sprawl).v4.chosen_color = Some(ManaColor::U);
        state.attach_object_exact(sprawl, 0, forest, 0).unwrap();
        let ponder = put(&mut state, player, "Ponder", Zone::Hand);
        at(&mut state, Step::Main1, player, player);
        let Decision::CastSpellOrPass {
            player: asked,
            castable_spells,
            mana_abilities,
            land_drops,
            activatable_abilities,
            plot_actions,
        } = engine::advance_until_decision(&mut state)
        else {
            panic!("expected main phase priority");
        };
        assert_eq!(asked, player);
        assert_eq!(state.step, Step::Main1);
        assert!(castable_spells.is_empty() && activatable_abilities.is_empty());
        assert!(land_drops.is_empty() && plot_actions.is_empty());
        assert_eq!(mana_abilities, [forest]);
        assert_eq!(state.players[0].mana_pool, [0; 6]);
        assert!(state.players[0].restricted_mana_pool.0.is_empty());
        assert!(autopay_pairs_v1(&state, player).is_empty());
        assert_eq!(
            mana_test(&state, player, &mana_abilities, false),
            ManaTestV1 {
                enables: true,
                cap_reached: false,
                activations: 1,
                hand_only_sources: 1,
            }
        );

        engine::step(&mut state, Action::ActivateManaAbility(forest)).unwrap();
        assert_eq!(state.players[0].mana_pool[ManaColor::U.pool_index()], 1);
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: next, castable_spells, .. }
                if next == player && castable_spells == [ponder]
        ));
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn replaced_mana_tap_keeps_the_window_to_sacrifice_and_reanimate() {
        use crate::engine::ReplacedManaAbilityV1::Printed;
        use crate::mana::ManaColor;
        for actor in [PlayerId::P0, PlayerId::P1] {
            for replacement in ["Contamination", "Damping Sphere"] {
                let mut state = game();
                let tower = put(&mut state, actor, "Phyrexian Tower", Zone::Battlefield);
                let victim = put(&mut state, actor, "Faerie Miscreant", Zone::Battlefield);
                put(&mut state, actor.opponent(), replacement, Zone::Battlefield);
                let spell = put(&mut state, actor, "Reanimate", Zone::Hand);
                at(&mut state, Step::Main1, actor, actor);
                // Sphere gives C on either tap. Supply the black pip so only
                // the availability of a target distinguishes the two branches.
                if replacement == "Damping Sphere" {
                    state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 1;
                }
                let sacrifice = Action::ActivateReplacedManaAbilityV1(
                    tower,
                    Printed(ManaColor::B),
                    Some(victim),
                );
                // Eternal searches even the ordinary tap that autopay can use.
                // Only the sacrifice puts a target for Reanimate in a graveyard.
                let search: Vec<_> = activations_v1(&state, actor, &[tower], false)
                    .into_iter()
                    .map(|entry| entry.action)
                    .collect();
                assert_eq!(search, [Action::ActivateManaAbility(tower), sacrifice]);
                for (action, can_cast) in search.into_iter().zip([false, true]) {
                    let mut game = state.clone();
                    engine::issue_and_step_for_test(&mut game, action).unwrap();
                    let Decision::CastSpellOrPass {
                        castable_spells, ..
                    } = engine::advance_until_decision(&mut game)
                    else {
                        panic!("expected priority after tapping Tower");
                    };
                    assert_eq!(castable_spells.contains(&spell), can_cast);
                }
                let result = mana_test(&state, actor, &[tower], false);
                assert!(result.enables && !result.cap_reached);
                assert_eq!(result.hand_only_sources, 1);
                let mut rules = [SeatPriorityWindowsV1::HarnessV2; 2];
                rules[actor.index()] = SeatPriorityWindowsV1::ActionWindowsV1;
                let decision = surface(rules).next_decision(&mut state);
                assert_eq!(asked(&decision, Step::Main1, &state), Some(actor));
            }
        }
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn a_free_forest_tap_keeps_the_response_window_without_filter_mana() {
        use crate::mana::ManaColor;
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut state = game();
            let land = put(
                &mut state,
                actor,
                "Talon Gates of Madara",
                Zone::Battlefield,
            );
            put(&mut state, actor, "Veil of Summer", Zone::Hand);
            at(&mut state, Step::Upkeep, actor.opponent(), actor);
            assert!(!mana_test(&state, actor, &[land], false).enables);
            put(
                &mut state,
                actor.opponent(),
                "Yavimaya, Cradle of Growth",
                Zone::Battlefield,
            );
            let mut offered = Vec::new();
            crate::rl::for_each_mana_action(&state, actor, actor.into(), land, |_, action| {
                offered.push(action);
                Ok(())
            })
            .unwrap();
            assert_eq!(
                offered,
                [
                    Action::ActivateManaAbility(land),
                    Action::ActivateLandTypeManaV1(land, ManaColor::G),
                ]
            );
            for all in [false, true] {
                let search: Vec<_> = activations_v1(&state, actor, &[land], all)
                    .into_iter()
                    .map(|entry| entry.action)
                    .collect();
                assert_eq!(search, offered);
                assert!(mana_test(&state, actor, &[land], all).enables);
            }
            let mut rules = [SeatPriorityWindowsV1::HarnessV2; 2];
            rules[actor.index()] = SeatPriorityWindowsV1::ActionWindowsV1;
            let decision = surface(rules).next_decision(&mut state);
            assert_eq!(asked(&decision, Step::Upkeep, &state), Some(actor));
        }
    }

    #[cfg(feature = "popular-202612-fixtures")]
    #[test]
    fn tablet_search_matches_the_legal_taps_at_the_red_pool_limit() {
        use crate::mana::ManaColor;

        let player = PlayerId::P0;
        let mut state = game();
        let tablet = put(&mut state, player, "Tablet of Discovery", Zone::Battlefield);
        at(&mut state, Step::Main1, player, player);
        for red in [254, 255] {
            state.players[0].mana_pool[ManaColor::R.pool_index()] = red;
            let mut menu = Vec::new();
            crate::rl::for_each_mana_action(&state, player, player.into(), tablet, |_, action| {
                menu.push(action);
                Ok(())
            })
            .unwrap();
            assert_eq!(menu.len(), if red == 254 { 2 } else { 1 });
            assert_eq!(
                menu.last(),
                Some(&Action::ActivateManaAbilityChoice(tablet, ManaColor::R))
            );
            let result = mana_test(&state, player, &[tablet], false);
            assert!(!result.enables && !result.cap_reached);
            assert_eq!(result.activations as usize, menu.len());
            for all in [false, true] {
                let search: Vec<_> = activations_v1(&state, player, &[tablet], all)
                    .into_iter()
                    .map(|entry| entry.action)
                    .collect();
                assert_eq!(search, menu);
            }
        }
        let mut full = state;
        assert!(
            engine::issue_and_step_for_test(&mut full, Action::ActivateManaAbility(tablet))
                .is_err()
        );
        assert!(!full.objects.get(tablet).tapped);
        assert_eq!(
            full.players[0].mana_pool[ManaColor::R.pool_index()],
            u8::MAX
        );
    }

    #[test]
    fn tinder_wall_action_window_keeps_both_mana_source_ids() {
        use crate::event::CommittedEvent;
        use crate::mana::ManaColor;
        use crate::state::Target;

        let mut windows = Vec::new();
        for defender in [PlayerId::P0, PlayerId::P1] {
            for blocking_first in [true, false] {
                let active = defender.opponent();
                let mut state = GameState::new_from_libraries_with_starting_player_v1(
                    &[],
                    &[],
                    |c| format!("card-{c}"),
                    1,
                    active,
                );
                let first = put(&mut state, defender, "Tinder Wall", Zone::Battlefield);
                let second = put(&mut state, defender, "Tinder Wall", Zone::Battlefield);
                assert!(first < second);
                let (blocker, spare) = if blocking_first {
                    (first, second)
                } else {
                    (second, first)
                };
                let attacker = put(&mut state, active, "Elvish Mystic", Zone::Battlefield);
                state.objects.get_mut(attacker).tapped = true;
                at(&mut state, Step::DeclareBlockers, active, defender);
                state.engine.combat.attackers = vec![attacker];
                state.engine.combat.attackers_declared = true;
                state.engine.combat.blocked_by = vec![(attacker, vec![blocker])];
                state.engine.combat.blockers_declared = true;

                let Decision::CastSpellOrPass {
                    player,
                    mana_abilities,
                    activatable_abilities,
                    castable_spells,
                    ..
                } = engine::advance_until_decision(&mut state)
                else {
                    panic!("expected the defender's combat priority");
                };
                assert_eq!(player, defender);
                assert!(activatable_abilities.is_empty() && castable_spells.is_empty());
                assert_eq!(mana_abilities.len(), 2);
                assert!(mana_abilities.contains(&first) && mana_abilities.contains(&second));

                let mana = mana_test(&state, defender, &mana_abilities, false);
                let mut ruled_state = state.clone();
                let mut rules = [SeatPriorityWindowsV1::HarnessV2; 2];
                rules[defender.index()] = SeatPriorityWindowsV1::ActionWindowsV1;
                let decision = surface(rules).next_decision(&mut ruled_state);
                let offered =
                    asked(&decision, Step::DeclareBlockers, &ruled_state) == Some(defender);

                // The source identity is decisive: only sacrificing the spare
                // leaves the blocking Wall in play to pay R and deal damage.
                let mut wrong = state.clone();
                engine::issue_and_step_for_test(&mut wrong, Action::ActivateManaAbility(blocker))
                    .unwrap();
                assert!(matches!(
                    engine::advance_until_decision(&mut wrong),
                    Decision::CastSpellOrPass { player, activatable_abilities, .. }
                    if player == defender && activatable_abilities.is_empty()
                ));
                let red = ManaColor::R.pool_index();
                engine::issue_and_step_for_test(&mut state, Action::ActivateManaAbility(spare))
                    .unwrap();
                assert_eq!(state.players[defender.index()].mana_pool[red], 2);
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::CastSpellOrPass { player, activatable_abilities, .. }
                    if player == defender && activatable_abilities.contains(&(blocker, 0))
                ));
                engine::issue_and_step_for_test(&mut state, Action::ActivateAbility(blocker, 0))
                    .unwrap();
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::ChooseTargets { player, legal_targets, .. }
                    if player == defender && legal_targets == vec![Target::Object(attacker)]
                ));
                engine::issue_and_step_for_test(
                    &mut state,
                    Action::ChooseTarget(Target::Object(attacker)),
                )
                .unwrap();
                let _ = engine::advance_until_decision(&mut state);
                assert_eq!(state.objects.get(blocker).zone, Zone::Graveyard);
                assert_eq!(state.players[defender.index()].mana_pool[red], 1);
                assert_eq!(state.stack.len(), 1);
                for _ in 0..4 {
                    if state.stack.is_empty() {
                        break;
                    }
                    match engine::advance_until_decision(&mut state) {
                        Decision::CastSpellOrPass { .. } => {
                            engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                        }
                        other => panic!("unexpected decision resolving Tinder Wall {other:?}"),
                    }
                }
                assert!(state.stack.is_empty());
                assert_eq!(state.objects.get(attacker).zone, Zone::Graveyard);
                assert!(state
                    .engine
                    .event_history
                    .iter()
                    .any(|event| matches!(event,
                        CommittedEvent::Damage { source, target: Target::Object(id), amount: 2 }
                        if *source == blocker && *id == attacker
                    )));
                windows.push((defender, blocking_first, mana, offered));
            }
        }
        assert!(
            windows
                .iter()
                .all(|(_, _, mana, offered)| mana.enables && !mana.cap_reached && *offered),
            "both seats and source orders must offer the legal action: {windows:?}"
        );
    }

    /// Review finding 2: two objects of one card are not interchangeable as
    /// cost targets. Saruli Caretaker taps another creature as its cost; only
    /// tapping the summoning-sick Elf leaves the other Elf to pay, in either
    /// object order.
    #[test]
    fn cost_targets_of_one_card_are_tried_by_object() {
        for sick_first in [false, true] {
            let mut state = game();
            put(&mut state, PlayerId::P0, "Winding Way", Zone::Hand);
            let caretaker = put(
                &mut state,
                PlayerId::P0,
                "Saruli Caretaker",
                Zone::Battlefield,
            );
            let first = put(
                &mut state,
                PlayerId::P0,
                "Llanowar Elves",
                Zone::Battlefield,
            );
            let second = put(
                &mut state,
                PlayerId::P0,
                "Llanowar Elves",
                Zone::Battlefield,
            );
            state
                .objects
                .get_mut(if sick_first { first } else { second })
                .summoning_sick = true;
            at(&mut state, Step::Main1, PlayerId::P0, PlayerId::P0);
            let test = mana_test(&state, PlayerId::P0, &[caretaker, first, second], false);
            assert!(test.enables, "sick first {sick_first}: {test:?}");
        }
    }

    /// Review round 3: activations autopay already makes are skipped, read
    /// from the engine's own autopay source list; an inert board of plain
    /// mana sources costs no simulated activation.
    #[test]
    fn an_inert_board_of_autopay_sources_searches_nothing() {
        let mut state = game();
        let mut sources = Vec::new();
        for name in [
            "Mountain",
            "Island",
            "Forest",
            "Llanowar Elves",
            "Heap Gate",
        ] {
            sources.push(put(&mut state, PlayerId::P0, name, Zone::Battlefield));
        }
        at(&mut state, Step::Main1, PlayerId::P0, PlayerId::P0);
        let test = mana_test(&state, PlayerId::P0, &sources, false);
        if cfg!(feature = "eternal-fixtures") {
            // Every activation is searched there and orders are not merged
            // (the state hash covers the event history), so five sources can
            // reach the cap, whose answer is the conservative one.
            assert_eq!(test.enables, test.cap_reached, "{test:?}");
        } else {
            assert!(!test.enables, "{test:?}");
            assert!(!test.cap_reached, "{test:?}");
            // Only Heap Gate's paid colored ability is outside autopay.
            assert_eq!(test.hand_only_sources, 1, "{test:?}");
            assert!(test.activations <= 5, "{test:?}");
        }
    }

    /// Birchlore Rangers and one more Elf, both summoning-sick (neither
    /// payment of the Rangers' cost is the tap symbol), and `hand` in P0's
    /// hand, in P0's upkeep. Nothing else makes mana: no land, and the other
    /// Elf cannot tap for its own ability.
    #[cfg(feature = "eternal-fixtures")]
    fn rangers_in_upkeep(hand: &[&str]) -> (GameState, ObjectId, ObjectId) {
        let mut state = game();
        for name in hand {
            put(&mut state, PlayerId::P0, name, Zone::Hand);
        }
        let ranger = put(
            &mut state,
            PlayerId::P0,
            "Birchlore Rangers",
            Zone::Battlefield,
        );
        let elf = put(
            &mut state,
            PlayerId::P0,
            "Llanowar Elves",
            Zone::Battlefield,
        );
        for id in [ranger, elf] {
            state.objects.get_mut(id).summoning_sick = true;
        }
        at(&mut state, Step::Upkeep, PlayerId::P0, PlayerId::P0);
        (state, ranger, elf)
    }

    /// Main only: a printed cost of tapping two permanents (Birchlore
    /// Rangers, "Tap two untapped Elves you control: Add one mana of any
    /// color") has its own action, `ActivateManaAbilityWithTwoCostTargetsV1`.
    /// A search that lists only one-object activations never makes it (the
    /// engine refuses each), so a window whose only line starts with it was
    /// passed. The pair is searched, the window is offered, and the ability
    /// pays for the spell in that window.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn a_two_object_mana_cost_is_searched_offered_and_pays_in_the_window() {
        use crate::mana::ManaColor;
        use crate::surface::SurfaceAction;

        let (mut state, ranger, elf) = rangers_in_upkeep(&["Lightning Bolt"]);
        let bolt = state.players[0].hand[0];
        let Decision::CastSpellOrPass {
            player,
            castable_spells,
            mana_abilities,
            activatable_abilities,
            ..
        } = engine::advance_until_decision(&mut state)
        else {
            panic!("expected P0's upkeep priority");
        };
        assert_eq!(player, PlayerId::P0);
        assert!(castable_spells.is_empty() && activatable_abilities.is_empty());
        assert_eq!(mana_abilities, vec![ranger]);

        // One pair, each printed color once: red pays the Bolt.
        let test = mana_test(&state, PlayerId::P0, &mana_abilities, false);
        assert!(test.enables, "{test:?}");
        assert!(!test.cap_reached, "{test:?}");
        assert!((1..=5).contains(&test.activations), "{test:?}");
        assert_eq!(test.hand_only_sources, 1, "{test:?}");

        // The engine refuses the one-object actions for this ability: only
        // the pair action can have enabled the Bolt.
        for action in [
            Action::ActivateManaAbility(ranger),
            Action::ActivateManaAbilityChoice(ranger, ManaColor::R),
        ] {
            assert!(engine::issue_and_step_for_test(&mut state.clone(), action).is_err());
        }

        // The action seat is handed the upkeep window HarnessV2 passes.
        let mut ruled = surface(P0_ACTS);
        let decision = ruled.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Upkeep, &state), Some(PlayerId::P0));
        assert_eq!(ruled.engine_window_v1(), Some(SuppressionReason::StepGated));
        assert!(ruled.suppressions().is_empty());

        // In that window the ability taps both Elves for red...
        let mut pair = [ranger, elf];
        pair.sort();
        let pay = Action::ActivateManaAbilityWithTwoCostTargetsV1(ranger, ManaColor::R, pair);
        ruled.apply(&mut state, SurfaceAction::Action(pay)).unwrap();
        assert!(state.objects.get(ranger).tapped && state.objects.get(elf).tapped);
        assert_eq!(state.players[0].mana_pool[ManaColor::R.pool_index()], 1);
        assert!(state.stack.is_empty());

        // ...and the seat keeps the window, now with the Bolt to cast.
        let decision = ruled.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Upkeep, &state), Some(PlayerId::P0));
        assert_eq!(ruled.engine_window_v1(), Some(SuppressionReason::StepGated));
        let SurfaceDecision::Decision(Decision::CastSpellOrPass {
            castable_spells, ..
        }) = &decision
        else {
            panic!("expected P0's upkeep priority, got {decision:?}");
        };
        assert_eq!(castable_spells.as_slice(), [bolt]);

        // Today's surface passes the same upkeep window.
        let (mut state, _, _) = rangers_in_upkeep(&["Lightning Bolt"]);
        let mut plain = HarnessSurfaceV2::new();
        let decision = plain.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Upkeep, &state), None);
        assert_eq!(plain.suppressions()[0].reason, SuppressionReason::StepGated);
    }

    /// The pair search is a test, not a blanket offer: with nothing the mana
    /// could pay for, every pair and color is tried once, the answer is no,
    /// and the upkeep window is passed for the action seat.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn a_two_object_mana_cost_that_enables_nothing_is_not_offered() {
        let (mut state, ranger, _) = rangers_in_upkeep(&[]);
        let test = mana_test(&state, PlayerId::P0, &[ranger], false);
        assert!(!test.enables, "{test:?}");
        assert!(!test.cap_reached, "{test:?}");
        assert!((1..=5).contains(&test.activations), "{test:?}");
        let mut ruled = surface(P0_ACTS);
        let decision = ruled.next_decision(&mut state);
        assert_eq!(asked(&decision, Step::Upkeep, &state), None);
        assert_eq!(ruled.suppressions()[0].reason, SuppressionReason::StepGated);
    }
}
