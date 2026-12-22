//! Chandra is the producer here, outside the current Cube list. The three
//! terminal discards are controls for the path Eternal already takes.
use super::super::{import_template, pass_until_stack_empty, resume_with};
use super::*;
use crate::{
    event::{propose_and_commit, ProposedEvent},
    infoset_v1::{HandleV1, PayloadV1},
    mana::ManaColor::{C, R, U},
    rl::{observe_v2, ActionSemanticV1 as Semantic},
    surface_v2::HarnessSurfaceV2,
};

const CHANDRA: &str = "Chandra, Hope's Beacon";
const ROBBERY: &str = "Highway Robbery";
const ATTACHMENTS: &str = "Abandon Attachments";
const LOOTING: &str = "Faithless Looting";
const SEARCH: &str = "Frantic Search";
const CRITIQUE: &str = "Traumatic Critique";

fn chandra(
    p: PlayerId,
    name: &str,
    extras: &[&str],
    swap: Option<PlayerId>,
) -> (GameState, Lists, Vec<StackItem>) {
    let mut hand = vec![CHANDRA, name, "Mountain", "Island"];
    hand.extend_from_slice(extras);
    let (mut s, lists) = deal(p, &hand, &["Counterspell", "Island"], swap);
    let rows = chandra_spell(&mut s, p, name);
    (s, lists, rows)
}

fn chandra_spell(s: &mut GameState, p: PlayerId, name: &str) -> Vec<StackItem> {
    // Setup only. Leave two real land choices even after paying for both
    // spells with floating mana. Search may also choose to untap neither.
    for basic in ["Mountain", "Island"] {
        let land = hand_card(s, p, id(basic));
        propose_and_commit(s, ProposedEvent::zone_change_to_battlefield_tapped(land));
    }
    s.players[p.opponent().index()].mana_pool[U.pool_index()] = 2;
    s.players[p.index()].mana_pool[R.pool_index()] = 2;
    s.players[p.index()].mana_pool[C.pool_index()] = 4;
    let producer = cast(s, p, CHANDRA, &[]);
    priority(pass_until_stack_empty(s), p);
    assert_eq!(s.objects.get(producer).zone, Zone::Battlefield);
    let (blue, red, generic) = match name {
        ROBBERY | ATTACHMENTS => (0, 1, 1),
        LOOTING => (0, 1, 0),
        SEARCH => (1, 0, 2),
        CRITIQUE => (1, 1, 1),
        _ => unreachable!(),
    };
    for (color, amount) in [(U, blue), (R, red), (C, generic)] {
        s.players[p.index()].mana_pool[color.pool_index()] = amount;
    }
    let targets = if name == CRITIQUE {
        vec![Target::Player(p.opponent())]
    } else {
        vec![]
    };
    let spell = cast(s, p, name, &targets);
    let rows = published(s, spell, 1);
    assert_eq!(s.players[p.index()].mana_pool, [0; 6]);
    rows
}

fn payment(s: &mut GameState, rows: &[StackItem], cost: Cost) -> Action {
    let copy = &rows[1];
    let p = copy.controller;
    let d = answer(s, Action::ChooseOptionalCost(cost));
    assert_eq!(s.stack, rows);
    ceased(s, &[]);
    match cost {
        Cost::Discard => {
            discard(s, rows, d, 1, None);
            Action::Discard(vec![hand_card(s, p, id("Forest"))])
        }
        Cost::SacrificeLand => {
            let Decision::ChooseCostTargets {
                player,
                source,
                candidates,
                remaining: 1,
                ..
            } = d
            else {
                panic!("expected a land for the copy: {d:?}");
            };
            assert_eq!((player, source), (p, copy.source));
            let pending = s.engine.pending_optional_cost_sacrifice.as_ref().unwrap();
            assert_eq!(pending.spell_resume.map(|r| r.0), Some(copy.source));
            assert_eq!(candidates.len(), 2);
            Action::ChooseCostTarget(candidates[1])
        }
        _ => unreachable!(),
    }
}

