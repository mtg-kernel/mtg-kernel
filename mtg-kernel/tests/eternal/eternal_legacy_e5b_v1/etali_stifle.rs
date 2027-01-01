//! Etali, Primal Conqueror exiles Stifle from the opponent's library and
//! casts it while Etali's own ability is still on the stack (#1801).

use super::*;

const SEATS: [PlayerId; 2] = [P0, P1];

/// `caster`'s main phase, with `own` on top of their library and `other` on
/// top of the opponent's.
fn main_phase(caster: PlayerId, own: &str, other: &str) -> (GameState, ObjectId, ObjectId) {
    let mut state = islands();
    state.active_player = caster;
    state.priority_player = caster;
    let own = put(&mut state, caster, own, Zone::Library);
    let other = put(&mut state, caster.opponent(), other, Zone::Library);
    (state, own, other)
}

/// `caster` pays for Etali, and its ability resolves up to its first choice,
/// if it has one.
fn cast_etali(state: &mut GameState, caster: PlayerId) -> (ObjectId, Option<Decision>) {
    let etali = put(state, caster, "Etali, Primal Conqueror", Zone::Hand);
    pool(state, caster, &[ManaColor::R, ManaColor::R], 5);
    cast(state, etali, &[]);
    let choice = settle(state);
    assert_eq!(zone(state, etali), Zone::Battlefield);
    (etali, choice)
}

/// Etali's ability offers exactly `cards`, one at a time and not forced.
fn assert_offer(offer: Option<Decision>, caster: PlayerId, etali: ObjectId, cards: &[ObjectId]) {
    let Some(Decision::ChooseEffectTargets {
        player,
        source,
        selected_count: 0,
        min_targets: 0,
        max_targets: 1,
        legal_targets,
        can_finish: true,
    }) = offer
    else {
        panic!("expected Etali's offer, got {offer:?}");
    };
    assert_eq!((player, source), (caster, etali));
    assert_eq!(legal_targets.len(), cards.len(), "{legal_targets:?}");
    for card in cards {
        assert!(legal_targets.contains(&Target::Object(*card)), "{card:?}");
    }
}

/// The stack item of `source`, as a target.
fn stack_item(state: &GameState, source: ObjectId) -> Target {
    let mut items = state.stack.iter().filter(|item| item.source == source);
    let item = items.next().expect("the source is on the stack");
    assert!(items.next().is_none());
    Target::StackItem(item.v4.stack_item_id)
}

/// Answers the current choice, after a save and reload if `reload`.
fn answer(state: &mut GameState, reload: bool, action: Action) {
    if reload {
        let decision = next(state);
        *state = restored(state);
        assert_eq!(next(state), decision);
    }
    act(state, action);
}

/// Etali's controller casts `stifle` from Etali's offer. Its targets are
/// exactly `abilities`, each of `invalid` is refused, and it takes
/// `abilities[0]`.
fn cast_stifle(
    state: &mut GameState,
    reload: bool,
    caster: PlayerId,
    stifle: ObjectId,
    abilities: &[Target],
    invalid: &[Target],
) {
    let pick = Action::ChooseEffectTarget(Target::Object(stifle));
    answer(state, reload, pick);
    let decision = next(state);
    let Decision::ChooseTargets {
        player,
        spell,
        remaining: 1,
        legal_targets,
        can_finish: false,
    } = decision
    else {
        panic!("expected Stifle's target, got {decision:?}");
    };
    assert_eq!((player, spell), (caster, stifle));
    assert_eq!(legal_targets.len(), abilities.len(), "{legal_targets:?}");
    for ability in abilities {
        assert!(legal_targets.contains(ability), "{ability:?}");
    }
    let mut refused = invalid.to_vec();
    refused.extend([stack_item(state, stifle), Target::Player(caster)]);
    for target in refused {
        let mut wrong = state.clone();
        next(&mut wrong);
        assert!(
            engine::step(&mut wrong, Action::ChooseTarget(target)).is_err(),
            "{target:?}"
        );
    }
    answer(state, reload, Action::ChooseTarget(abilities[0]));
}

#[test]
fn issue1801_etali_offers_an_exiled_stifle_that_can_only_target_etalis_ability() {
    for caster in SEATS {
        let mut ends = Vec::new();
        for reload in [false, true] {
            // Counterspell has no spell to target, so only Stifle is offered.
            let (mut state, counterspell, stifle) = main_phase(caster, "Counterspell", "Stifle");
            let (etali, offer) = cast_etali(&mut state, caster);
            assert_offer(offer, caster, etali, &[stifle]);
            assert_eq!(state.stack.len(), 1);
            let ability = stack_item(&state, etali);
            assert_eq!(top_trigger(&state), Some(ability));

            let mut declined = state.clone();
            answer(&mut declined, reload, Action::FinishEffectSelection);
            settled(&mut declined);
            assert_eq!(zone(&declined, stifle), Zone::Exile);

            let permanent = Target::Object(etali);
            cast_stifle(&mut state, reload, caster, stifle, &[ability], &[permanent]);
            // Stifle is now a spell that Counterspell can target.
            let offer = next(&mut state);
            assert_offer(Some(offer), caster, etali, &[counterspell]);
            answer(&mut state, reload, Action::FinishEffectSelection);

            // Etali's ability has left the stack, and Stifle keeps its target.
            assert!(matches!(
                next(&mut state),
                Decision::CastSpellOrPass { player, .. } if player == caster
            ));
            let [spell] = state.stack.as_slice() else {
                panic!("only Stifle is left: {:#?}", state.stack);
            };
            assert_eq!((spell.source, spell.controller), (stifle, caster));
            assert_eq!(spell.targets, [ability]);

            settled(&mut state);
            let owner = caster.opponent();
            assert!(state.players[owner.index()].graveyard.contains(&stifle));
            assert_eq!(zone(&state, counterspell), Zone::Exile);
            assert_eq!(zone(&state, etali), Zone::Battlefield);
            ends.push(state.state_hash());
        }
        assert_eq!(ends[0], ends[1], "the reloaded game ends the same way");
    }
}

