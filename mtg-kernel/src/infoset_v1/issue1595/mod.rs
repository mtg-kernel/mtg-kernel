//! #1595. No fabricated stack rows, continuations, receipts or decisions.
//! Line references and failure descriptions refer to b9ea123fd4e2.
//! A payable copy returned Halted { InvalidEffectContinuation, source: copy.source }
//! at engine.rs:33795-33798 (reported at 23067). The copy was popped at
//! 32948, no cease was recorded and the earlier instructions already ran.

use super::{copy_game_starting, hand_card, token_input, EXPORT_MODES};
use crate::{
    card_def::card_id_by_name,
    engine::{
        advance_until_decision as next, check_restored_world_v1, step, Action, Decision,
        DiscardResume, OptionalCostChoice as Cost,
    },
    event::CommittedEvent as Event,
    ids::{ObjectId, PlayerId},
    state::{GameState, StackItem, Target, Zone},
};

#[cfg(feature = "eternal-fixtures")]
mod encoders;
#[cfg(feature = "eternal-fixtures")]
mod eternal;
#[cfg(not(feature = "eternal-fixtures"))]
mod limited;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
type Lists = [Vec<u16>; 2];

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap()
}

// Swap one unrevealed hand card with a deep library card, keeping both
// deck multisets and every public play the same. Deal both worlds afresh.
fn deal(p: PlayerId, mine: &[&str], theirs: &[&str], swap: Option<PlayerId>) -> (GameState, Lists) {
    let mut lists = [vec![], vec![]];
    let mut draws = vec![];
    for (owner, hand) in [(p, mine), (p.opponent(), theirs)] {
        let deck = &mut lists[owner.index()];
        deck.extend(hand.iter().map(|name| id(name)));
        draws.extend(vec![owner; hand.len()]);
        deck.resize(39, id("Forest"));
        deck.push(id("Swamp"));
        if swap == Some(owner) {
            assert_ne!(deck[hand.len() - 1], deck[39]);
            deck.swap(hand.len() - 1, 39);
        }
    }
    (copy_game_starting(&lists, &draws, p), lists)
}

fn priority(d: Decision, p: PlayerId) {
    assert!(
        matches!(d, Decision::CastSpellOrPass { player, .. } if player == p),
        "{d:?}"
    );
}

fn cast(s: &mut GameState, p: PlayerId, name: &str, targets: &[Target]) -> ObjectId {
    let spell = hand_card(s, p, id(name));
    let d = next(s);
    assert!(
        matches!(&d, Decision::CastSpellOrPass { player, castable_spells, .. }
            if *player == p && castable_spells.contains(&spell)),
        "{name}: {d:?}"
    );
    step(s, Action::CastSpell(spell)).unwrap();
    let mut chosen = 0;
    for _ in 0..8 {
        let action = match next(s) {
            Decision::ChooseKicker { .. } | Decision::ChooseVariableCastKicker { .. } => {
                Action::ChooseKicker(false)
            }
            Decision::ChooseEffectOption { option_count, .. }
                if s.engine.pending_cast.is_some() =>
            {
                assert_eq!(name, "Traumatic Critique");
                assert!(option_count > 1);
                Action::ChooseEffectOption(1)
            }
            Decision::ChooseTargets {
                can_finish: true, ..
            }
            | Decision::ChooseVariableCastTargets {
                can_finish: true, ..
            } if chosen == targets.len() => Action::FinishEffectSelection,
            Decision::ChooseTargets { legal_targets, .. }
            | Decision::ChooseVariableCastTargets { legal_targets, .. } => {
                let target = targets[chosen];
                assert!(legal_targets.contains(&target), "{name}: {legal_targets:?}");
                chosen += 1;
                Action::ChooseTarget(target)
            }
            Decision::CastSpellOrPass { .. } => {
                assert_eq!(chosen, targets.len());
                let row = s.stack.iter().find(|r| r.source == spell).unwrap();
                assert!(!row.is_copy);
                assert_eq!(row.controller, p);
                assert_eq!(row.targets, targets);
                crate::engine::validated_stack_item_target_spec(row, s).unwrap();
                return spell;
            }
            other => panic!("{name}: {other:?}"),
        };
        step(s, action).unwrap();
    }
    panic!("{name} did not finish casting")
}