// Check the native zone before asking for any projection. A ceased copy's
// creation and departure may map to separate history objects, but the
// stack incarnation survives, and the original is still a physical spell.
fn departed_exports(s: &GameState, lists: &Lists, rows: &[StackItem]) {
    ceased(s, &[&rows[1]]);
    assert_eq!(s.stack, rows[..1]);
    for viewer in SEATS {
        for (mode, export) in &EXPORT_MODES[1..] {
            let out = export(&token_input(s, viewer, lists))
                .unwrap_or_else(|e| panic!("{mode} {viewer:?}: {e:?}"));
            let [original] = out.state.stack.as_slice() else {
                panic!("{mode} {viewer:?}: only the original should remain");
            };
            assert!(!original.is_copy);
            assert_eq!(original.v4.stack_item_id, rows[0].v4.stack_item_id);
            assert_eq!(out.state.engine.event_history.iter().filter(|e| matches!(e,
                Event::SpellCopyCeasedV1 { stack_item_id, .. } if *stack_item_id == rows[1].v4.stack_item_id
            )).count(), 1);
            assert!(out
                .state
                .objects
                .iter()
                .all(|(_, o)| o.spell_copy_origin.is_none()));
            assert!(out.state.engine.pending_optional_cost.is_none());
            assert!(out.state.engine.pending_optional_cost_sacrifice.is_none());
            assert!(out.state.engine.pending_discard.is_none());
            reload(&out.state);
        }
    }
}

#[test]
fn counterspell_copy_losing_its_target_ceases_on_the_stack_and_exports() {
    // Control for the no-legal-target exit before the optional-cost code.
    for p in SEATS {
        let other = p.opponent();
        let (mut s, lists) = deal(
            p,
            &[CHANDRA, "Lotus Petal", "Counterspell", "Forest"],
            &["Counterspell", "Island"],
            None,
        );
        s.players[p.index()].mana_pool[R.pool_index()] = 2;
        s.players[p.index()].mana_pool[C.pool_index()] = 4;
        cast(&mut s, p, CHANDRA, &[]);
        priority(pass_until_stack_empty(&mut s), p);
        for seat in SEATS {
            s.players[seat.index()].mana_pool[U.pool_index()] = 2;
        }
        let petal = cast(&mut s, p, "Lotus Petal", &[]);
        let target = [Target::Object(petal)];
        let original = cast(&mut s, p, "Counterspell", &target);
        let rows = published(&mut s, original, 1);
        step(&mut s, Action::Pass).unwrap();
        cast(&mut s, other, "Counterspell", &target);
        priority(resolve(&mut s), p);
        assert_eq!(s.objects.get(petal).zone, Zone::Graveyard);
        assert_eq!(s.stack, rows);
        priority(resolve(&mut s), p);
        departed_exports(&s, &lists, &rows);
        priority(resolve(&mut s), p);
        assert!(s.stack.is_empty());
        assert_eq!(s.objects.get(original).zone, Zone::Graveyard);
        ceased(&s, &[&rows[1]]);
    }
}

fn optional_branches(name: &str) {
    for p in SEATS {
        let (mut s, lists, rows) = chandra(p, name, &["Forest", "Plains"], None);
        let round = s.engine.priority_round;
        let before = s.players[p.index()].library.len();
        let d = resolve(&mut s);
        offered(&s, &rows, d, name == ROBBERY);
        assert_eq!(s.engine.priority_round, round);
        ceased(&s, &[]);
        for cost in [Cost::Decline, Cost::Discard, Cost::SacrificeLand] {
            let mut branch = s.clone();
            if name == ATTACHMENTS && cost == Cost::SacrificeLand {
                assert!(step(&mut branch, Action::ChooseOptionalCost(cost)).is_err());
                assert_eq!(branch, s);
                continue;
            }
            let action = if cost == Cost::Decline {
                Action::ChooseOptionalCost(cost)
            } else {
                payment(&mut branch, &rows, cost)
            };
            let paid = match &action {
                Action::Discard(cards) => Some(cards[0]),
                Action::ChooseCostTarget(land) => Some(*land),
                _ => None,
            };
            assert_eq!(branch.engine.priority_round, round);
            priority(answer(&mut branch, action), p);
            assert_eq!(branch.engine.priority_round, round + 1);
            assert_eq!(branch.stack, rows[..1]);
            departed_exports(&branch, &lists, &rows);
            if let Some(card) = paid {
                assert_eq!(branch.objects.get(card).zone, Zone::Graveyard);
            }
            let drawn = if paid.is_some() { 2 } else { 0 };
            assert_eq!(branch.players[p.index()].library.len(), before - drawn);
            assert_eq!(
                branch.players[p.index()].hand.len(),
                2 + drawn - usize::from(cost == Cost::Discard)
            );
            assert_eq!(
                branch.players[p.index()].battlefield.len(),
                3 - usize::from(cost == Cost::SacrificeLand)
            );
            let d = resolve(&mut branch);
            offered(&branch, &rows[..1], d, name == ROBBERY);
            for viewer in SEATS {
                let public = observe_v2(&branch, &HarnessSurfaceV2::new(), viewer, 0).unwrap();
                let cost = public
                    .projection
                    .engine_context
                    .pending_optional_cost
                    .unwrap();
                assert_eq!(
                    cost.spell_resume_source.as_ref(),
                    Some(&public.projection.stack[0].source)
                );
                assert_eq!(cost.spell_resume_zone, Some(Zone::Graveyard));
            }
            priority(
                answer(&mut branch, Action::ChooseOptionalCost(Cost::Decline)),
                p,
            );
            assert!(branch.stack.is_empty());
            assert_eq!(branch.objects.get(rows[0].source).zone, Zone::Graveyard);
            ceased(&branch, &[&rows[1]]);
        }
    }
}