#[test]
fn issue1801_etali_offers_stifle_beside_its_controllers_own_card() {
    for caster in SEATS {
        for stifle_first in [true, false] {
            for reload in [false, true] {
                let (mut state, elves, stifle) = main_phase(caster, "Llanowar Elves", "Stifle");
                let (etali, offer) = cast_etali(&mut state, caster);
                assert_offer(offer, caster, etali, &[elves, stifle]);
                let ability = stack_item(&state, etali);
                let cast_elves = Action::ChooseEffectTarget(Target::Object(elves));

                if stifle_first {
                    cast_stifle(&mut state, reload, caster, stifle, &[ability], &[]);
                    let offer = next(&mut state);
                    assert_offer(Some(offer), caster, etali, &[elves]);
                    answer(&mut state, reload, cast_elves);
                } else {
                    answer(&mut state, reload, cast_elves);
                    let offer = next(&mut state);
                    assert_offer(Some(offer), caster, etali, &[stifle]);
                    let creature = stack_item(&state, elves);
                    cast_stifle(&mut state, reload, caster, stifle, &[ability], &[creature]);
                }
                next(&mut state);
                assert_eq!(state.stack.len(), 2, "the two spells");

                settled(&mut state);
                assert_eq!(zone(&state, elves), Zone::Battlefield);
                assert_eq!(zone(&state, stifle), Zone::Graveyard);
            }
        }
    }
}

/// With another ability below Etali's, Stifle was offered before. It can take
/// either ability, and still no spell.
#[test]
fn issue1801_stifle_can_still_counter_an_ability_below_etalis() {
    for caster in SEATS {
        for reload in [false, true] {
            let (mut state, elves, stifle) = main_phase(caster, "Llanowar Elves", "Stifle");
            let mountain = put(&mut state, caster, "Mountain", Zone::Library);
            state.players[caster.index()].library.swap(0, 1);
            let mesa = put(&mut state, caster, "Arid Mesa", Zone::Battlefield);
            let bolt = put(&mut state, caster, "Lightning Bolt", Zone::Hand);
            pool(&mut state, caster, &[ManaColor::R], 0);
            cast(&mut state, bolt, &[Target::Player(caster.opponent())]);
            activate(&mut state, mesa, 0, &[]);
            let etali = put(&mut state, caster, "Etali, Primal Conqueror", Zone::Hand);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(etali, Zone::Battlefield),
            );
            let offer = settle(&mut state);
            assert_offer(offer, caster, etali, &[elves, stifle]);

            let abilities = [stack_item(&state, mesa), stack_item(&state, etali)];
            let spell = stack_item(&state, bolt);
            cast_stifle(&mut state, reload, caster, stifle, &abilities, &[spell]);
            answer(&mut state, reload, Action::FinishEffectSelection);
            settled(&mut state);
            assert_eq!(zone(&state, stifle), Zone::Graveyard);
            assert_eq!(zone(&state, mountain), Zone::Library, "no search");
            assert_eq!(state.players[caster.opponent().index()].life, 17);
        }
    }
}

/// Etali's ability is no spell: it gives Counterspell nothing to target.
#[test]
fn issue1801_etali_still_offers_no_counterspell_without_a_spell_to_target() {
    for caster in SEATS {
        let (mut state, own, other) = main_phase(caster, "Counterspell", "Counterspell");
        let (_, offer) = cast_etali(&mut state, caster);
        assert_eq!(offer, None);
        for card in [own, other] {
            assert_eq!(zone(&state, card), Zone::Exile);
        }
    }
}

/// Consign to Memory also targets a triggered ability, through the same offer.
#[test]
fn issue1801_etalis_offer_finishes_with_consign_to_memory() {
    for caster in SEATS {
        for reload in [false, true] {
            let (mut state, elves, consign) =
                main_phase(caster, "Llanowar Elves", "Consign to Memory");
            let (etali, offer) = cast_etali(&mut state, caster);
            assert_offer(offer, caster, etali, &[elves, consign]);
            let ability = stack_item(&state, etali);
            let pick = Action::ChooseEffectTarget(Target::Object(consign));
            answer(&mut state, reload, pick);
            choose_target(&mut state, ability);
            if let Decision::ChooseEffectOption { .. } = next(&mut state) {
                answer(&mut state, reload, Action::ChooseEffectOption(0));
            }
            let offer = next(&mut state);
            assert_offer(Some(offer), caster, etali, &[elves]);
            answer(&mut state, reload, Action::FinishEffectSelection);
            settled(&mut state);
            assert_eq!(zone(&state, consign), Zone::Graveyard);
        }
    }
}