// Answer only the producer, keeping every inherited target. Return the
// original and its copies in stack order, omitting any spell they target.
fn published(s: &mut GameState, original: ObjectId, count: usize) -> Vec<StackItem> {
    for _ in 0..16 {
        let action = match next(s) {
            Decision::CastSpellOrPass { .. } if s.stack.last().unwrap().is_copy => {
                let start = s.stack.iter().position(|r| r.source == original).unwrap();
                let rows = s.stack[start..].to_vec();
                assert_eq!(rows.len(), count + 1);
                let created: Vec<_> = s
                    .engine
                    .event_history
                    .iter()
                    .filter_map(|e| match e {
                        Event::SpellCopyCreatedV1 {
                            copy,
                            stack_item_id,
                            origin,
                        } => {
                            assert_eq!(origin.parent, original);
                            Some((*copy, *stack_item_id))
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(created.len(), count);
                for (copy, creation) in rows[1..].iter().zip(created) {
                    assert!(copy.is_copy);
                    assert_eq!((copy.source, copy.v4.stack_item_id), creation);
                    assert_eq!(copy.controller, rows[0].controller);
                    assert_eq!(copy.targets, rows[0].targets);
                    assert_eq!(copy.v4.target_contracts, rows[0].v4.target_contracts);
                    crate::engine::validated_stack_item_target_spec(copy, s).unwrap();
                }
                ceased(s, &[]);
                return rows;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            other => panic!("copy producer: {other:?}"),
        };
        step(s, action).unwrap();
    }
    panic!("no copy published")
}

fn resolve(s: &mut GameState) -> Decision {
    for _ in 0..2 {
        let d = next(s);
        assert!(matches!(d, Decision::CastSpellOrPass { .. }), "{d:?}");
        step(s, Action::Pass).unwrap();
    }
    next(s)
}

pub(super) fn ceased(s: &GameState, expected: &[&StackItem]) {
    let receipts: Vec<_> = s
        .engine
        .event_history
        .iter()
        .filter_map(|e| match e {
            Event::SpellCopyCeasedV1 {
                copy,
                stack_item_id,
            } => Some((*copy, *stack_item_id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        receipts,
        expected
            .iter()
            .map(|r| (r.source, r.v4.stack_item_id))
            .collect::<Vec<_>>()
    );
    for row in expected {
        assert!(!s.stack.iter().any(|r| r.source == row.source));
        assert_eq!(s.objects.get(row.source).zone, Zone::Stack);
        assert!(!s.engine.event_history.iter().any(|e| matches!(e,
            Event::ZoneChange { object, .. } | Event::SpellCast { spell: object, .. }
                if *object == row.source
        )));
    }
}

pub(super) fn reload(s: &GameState) -> GameState {
    let bytes = serde_json::to_vec(s).unwrap();
    let restored: GameState = serde_json::from_slice(&bytes).unwrap();
    check_restored_world_v1(&restored).unwrap();
    assert_eq!(s, &restored);
    assert_eq!(s.state_hash(), restored.state_hash());
    restored
}

// Find the first budget that reaches this receipt. Its append is then the
// crossing charge. No later instruction may run or change stack membership.
fn interrupt_at(s: &GameState, action: Action, row: &StackItem, receipt: fn(&Event) -> bool) {
    use crate::engine::UnsupportedMechanic;
    use crate::step_bound_v1::{
        late_charges_v1, late_writes_v1, take_driver_counts_v1, with_bound_v1,
    };
    let run = |state: &mut GameState| {
        step(state, action.clone()).unwrap();
        next(state)
    };
    let start = s.engine.event_history.len();
    let mut pilot = s.clone();
    take_driver_counts_v1();
    let normal = run(&mut pilot);
    let cost = take_driver_counts_v1().into_iter().sum::<u64>();
    let mut fits = s.clone();
    assert_eq!(with_bound_v1(cost, || run(&mut fits)), normal);
    assert_eq!(fits, pilot);
    assert_eq!(fits.state_hash(), pilot.state_hash());
    let index = pilot
        .engine
        .event_history
        .iter()
        .enumerate()
        .skip(start)
        .find(|(_, e)| receipt(e))
        .map(|(i, _)| i)
        .unwrap_or_else(|| panic!("missing receipt before {normal:?}"));
    for bound in 0..cost {
        let mut stopped = s.clone();
        take_driver_counts_v1();
        late_charges_v1::take();
        late_writes_v1::take();
        let d = with_bound_v1(bound, || run(&mut stopped));
        if stopped.engine.event_history.len() <= index {
            continue;
        }
        assert_eq!(take_driver_counts_v1().last(), Some(&(bound + 1)));
        assert_eq!(
            d,
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source: row.source,
            }
        );
        assert_eq!(stopped.engine.event_history.len(), index + 1);
        assert_eq!(
            stopped.engine.event_history.get(index),
            pilot.engine.event_history.get(index)
        );
        if matches!(pilot.engine.event_history[index], Event::Draw { .. }) {
            // Payment unlocked this draw. The second draw and the copy's
            // departure are still ahead of the crossing.
            assert_eq!(stopped.stack, s.stack);
            ceased(&stopped, &[]);
        } else {
            assert_eq!(stopped.stack, s.stack[..s.stack.len() - 1]);
        }
        assert_eq!(stopped.engine.priority_round, s.engine.priority_round);
        assert!(late_charges_v1::take().is_empty());
        assert!(late_writes_v1::take().is_empty());
        return;
    }
    panic!("missed the crossing charge for {action:?}")
}

// Refuse priority in the middle of resolution. Then actually consume the
// reissued decision on a deserialized world alongside uninterrupted play.
fn answer(s: &mut GameState, action: Action) -> Decision {
    let mut saved = reload(s);
    let d = next(s);
    assert_eq!(next(&mut saved), d);
    let mut refused = saved.clone();
    assert!(step(&mut refused, Action::Pass).is_err());
    assert_eq!(refused, saved);
    assert_eq!(next(&mut refused), d);
    step(s, action.clone()).unwrap();
    step(&mut saved, action).unwrap();
    let after = next(s);
    assert_eq!(next(&mut saved), after);
    assert_eq!(s, &saved);
    assert_eq!(s.state_hash(), saved.state_hash());
    after
}

fn offered(s: &GameState, rows: &[StackItem], d: Decision, land: bool) {
    let copy = rows.last().unwrap();
    assert_eq!(
        d,
        Decision::ChooseOptionalCost {
            player: copy.controller,
            discard_payable: true,
            sacrifice_payable: land,
            return_permanent_payable: false,
        }
    );
    assert_eq!(s.stack, rows);
    let cost = s.engine.pending_optional_cost.as_ref().unwrap();
    assert_eq!(cost.source, copy.source);
    assert_eq!(cost.spell_resume.map(|r| r.0), Some(copy.source));
    assert_eq!(
        s.engine
            .event_history
            .iter()
            .filter(|e| matches!(e,
                Event::SpellResolutionOptionalCostOfferedV1 { stack_item_id, item }
                    if *stack_item_id == copy.v4.stack_item_id && item.as_ref() == copy
            ))
            .count(),
        1
    );
}

fn discard(s: &GameState, rows: &[StackItem], d: Decision, count: u32, path: Option<u16>) {
    let row = rows.last().unwrap();
    let p = row.controller;
    let hand = &s.players[p.index()].hand;
    assert_eq!(
        d,
        Decision::Discard {
            player: p,
            count,
            choices: hand.clone()
        }
    );
    assert_eq!(s.stack, rows);
    match (&s.engine.pending_discard.as_ref().unwrap().resume, path) {
        (
            DiscardResume::FinishOptionalCost {
                source,
                spell_resume,
                ..
            },
            None,
        ) => {
            assert_eq!(*source, row.source);
            assert_eq!(spell_resume.map(|r| r.0), Some(row.source));
        }
        (
            DiscardResume::FinishEffectContinuation {
                stack_item_id,
                path,
                original_hand,
            },
            Some(i),
        ) => {
            assert_eq!(*stack_item_id, row.v4.stack_item_id);
            assert_eq!(path, &[i]);
            assert_eq!(
                &s.engine.pending_effect.as_ref().unwrap().resolving_item,
                row
            );
            assert!(original_hand
                .iter()
                .map(|b| b.object)
                .eq(hand.iter().copied()));
            assert_eq!(s.engine.event_history.iter().filter(|e| matches!(e,
                Event::ResolutionDiscardWaitsV1 { stack_item_id: id, path: at, player, hand: bound }
                    if id == stack_item_id && at == path && *player == p
                        && bound.iter().map(|b| b.object).eq(hand.iter().copied())
            )).count(), 1);
        }
        other => panic!("wrong discard owner: {other:?}"),
    }
}