#[test]
fn robbery_waits_for_decline_discard_or_sacrifice() {
    // effect.rs:25970 produces Some(cost), both payable, spell_resume
    // None. At engine.rs:33795 there is no offer or cease in history.
    optional_branches(ROBBERY);
}

#[test]
fn attachments_waits_for_decline_or_discard_without_offering_a_land() {
    // At engine.rs:33795 only the original remains. effect.rs:25970 left
    // Some(cost), discard payable, sacrifice unavailable, spell_resume None.
    optional_branches(ATTACHMENTS);
}

#[test]
fn robbery_without_a_hand_can_still_pay_with_a_land() {
    // effect.rs:25970 sets (discard_payable, sacrifice_payable) to
    // (false, true). engine.rs:33795 still halts on that live offer.
    for p in SEATS {
        let (mut s, _, rows) = chandra(p, ROBBERY, &[], None);
        assert_eq!(
            resolve(&mut s),
            Decision::ChooseOptionalCost {
                player: p,
                discard_payable: false,
                sacrifice_payable: true,
                return_permanent_payable: false,
            }
        );
        let mut invalid = s.clone();
        assert!(step(&mut invalid, Action::ChooseOptionalCost(Cost::Discard)).is_err());
        assert_eq!(s, invalid);
        let land = payment(&mut s, &rows, Cost::SacrificeLand);
        priority(answer(&mut s, land), p);
        assert_eq!(s.players[p.index()].hand.len(), 2);
        assert_eq!(s.stack, rows[..1]);
        ceased(&s, &[&rows[1]]);
    }
}

#[test]
fn countering_the_original_leaves_the_copy_able_to_pay() {
    // engine.rs:33795 now leaves an empty stack, Some(cost) for the
    // detached copy and no cease. Its parent's earlier cast is not its ID.
    for p in SEATS {
        let (mut s, _, rows) = chandra(p, ROBBERY, &["Forest", "Plains"], None);
        step(&mut s, Action::Pass).unwrap();
        cast(
            &mut s,
            p.opponent(),
            "Counterspell",
            &[Target::Object(rows[0].source)],
        );
        priority(resolve(&mut s), p);
        assert_eq!(s.objects.get(rows[0].source).zone, Zone::Graveyard);
        assert_eq!(s.stack, rows[1..]);
        let mut saved = reload(&s);
        let d = resolve(&mut saved);
        offered(&saved, &rows[1..], d, true);
        let d = answer(&mut saved, Action::ChooseOptionalCost(Cost::Discard));
        discard(&saved, &rows[1..], d, 1, None);
        let card = hand_card(&saved, p, id("Plains"));
        priority(answer(&mut saved, Action::Discard(vec![card])), p);
        assert_eq!(saved.players[p.index()].hand.len(), 3);
        assert!(saved.stack.is_empty());
        ceased(&reload(&saved), &[&rows[1]]);
    }
}

#[test]
fn the_first_draw_or_the_cease_receipt_can_stop_each_paid_branch() {
    // At engine.rs:33795 the copy halts before payment is offered, so
    // neither paid branch can currently reach its final receipt.
    for p in SEATS {
        let (mut s, _, rows) = chandra(p, ROBBERY, &["Forest", "Plains"], None);
        let d = resolve(&mut s);
        offered(&s, &rows, d, true);
        for cost in [Cost::Discard, Cost::SacrificeLand] {
            let mut branch = s.clone();
            let action = payment(&mut branch, &rows, cost);
            interrupt_at(&branch, action.clone(), &rows[1], |e| {
                matches!(e, Event::Draw { .. })
            });
            interrupt_at(&branch, action, &rows[1], |e| {
                matches!(e, Event::SpellCopyCeasedV1 { .. })
            });
        }
    }
}

