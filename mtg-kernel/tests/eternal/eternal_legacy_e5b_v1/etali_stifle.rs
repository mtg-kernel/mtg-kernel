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

/// Etali's controller casts `counter` (Stifle or Consign to Memory) from
/// Etali's offer. Its targets are exactly `abilities`, each of `invalid` is
/// refused, and it takes `abilities[0]`.
fn cast_offered(
    state: &mut GameState,
    reload: bool,
    caster: PlayerId,
    counter: ObjectId,
    abilities: &[Target],
    invalid: &[Target],
) {
    let pick = Action::ChooseEffectTarget(Target::Object(counter));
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
        panic!("expected the spell's target, got {decision:?}");
    };
    assert_eq!((player, spell), (caster, counter));
    assert_eq!(legal_targets.len(), abilities.len(), "{legal_targets:?}");
    for ability in abilities {
        assert!(legal_targets.contains(ability), "{ability:?}");
    }
    let mut refused = invalid.to_vec();
    refused.extend([stack_item(state, counter), Target::Player(caster)]);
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
            cast_offered(&mut state, reload, caster, stifle, &[ability], &[permanent]);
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
                    cast_offered(&mut state, reload, caster, stifle, &[ability], &[]);
                    let offer = next(&mut state);
                    assert_offer(Some(offer), caster, etali, &[elves]);
                    answer(&mut state, reload, cast_elves);
                } else {
                    answer(&mut state, reload, cast_elves);
                    let offer = next(&mut state);
                    assert_offer(Some(offer), caster, etali, &[stifle]);
                    let creature = stack_item(&state, elves);
                    cast_offered(&mut state, reload, caster, stifle, &[ability], &[creature]);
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
            cast_offered(&mut state, reload, caster, stifle, &abilities, &[spell]);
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

/// Two libraries of lands give Etali nothing to offer.
#[test]
fn issue1801_etali_offers_nothing_from_libraries_of_lands() {
    for caster in SEATS {
        let (mut state, _, _) = main_phase(caster, "Island", "Island");
        let cards = state.players[0].library.len() + state.players[1].library.len();
        let (_, offer) = cast_etali(&mut state, caster);
        assert_eq!(offer, None);
        assert_eq!(state.exile.len(), cards);
        assert!(state.players.iter().all(|player| player.library.is_empty()));
    }
}

/// How often Consign to Memory's replicate cost {1} is paid: zero or one time,
/// with exactly one mana left.
fn answer_replicate(
    state: &mut GameState,
    reload: bool,
    caster: PlayerId,
    consign: ObjectId,
    paid: u16,
) {
    assert_eq!(
        next(state),
        Decision::ChooseEffectOption {
            player: caster,
            source: consign,
            option_count: 2,
        }
    );
    answer(state, reload, Action::ChooseEffectOption(paid));
}

/// Consign to Memory also targets a triggered ability, through the same offer.
#[test]
fn issue1801_etalis_offer_finishes_with_consign_to_memory() {
    for caster in SEATS {
        for reload in [false, true] {
            let (mut state, elves, consign) =
                main_phase(caster, "Llanowar Elves", "Consign to Memory");
            pool(&mut state, caster, &[], 1);
            let (etali, offer) = cast_etali(&mut state, caster);
            assert_offer(offer, caster, etali, &[elves, consign]);
            let ability = stack_item(&state, etali);
            let invalid = [Target::Object(etali), Target::Object(consign)];
            cast_offered(&mut state, reload, caster, consign, &[ability], &invalid);
            answer_replicate(&mut state, reload, caster, consign, 0);
            let offer = next(&mut state);
            assert_offer(Some(offer), caster, etali, &[elves]);
            answer(&mut state, reload, Action::FinishEffectSelection);

            // Etali's ability has left the stack, and Consign keeps its target.
            next(&mut state);
            let [spell] = state.stack.as_slice() else {
                panic!("only Consign is left: {:#?}", state.stack);
            };
            assert_eq!((spell.source, spell.controller), (consign, caster));
            assert_eq!(spell.targets, [ability]);

            settled(&mut state);
            let owner = caster.opponent();
            assert!(state.players[owner.index()].graveyard.contains(&consign));
            assert_eq!(zone(&state, etali), Zone::Battlefield);
            assert_eq!(zone(&state, elves), Zone::Exile);
        }
    }
}

/// Consign to Memory is the only card Etali can offer. Without mana for its
/// replicate cost there is no question about it.
#[test]
fn issue1801_etali_offers_consign_to_memory_alone() {
    for caster in SEATS {
        for reload in [false, true] {
            let (mut state, counterspell, consign) =
                main_phase(caster, "Counterspell", "Consign to Memory");
            let (etali, offer) = cast_etali(&mut state, caster);
            assert_offer(offer, caster, etali, &[consign]);
            let ability = stack_item(&state, etali);
            cast_offered(&mut state, reload, caster, consign, &[ability], &[]);
            let offer = next(&mut state);
            assert_offer(Some(offer), caster, etali, &[counterspell]);
            answer(&mut state, reload, Action::FinishEffectSelection);
            settled(&mut state);
            assert_eq!(zone(&state, consign), Zone::Graveyard);
            assert_eq!(zone(&state, counterspell), Zone::Exile);
        }
    }
}

/// Consign to Memory's replicate trigger makes its copy after Etali's ability
/// has left the stack. The copy keeps the old target and does nothing either.
///
/// The empty list of new targets is an older limit of the engine, not the
/// rule: the resolving replicate trigger is held off the stack during this
/// choice (`standard_copy::staging_view`). By 608.2n and 707.10c it could
/// still be chosen. It leaves before the copy resolves, so the copy would do
/// nothing then too.
#[test]
fn issue1801_a_replicated_consign_copies_after_etalis_ability_has_left() {
    for caster in SEATS {
        for reload in [false, true] {
            let (mut state, elves, consign) =
                main_phase(caster, "Llanowar Elves", "Consign to Memory");
            pool(&mut state, caster, &[], 1);
            let (etali, offer) = cast_etali(&mut state, caster);
            assert_offer(offer, caster, etali, &[elves, consign]);
            let ability = stack_item(&state, etali);
            cast_offered(&mut state, reload, caster, consign, &[ability], &[]);
            answer_replicate(&mut state, reload, caster, consign, 1);
            let offer = next(&mut state);
            assert_offer(Some(offer), caster, etali, &[elves]);
            assert_eq!(state.players[caster.index()].mana_pool, [0; 6]);
            answer(&mut state, reload, Action::FinishEffectSelection);

            next(&mut state);
            let [spell, trigger] = state.stack.as_slice() else {
                panic!("Consign and its trigger are left: {:#?}", state.stack);
            };
            assert_eq!(spell.kind, StackItemKind::Spell);
            assert_eq!(spell.targets, [ability]);
            assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
            assert_eq!((spell.source, trigger.source), (consign, consign));

            assert_eq!(
                settle(&mut state),
                Some(Decision::ChooseEffectTargets {
                    player: caster,
                    source: consign,
                    selected_count: 0,
                    min_targets: 0,
                    max_targets: 1,
                    legal_targets: Vec::new(),
                    can_finish: true,
                })
            );
            answer(&mut state, reload, Action::FinishEffectSelection);
            next(&mut state);
            let [spell, copy] = state.stack.as_slice() else {
                panic!("Consign and its copy are left: {:#?}", state.stack);
            };
            assert_eq!((spell.is_copy, copy.is_copy), (false, true));
            assert_eq!(copy.targets, [ability]);

            settled(&mut state);
            assert!(state.stack.is_empty());
            assert_eq!(zone(&state, consign), Zone::Graveyard);
            assert_eq!(zone(&state, etali), Zone::Battlefield);
        }
    }
}

/// Etali leaves the battlefield before Stifle resolves: with its ability still
/// waiting to resolve, or once Stifle is waiting alone.
#[test]
fn issue1801_stifle_still_resolves_after_etali_itself_has_left() {
    for caster in SEATS {
        for before_the_offer in [true, false] {
            for reload in [false, true] {
                let (mut state, counterspell, stifle) =
                    main_phase(caster, "Counterspell", "Stifle");
                let swords = put(&mut state, caster, "Swords to Plowshares", Zone::Hand);
                let etali = put(&mut state, caster, "Etali, Primal Conqueror", Zone::Hand);
                pool(&mut state, caster, &[ManaColor::R, ManaColor::R], 5);
                cast(&mut state, etali, &[]);
                pass_until(&mut state, |state| top_trigger(state).is_some());
                let ability = stack_item(&state, etali);
                let remove = |state: &mut GameState| {
                    pool(state, caster, &[ManaColor::W], 0);
                    cast(state, swords, &[Target::Object(etali)]);
                };

                if before_the_offer {
                    remove(&mut state);
                }
                let offer = settle(&mut state);
                assert_offer(offer, caster, etali, &[stifle]);
                let expected = [Zone::Battlefield, Zone::Exile];
                assert_eq!(zone(&state, etali), expected[usize::from(before_the_offer)]);
                cast_offered(&mut state, reload, caster, stifle, &[ability], &[]);
                let offer = next(&mut state);
                assert_offer(Some(offer), caster, etali, &[counterspell]);
                answer(&mut state, reload, Action::FinishEffectSelection);
                if !before_the_offer {
                    remove(&mut state);
                    pass_until(&mut state, |state| zone(state, etali) == Zone::Exile);
                    let [waiting] = state.stack.as_slice() else {
                        panic!("only Stifle is left: {:#?}", state.stack);
                    };
                    assert_eq!(waiting.source, stifle);
                    answer(&mut state, reload, Action::Pass);
                }
                settled(&mut state);
                assert_eq!(zone(&state, etali), Zone::Exile);
                assert_eq!(zone(&state, stifle), Zone::Graveyard);
                assert_eq!(state.players[caster.index()].life, 27);
            }
        }
    }
}

/// Both players' Etali abilities are on the stack, the opponent's above. The
/// opponent casts a Stifle at either one. If the lower ability is not
/// countered, it resolves next, alone, and offers the second Stifle.
#[test]
fn issue1801_two_etali_abilities_each_offer_a_stifle() {
    for caster in SEATS {
        let other = caster.opponent();
        for counters_lower in [false, true] {
            for reload in [false, true] {
                let mut state = islands();
                state.active_player = caster;
                state.priority_player = caster;
                let elves = put(&mut state, caster, "Llanowar Elves", Zone::Library);
                let first = put(&mut state, caster, "Stifle", Zone::Library);
                let second = put(&mut state, other, "Stifle", Zone::Library);
                let counterspell = put(&mut state, other, "Counterspell", Zone::Library);
                let lower = put(&mut state, caster, "Etali, Primal Conqueror", Zone::Hand);
                pool(&mut state, caster, &[ManaColor::R, ManaColor::R], 5);
                cast(&mut state, lower, &[]);
                pass_until(&mut state, |state| top_trigger(state).is_some());
                let upper = put(&mut state, other, "Etali, Primal Conqueror", Zone::Hand);
                event::propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(upper, Zone::Battlefield),
                );
                let offer = settle(&mut state);
                assert_offer(offer, other, upper, &[first]);
                assert_eq!(state.stack.len(), 2);
                let mut abilities = [stack_item(&state, upper), stack_item(&state, lower)];
                if counters_lower {
                    abilities.reverse();
                }
                cast_offered(&mut state, reload, other, first, &abilities, &[]);
                let offer = next(&mut state);
                assert_offer(Some(offer), other, upper, &[counterspell]);
                answer(&mut state, reload, Action::FinishEffectSelection);

                if counters_lower {
                    settled(&mut state);
                    for card in [elves, second] {
                        assert_eq!(zone(&state, card), Zone::Library);
                    }
                } else {
                    let offer = settle(&mut state);
                    assert_eq!(zone(&state, first), Zone::Graveyard);
                    assert_offer(offer, caster, lower, &[elves, second]);
                    let ability = stack_item(&state, lower);
                    cast_offered(&mut state, reload, caster, second, &[ability], &[]);
                    let offer = next(&mut state);
                    assert_offer(Some(offer), caster, lower, &[elves]);
                    answer(&mut state, reload, Action::FinishEffectSelection);
                    settled(&mut state);
                    assert_eq!(zone(&state, second), Zone::Graveyard);
                }
                assert_eq!(zone(&state, upper), Zone::Battlefield);
                assert_eq!(zone(&state, lower), Zone::Battlefield);
            }
        }
    }
}
