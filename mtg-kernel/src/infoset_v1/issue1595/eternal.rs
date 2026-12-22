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
    // Setup only. Leave two real land choices even after paying for both
    // spells with floating mana. Search may also choose to untap neither.
    for basic in ["Mountain", "Island"] {
        let land = hand_card(&s, p, id(basic));
        propose_and_commit(
            &mut s,
            ProposedEvent::zone_change_to_battlefield_tapped(land),
        );
    }
    s.players[p.opponent().index()].mana_pool[U.pool_index()] = 2;
    s.players[p.index()].mana_pool[R.pool_index()] = 2;
    s.players[p.index()].mana_pool[C.pool_index()] = 4;
    let producer = cast(&mut s, p, CHANDRA, &[]);
    priority(pass_until_stack_empty(&mut s), p);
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
    let spell = cast(&mut s, p, name, &targets);
    let rows = published(&mut s, spell, 1);
    assert_eq!(s.players[p.index()].mana_pool, [0; 6]);
    (s, lists, rows)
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

fn optional_branches(name: &str) {
    for p in SEATS {
        let (mut s, _, rows) = chandra(p, name, &["Forest", "Plains"], None);
        let before = s.players[p.index()].library.len();
        let d = resolve(&mut s);
        offered(&s, &rows, d, name == ROBBERY);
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
            priority(answer(&mut branch, action), p);
            assert_eq!(branch.stack, rows[..1]);
            ceased(&branch, &[&rows[1]]);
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
fn the_cease_receipt_can_stop_each_paid_branch() {
    // At engine.rs:33795 the copy halts before payment is offered, so
    // neither paid branch can currently reach its final receipt.
    for p in SEATS {
        let (mut s, _, rows) = chandra(p, ROBBERY, &["Forest", "Plains"], None);
        let d = resolve(&mut s);
        offered(&s, &rows, d, true);
        for cost in [Cost::Discard, Cost::SacrificeLand] {
            let mut branch = s.clone();
            let action = payment(&mut branch, &rows, cost);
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

// Forward contract with #1585. Its producer-copy projection is separate
// from the native fix. Use a fresh surface, never the payer's private one.
#[test]
fn robbery_exports_rebind_the_waiting_copy_and_resume_without_disclosing_a_hand() {
    // engine.rs:33795 halts before the initial offer today. With just a
    // native fix, main still lacks #1585's producer-copy mapping.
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
            for choice in [Cost::Decline, Cost::Discard, Cost::SacrificeLand] {
                let mut s = original.clone();
                let mut t = alternate.clone();
                if choice != Cost::Decline {
                    payment(&mut s, &rows, choice);
                    payment(&mut t, &other_rows, choice);
                }
                same_view(&s, &t, viewer);
                for (mode, export) in EXPORT_MODES {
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
            }
        }
    }
}