#[test]
fn attachments_with_an_empty_hand_never_offers_payment() {
    // Positive control. effect.rs:25968 skips an unpayable optional cost,
    // so engine.rs:33774 ceases the copy with no offer and no draw.
    for p in SEATS {
        let (mut s, _, rows) = chandra(p, ATTACHMENTS, &[], None);
        let before = s.players[p.index()].library.len();
        priority(resolve(&mut s), p);
        assert_eq!(s.stack, rows[..1]);
        ceased(&s, &[&rows[1]]);
        priority(resolve(&mut s), p);
        assert!(s.stack.is_empty());
        assert!(s.players[p.index()].hand.is_empty());
        assert_eq!(s.players[p.index()].library.len(), before);
        assert!(!s
            .engine
            .event_history
            .iter()
            .any(|e| matches!(e, Event::SpellResolutionOptionalCostOfferedV1 { .. })));
        ceased(&s, &[&rows[1]]);
    }
}

#[test]
fn scoring_encoders_receive_the_copy_at_offer_and_sacrifice() {
    // Before the repair, engine.rs:33795 halted before either menu.
    for p in SEATS {
        let (mut s, _) = deal(
            p,
            &[CHANDRA, ROBBERY, "Mountain", "Island", "Forest", "Plains"],
            &["Counterspell", "Island"],
            None,
        );
        crate::flat_v9_history_v1::enable_v1(&mut s);
        let rows = chandra_spell(&mut s, p, ROBBERY);
        let d = resolve(&mut s);
        offered(&s, &rows, d, true);
        super::encoders::check(&s);
        let land = payment(&mut s, &rows, Cost::SacrificeLand);
        super::encoders::check(&s);
        priority(answer(&mut s, land), p);
        ceased(&s, &[&rows[1]]);
    }
}

#[test]
fn both_payments_put_the_third_draw_trigger_above_the_original_after_the_copy_ceases() {
    // At engine.rs:33795 the copy used to halt before either payment.
    for p in SEATS {
        let (mut s, _) = deal(
            p,
            &[
                CHANDRA,
                ROBBERY,
                "Mountain",
                "Island",
                "Sneaky Snacker",
                "Forest",
                "Plains",
            ],
            &["Counterspell", "Island"],
            None,
        );
        // Start with the same draw count and graveyard as the physical
        // Highway Robbery trigger regression. Both new draws are real.
        let snacker = hand_card(&s, p, id("Sneaky Snacker"));
        propose_and_commit(&mut s, ProposedEvent::zone_change(snacker, Zone::Graveyard));
        s.players[p.index()].draws_this_turn = 1;
        let rows = chandra_spell(&mut s, p, ROBBERY);
        let d = resolve(&mut s);
        offered(&s, &rows, d, true);
        for cost in [Cost::Discard, Cost::SacrificeLand] {
            let mut branch = s.clone();
            let action = payment(&mut branch, &rows, cost);
            assert!(branch.engine.pending_triggers.is_empty());
            assert_eq!(branch.players[p.index()].draws_this_turn, 1);
            priority(answer(&mut branch, action), p);
            assert_eq!(branch.players[p.index()].draws_this_turn, 3);
            ceased(&branch, &[&rows[1]]);
            let [original, trigger] = branch.stack.as_slice() else {
                panic!("expected the original spell and one trigger");
            };
            assert_eq!(original, &rows[0]);
            assert_eq!(trigger.source, snacker);
            assert_eq!(branch.objects.get(snacker).zone, Zone::Graveyard);
            priority(resolve(&mut branch), p);
            assert_eq!(branch.stack, rows[..1]);
            assert_eq!(branch.objects.get(snacker).zone, Zone::Battlefield);
            assert!(branch.objects.get(snacker).tapped);
            ceased(&branch, &[&rows[1]]);
        }
    }
}

#[test]
fn a_sacrifice_drawing_from_an_empty_library_keeps_the_selected_loss_rule() {
    use crate::engine::RuntimeRulesV1;
    // The same #433 boundary as a physical spell. The new path must
    // finish and cease before either result can be exposed.
    for p in SEATS {
        for rules in [RuntimeRulesV1::default(), RuntimeRulesV1::LOSS_TERMINAL_V1] {
            let mut lists = [vec![id("Island")], vec![id("Island")]];
            lists[p.index()] = [CHANDRA, ROBBERY, "Mountain", "Island", "Plains"]
                .map(id)
                .to_vec();
            let mut s = copy_game_starting(&lists, &[p; 5], p);
            s.engine.runtime_rules = rules;
            let rows = chandra_spell(&mut s, p, ROBBERY);
            let d = resolve(&mut s);
            offered(&s, &rows, d, true);
            let pay = payment(&mut s, &rows, Cost::SacrificeLand);
            assert!(!s.players[p.index()].has_lost);
            let mut result = answer(&mut s, pay);
            assert!(s.players[p.index()].has_lost);
            ceased(&s, &[&rows[1]]);
            assert_eq!(s.stack, rows[..1]);
            if !rules.loss_ends_game {
                priority(result, p);
                step(&mut s, Action::Pass).unwrap();
                result = next(&mut s);
            }
            assert_eq!(
                result,
                Decision::GameOver {
                    winner: Some(p.opponent())
                }
            );
        }
    }
}

#[test]
fn by_name_departures_match_the_physical_spell_for_a_payment_and_a_final_discard() {
    // #1342. A previously shown Plains and an unseen twin are
    // indistinguishable when either one is discarded. The other known
    // name must survive. Use a counter on the copy for the physical arm.
    for p in SEATS {
        let viewer = p.opponent();
        for name in [ROBBERY, CRITIQUE] {
            let (mut s, _) = deal(
                p,
                &[
                    CHANDRA, name, "Mountain", "Island", "Plains", "Plains", "Swamp",
                ],
                &["Counterspell", "Island"],
                None,
            );
            s.enable_hand_knowledge_by_name_v2();
            let plains: Vec<_> = s.players[p.index()]
                .hand
                .iter()
                .copied()
                .filter(|&card| s.objects.get(card).card_def == id("Plains"))
                .collect();
            let swamp = hand_card(&s, p, id("Swamp"));
            for card in [plains[0], swamp] {
                s.reveal_hand_card(viewer, p, card).unwrap();
            }
            let rows = chandra_spell(&mut s, p, name);
            for physical in [false, true] {
                let mut branch = s.clone();
                if physical {
                    step(&mut branch, Action::Pass).unwrap();
                    cast(
                        &mut branch,
                        viewer,
                        "Counterspell",
                        &[Target::Object(rows[1].source)],
                    );
                    priority(resolve(&mut branch), p);
                    ceased(&branch, &[&rows[1]]);
                }
                let mut d = resolve(&mut branch);
                if name == ROBBERY {
                    assert!(matches!(d, Decision::ChooseOptionalCost { .. }));
                    d = answer(&mut branch, Action::ChooseOptionalCost(Cost::Discard));
                }
                assert!(matches!(d, Decision::Discard { player, count: 1, .. } if player == p));
                assert_eq!(branch.stack.last().unwrap().is_copy, !physical);
                assert_eq!(branch.known_hand_cards(viewer, p).len(), 2);
                for &card in &plains {
                    let mut paid = branch.clone();
                    priority(answer(&mut paid, Action::Discard(vec![card])), p);
                    ceased(&paid, &[&rows[1]]);
                    assert_eq!(paid.stack.len(), usize::from(!physical));
                    assert_eq!(paid.objects.get(card).zone, Zone::Graveyard);
                    let known = paid.known_hand_cards(viewer, p);
                    assert_eq!(known.len(), 1);
                    assert_eq!(known[0].object, swamp);
                    let view = observe_v2(&paid, &HarnessSurfaceV2::new(), viewer, 0).unwrap();
                    let names = &view.known_hand_cards[p.index()];
                    assert_eq!(names.len(), 1);
                    assert_eq!(names[0].card_name, "Swamp");
                }
            }
        }
    }
}

fn through_untap(s: &mut GameState, name: &str, rows: &[StackItem]) -> Decision {
    let d = resolve(s);
    if name != SEARCH {
        return d;
    }
    assert!(
        matches!(
            d,
            Decision::ChooseEffectTargets {
                can_finish: true,
                ..
            }
        ),
        "{d:?}"
    );
    assert_eq!(s.stack, rows);
    answer(s, Action::FinishEffectSelection)
}

#[test]
fn looting_search_and_critique_already_wait_for_their_final_discard() {
    // Controls. engine.rs:32230 selects the interpreter. effect.rs:19225
    // sets FinishEffectContinuation with paths [1], [2], [2] respectively.
    for p in SEATS {
        for (name, path, count) in [(LOOTING, 1, 2), (SEARCH, 2, 2), (CRITIQUE, 2, 1)] {
            let (mut s, _, rows) = chandra(p, name, &["Plains", "Plains"], None);
            let before = s.players[p.index()].library.len();
            let life = s.players[p.opponent().index()].life;
            for i in (0..=1).rev() {
                let d = through_untap(&mut s, name, &rows[..=i]);
                if i == 1 {
                    discard(&s, &rows, d, count, Some(path));
                    ceased(&s, &[]);
                } else {
                    assert!(
                        matches!(d, Decision::Discard { player, count: n, .. } if player == p && n == count),
                        "{d:?}"
                    );
                }
                let cards = s.players[p.index()].hand[..count as usize].to_vec();
                priority(answer(&mut s, Action::Discard(cards.clone())), p);
                assert!(cards
                    .iter()
                    .all(|&card| s.objects.get(card).zone == Zone::Graveyard));
                assert_eq!(s.players[p.index()].library.len(), before - 2 * (2 - i));
                if name == CRITIQUE {
                    assert_eq!(s.players[p.opponent().index()].life, life - (2 - i) as i32);
                }
                assert_eq!(s.stack, rows[..i]);
                ceased(&s, &[&rows[1]]);
            }
            assert_eq!(s.objects.get(rows[0].source).zone, Zone::Graveyard);
        }
    }
}

// A player's ordinary observation can show the resolving source. The
// private hand in a discard receipt must never become public evidence.
fn same_view(s: &GameState, t: &GameState, viewer: PlayerId) {
    let surface = HarnessSurfaceV2::new();
    let view = observe_v2(s, &surface, viewer, 0).unwrap();
    assert_eq!(view, observe_v2(t, &surface, viewer, 0).unwrap());
    assert!(view.known_hand_cards[viewer.opponent().index()].is_empty());
    let [original, copy] = view.projection.stack.as_slice() else {
        panic!("the original and the waiting copy must both be public");
    };
    assert!(!original.is_copy && copy.is_copy);
    assert_eq!(copy.source.arena_id, s.stack[1].source.0);
    assert_eq!(original.source.arena_id, s.stack[0].source.0);
    let ctx = view.projection.engine_context;
    let source = if let Some(offer) = ctx.pending_optional_cost {
        assert_eq!(offer.spell_resume_zone, None);
        offer.spell_resume_source
    } else if let Some(lands) = ctx.pending_optional_cost_sacrifice {
        assert_eq!(lands.spell_resume_zone, None);
        lands.spell_resume_source
    } else if let Some(effect) = ctx.pending_effect {
        assert!(ctx.pending_discard.is_some());
        effect.source
    } else {
        ctx.pending_discard.unwrap().resume_source
    };
    assert_eq!(source.as_ref(), Some(&copy.source));
}

#[test]
fn final_discard_observations_hide_the_bound_hand() {
    // Control. effect.rs:19211 records the exact hand privately. rl.rs:15258
    // should expose just the discard and the already-public resolving item.
    for p in SEATS {
        for name in [LOOTING, SEARCH, CRITIQUE] {
            let world = |swap| {
                let (mut s, _, rows) = chandra(p, name, &["Forest", "Plains"], swap);
                let d = through_untap(&mut s, name, &rows);
                assert!(matches!(d, Decision::Discard { .. }), "{d:?}");
                s
            };
            let s = world(None);
            for viewer in SEATS {
                same_view(&s, &world(Some(viewer.opponent())), viewer);
            }
        }
    }
}

// Use the live producer-copy mapping on main since #1494. Package the
// engine decision with a fresh surface, never the payer's private one.
#[test]
fn robbery_exports_rebind_the_waiting_copy_and_resume_without_disclosing_a_hand() {
    // engine.rs:33795 used to halt before the initial offer. V1 may refuse.
    let template = import_template();
    for p in SEATS {
        for viewer in SEATS {
            let world = |swap| {
                let (mut s, lists, rows) = chandra(p, ROBBERY, &["Forest", "Plains"], swap);
                let d = resolve(&mut s);
                offered(&s, &rows, d, true);
                (s, lists, rows)
            };
            let (original, lists, rows) = world(None);
            let (alternate, other_lists, other_rows) = world(Some(viewer.opponent()));
            let hidden_swamp = |s: &GameState| {
                s.players[viewer.opponent().index()]
                    .hand
                    .iter()
                    .any(|&card| s.objects.get(card).card_def == id("Swamp"))
            };
            assert!(!hidden_swamp(&original) && hidden_swamp(&alternate));
            for choice in [Cost::Decline, Cost::Discard, Cost::SacrificeLand] {
                let mut s = original.clone();
                let mut t = alternate.clone();
                let stage = |s: &mut GameState, rows: &[StackItem]| {
                    if choice == Cost::Decline {
                        Action::ChooseOptionalCost(choice)
                    } else {
                        payment(s, rows, choice)
                    }
                };
                let action = stage(&mut s, &rows);
                let twin_action = stage(&mut t, &other_rows);
                same_view(&s, &t, viewer);
                for (mode, export) in &EXPORT_MODES[1..] {
                    let at = format!("{mode} {p:?} {viewer:?} {choice:?}");
                    let out = export(&token_input(&s, viewer, &lists))
                        .unwrap_or_else(|e| panic!("{at}: {e:?}"));
                    let other = export(&token_input(&t, viewer, &other_lists)).unwrap();
                    assert_eq!(out.bytes, other.bytes, "{at}");
                    let [spell, copy] = out.state.stack.as_slice() else {
                        panic!("{at}");
                    };
                    assert!(copy.is_copy && !spell.is_copy);
                    let origin = out
                        .state
                        .objects
                        .get(copy.source)
                        .spell_copy_origin
                        .unwrap();
                    assert_eq!(origin.parent, spell.source);
                    assert!(out.state.engine.event_history.iter().any(|e| matches!(e,
                        Event::SpellResolutionOptionalCostOfferedV1 { stack_item_id, item }
                            if *stack_item_id == copy.v4.stack_item_id && item.as_ref() == copy)));
                    for card in &out.state.players[viewer.opponent().index()].hand {
                        assert!(
                            matches!(out.handles[card.0 as usize],
                            HandleV1::U { owner, pinned: false, known_name: false, .. }
                                if owner == viewer.opponent().0),
                            "{at}"
                        );
                    }
                    let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                    let alternate = PayloadV1::new(&other, &template, viewer, 0).unwrap();
                    assert_eq!(payload.to_bytes(), alternate.to_bytes(), "{at}");
                    let mut imported = PayloadV1::from_bytes(&payload.to_bytes())
                        .and_then(|p| p.import())
                        .unwrap_or_else(|e| panic!("{at}: {e}"));
                    let index = imported
                        .diagnostic_current_action_semantics()
                        .unwrap()
                        .iter()
                        .position(|a| {
                            matches!(
                                (choice, a),
                                (
                                    Cost::Decline,
                                    Semantic::ChooseOptionalCostUse {
                                        use_cost: false,
                                        ..
                                    }
                                ) | (Cost::Discard, Semantic::Discard { .. })
                                    | (Cost::SacrificeLand, Semantic::ChooseCostTarget { .. })
                            )
                        })
                        .unwrap_or_else(|| panic!("missing action: {at}"));
                    resume_with(&mut imported, index as u32)
                        .unwrap_or_else(|e| panic!("{at}: {e}"));
                    let resumed = imported.game_state();
                    assert!(resumed.engine.halted.is_none());
                    assert_eq!(resumed.stack, [spell.clone()]);
                    ceased(resumed, &[copy]);
                }
                // Once the offer is archived, its historical references
                // still must not distinguish the two hidden hands.
                priority(answer(&mut s, action), p);
                priority(answer(&mut t, twin_action), p);
                ceased(&s, &[&rows[1]]);
                ceased(&t, &[&other_rows[1]]);
                for (mode, export) in &EXPORT_MODES[1..] {
                    let out = export(&token_input(&s, viewer, &lists)).unwrap();
                    let twin = export(&token_input(&t, viewer, &other_lists)).unwrap();
                    assert_eq!(out.bytes, twin.bytes, "{mode} {p:?} {viewer:?} {choice:?}");
                }
            }
        }
    }
}
