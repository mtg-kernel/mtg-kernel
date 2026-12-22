//! FDN without Standard or Eternal. The starting mana base is a fixture.
//! All cards in the line start in hand and are cast and paid for in play.
use super::*;
use crate::{
    effect::thousand_year_storm_v1_tests::finish,
    infoset_v1::{export_reveal_v4_from_journal, RefusalCodeV1},
    policy_observation_v6::tests::put,
    thousand_year_storm_public_v1::capture,
};

const STORM: &str = "Thousand-Year Storm";
const BURST: &str = "Burst Lightning";
const LIONS: &str = "Savannah Lions";
const BLAST: &str = "Incinerating Blast";
const REFUTE: &str = "Refute";
const WALTZ: &str = "Macabre Waltz";

fn setup(p: PlayerId, mine: &[&str], public: bool, swap: Option<PlayerId>) -> (GameState, Lists) {
    let other = p.opponent();
    let (mut s, mut lists) = deal(p, mine, &["Essence Scatter", "Plains"], swap);
    s.thousand_year_storm_consumer_v1 = public;
    for (owner, name, count) in [
        (p, "Forest", 8),
        (p, "Mountain", 4),
        (p, "Island", 4),
        (p, "Plains", 1),
        (p, "Swamp", 1),
        (other, "Island", 2),
    ] {
        for _ in 0..count {
            put(&mut s, owner, name, Zone::Battlefield);
            lists[owner.index()].push(id(name));
        }
    }
    (s, lists)
}

fn paid(s: &mut GameState, p: PlayerId, name: &str, targets: &[Target], mana: usize) -> ObjectId {
    let tapped = |s: &GameState| {
        s.players[p.index()]
            .battlefield
            .iter()
            .filter(|&&card| s.objects.get(card).tapped)
            .count()
    };
    let before = tapped(s);
    let card = cast(s, p, name, targets);
    assert_eq!(tapped(s) - before, mana, "{name}");
    card
}

// A prior instant counts even though Storm enters later in the same turn.
// For Refute retain priority over the creature. For Waltz kill it first.
fn line(
    p: PlayerId,
    name: &str,
    extras: &[&str],
    public: bool,
    swap: Option<PlayerId>,
) -> (GameState, Lists, ObjectId, Vec<StackItem>) {
    let mut hand = vec![LIONS, BURST, STORM, name];
    hand.extend_from_slice(extras);
    let (mut s, lists) = setup(p, &hand, public, swap);
    let lions = hand_card(&s, p, id(LIONS));
    if name != REFUTE {
        paid(&mut s, p, LIONS, &[], 1);
        finish(&mut s);
        assert_eq!(s.objects.get(lions).zone, Zone::Battlefield);
    }
    let victim = if name == WALTZ {
        Target::Object(lions)
    } else {
        Target::Player(p.opponent())
    };
    paid(&mut s, p, BURST, &[victim], 1);
    finish(&mut s);
    paid(&mut s, p, STORM, &[], 6);
    finish(&mut s);
    let (zone, cost) = match name {
        BLAST => (Zone::Battlefield, 5),
        REFUTE => {
            paid(&mut s, p, LIONS, &[], 1);
            (Zone::Stack, 3)
        }
        WALTZ => (Zone::Graveyard, 2),
        _ => unreachable!(),
    };
    assert_eq!(s.objects.get(lions).zone, zone);
    let spell = paid(&mut s, p, name, &[Target::Object(lions)], cost);
    let rows = published(&mut s, spell, 1);
    (s, lists, lions, rows)
}

fn views(s: &GameState, lists: &Lists, rows: &[StackItem]) {
    for viewer in SEATS {
        let input = token_input(s, viewer, lists);
        for (mode, export) in EXPORT_MODES {
            super::super::assert_export_refused(
                export(&input),
                RefusalCodeV1::R2,
                "Limited history has no viewer-safe infoset projection",
                mode,
            );
        }
        super::super::assert_export_refused(
            export_reveal_v4_from_journal(&input, &Default::default()),
            RefusalCodeV1::R2,
            "Limited history has no viewer-safe infoset projection",
            "journal",
        );
        if s.thousand_year_storm_consumer_v1 {
            let facts = capture(s, viewer).unwrap();
            let copies = &facts.triggers.last().unwrap().created_copies;
            assert_eq!(copies.len(), rows.len() - 1);
            for (i, (record, copy)) in copies.iter().zip(&rows[1..]).enumerate() {
                assert_eq!(record.ordinal as usize, i + 1);
                assert!(record.spell.is_copy);
                assert_eq!(record.spell.original_spell.object, copy.source.0);
                assert_eq!(
                    record.spell.current_stack_position,
                    s.stack.iter().position(|r| r == copy).map(|n| n as u32)
                );
            }
        }
    }
}

// All targets are now illegal. The original must not repeat even the
// untargeted portion of the spell. Waltz's target may be back in the
// graveyard, but only as a new object.
fn fizzle(s: &mut GameState, rows: &[StackItem]) {
    assert_eq!(s.stack, rows[..1]);
    ceased(s, &[&rows[1]]);
    let p = rows[0].controller;
    let hand = s.players[p.index()].hand.clone();
    let library = s.players[p.index()].library.clone();
    priority(resolve(s), p);
    assert!(s.stack.is_empty());
    assert_eq!(s.objects.get(rows[0].source).zone, Zone::Graveyard);
    assert_eq!(s.players[p.index()].hand, hand);
    assert_eq!(s.players[p.index()].library, library);
    ceased(s, &[&rows[1]]);
}

#[test]
fn incinerating_blast_cost_and_lethal_damage_wait_for_the_same_copy() {
    // effect.rs:25970 leaves Some(cost), spell_resume None. At engine.rs:33795
    // the Lions have 6 damage, the copy is missing and no offer was committed.
    for p in SEATS {
        for public in [false, true] {
            let (mut s, lists, lions, rows) = line(p, BLAST, &["Island", "Plains"], public, None);
            let before = s.players[p.index()].library.len();
            let d = resolve(&mut s);
            offered(&s, &rows, d, false);
            ceased(&s, &[]);
            views(&s, &lists, &rows);
            assert_eq!(s.objects.get(lions).damage, 6);
            assert_eq!(s.objects.get(lions).zone, Zone::Battlefield);
            for pay in [false, true] {
                let mut branch = s.clone();
                let card = hand_card(&branch, p, id("Plains"));
                let mut d = answer(
                    &mut branch,
                    Action::ChooseOptionalCost(if pay { Cost::Discard } else { Cost::Decline }),
                );
                if pay {
                    discard(&branch, &rows, d, 1, None);
                    views(&branch, &lists, &rows);
                    ceased(&branch, &[]);
                    assert_eq!(branch.objects.get(lions).zone, Zone::Battlefield);
                    d = answer(&mut branch, Action::Discard(vec![card]));
                }
                priority(d, p);
                assert_eq!(
                    branch.objects.get(card).zone,
                    if pay { Zone::Graveyard } else { Zone::Hand }
                );
                assert_eq!(
                    branch.players[p.index()].library.len(),
                    before - usize::from(pay)
                );
                assert_eq!(branch.objects.get(lions).zone, Zone::Graveyard);
                views(&branch, &lists, &rows);
                fizzle(&mut branch, &rows);
            }
        }
    }
}

fn targeted_discard(name: &str, path: u16) {
    use crate::effect::{copy_ends_in_discard, EffectOp};

    for p in SEATS {
        for public in [false, true] {
            let (mut s, lists, lions, rows) = line(p, name, &["Plains"], public, None);
            let root = (crate::card_def::CARD_DEFS[usize::from(id(name))].spell_effect)().unwrap();
            assert!(copy_ends_in_discard(&rows[1], &root));
            assert!(!copy_ends_in_discard(&rows[0], &root));
            let EffectOp::Sequence(ops) = root else {
                panic!("expected the printed root sequence");
            };
            let leaf = &ops[usize::from(path)];
            assert!(!copy_ends_in_discard(&rows[1], leaf));
            assert!(!copy_ends_in_discard(
                &rows[1],
                &EffectOp::Sequence(vec![leaf.clone()])
            ));
            let before = s.players[p.index()].library.len();
            let d = resolve(&mut s);
            discard(&s, &rows, d, 1, Some(path));
            ceased(&s, &[]);
            views(&s, &lists, &rows);
            assert_eq!(
                s.players[p.index()].library.len(),
                before - usize::from(name == REFUTE)
            );
            let card = if name == REFUTE {
                assert_eq!(s.objects.get(lions).zone, Zone::Graveyard);
                hand_card(&s, p, id("Plains"))
            } else {
                assert_eq!(s.objects.get(lions).zone, Zone::Hand);
                lions
            };
            priority(answer(&mut s, Action::Discard(vec![card])), p);
            assert_eq!(s.objects.get(card).zone, Zone::Graveyard);
            assert_eq!(s.players[p.index()].hand.len(), 1);
            views(&s, &lists, &rows);
            fizzle(&mut s, &rows);
        }
    }
}

#[test]
fn refute_counters_once_then_loots() {
    // effect.rs:10649 is false. At engine.rs:33795 the Lions are already
    // countered, one card was drawn and 25848 left Some(count 1, None).
    targeted_discard(REFUTE, 2);
}

#[test]
fn waltz_returns_then_can_discard_its_target() {
    // effect.rs:25848 leaves Some(count 1, None) without pending_effect.
    // At engine.rs:33795 both the Lions and Plains are still in hand.
    targeted_discard(WALTZ, 1);
}

#[test]
fn an_empty_hand_skips_blast_payment() {
    for p in SEATS {
        // Positive control at effect.rs:25968, no pending cost, immediate
        // Cease at engine.rs:33774. No player may pay with the resolving card.
        let (mut s, _, lions, rows) = line(p, BLAST, &[], false, None);
        priority(resolve(&mut s), p);
        assert!(s.players[p.index()].hand.is_empty());
        assert_eq!(s.objects.get(lions).zone, Zone::Graveyard);
        assert!(!s
            .engine
            .event_history
            .iter()
            .any(|e| matches!(e, Event::SpellResolutionOptionalCostOfferedV1 { .. })));
        fizzle(&mut s, &rows);
    }
}

#[test]
fn a_single_returned_card_is_a_forced_discard() {
    for p in SEATS {
        // effect.rs:25853 stages the one-card discard. engine.rs:33795
        // halts before 24069 can take the forced answer.
        let (mut s, _, lions, rows) = line(p, WALTZ, &[], false, None);
        let generation = s.objects.get(lions).zone_change_count;
        priority(resolve(&mut s), p);
        assert!(s.players[p.index()].hand.is_empty());
        assert_eq!(s.objects.get(lions).zone, Zone::Graveyard);
        assert_eq!(s.objects.get(lions).zone_change_count, generation + 2);
        fizzle(&mut s, &rows);
    }
}

#[test]
fn zero_target_waltz_has_no_discard_with_an_empty_hand() {
    // effect.rs:25848 stages Some(count 1, None) even for zero cards.
    // engine.rs:33795 halts before auto-resolution at 24069.
    for p in SEATS {
        let (mut s, _) = setup(p, &[BURST, STORM, WALTZ], false, None);
        paid(&mut s, p, BURST, &[Target::Player(p.opponent())], 1);
        finish(&mut s);
        paid(&mut s, p, STORM, &[], 6);
        finish(&mut s);
        let spell = paid(&mut s, p, WALTZ, &[], 2);
        let rows = published(&mut s, spell, 1);
        priority(resolve(&mut s), p);
        assert_eq!(s.stack, rows[..1]);
        ceased(&s, &[&rows[1]]);
        assert!(!s
            .engine
            .event_history
            .iter()
            .any(|e| matches!(e, Event::ResolutionDiscardWaitsV1 { .. })));
        priority(resolve(&mut s), p);
        assert!(s.stack.is_empty());
        assert_eq!(s.objects.get(spell).zone, Zone::Graveyard);
        assert!(s.players[p.index()].hand.is_empty());
        ceased(&s, &[&rows[1]]);
    }
}

#[test]
fn sibling_blasts_have_separate_offers_and_cease_only_after_their_own_answers() {
    // engine.rs:33795 halts on the upper copy with six damage marked,
    // Some(cost) and no offer. The 0/5 Turtle has +6/+6 until end of turn.
    for p in SEATS {
        let (mut s, lists) = setup(
            p,
            &[
                "Aegis Turtle",
                "Giant Growth",
                "Giant Growth",
                STORM,
                BLAST,
                "Plains",
                "Island",
            ],
            true,
            None,
        );
        let turtle = paid(&mut s, p, "Aegis Turtle", &[], 1);
        finish(&mut s);
        let target = [Target::Object(turtle)];
        for _ in 0..2 {
            paid(&mut s, p, "Giant Growth", &target, 1);
            finish(&mut s);
        }
        paid(&mut s, p, STORM, &[], 6);
        finish(&mut s);
        let spell = paid(&mut s, p, BLAST, &target, 5);
        let rows = published(&mut s, spell, 2);
        let d = resolve(&mut s);
        offered(&s, &rows, d, false);
        views(&s, &lists, &rows);
        priority(answer(&mut s, Action::ChooseOptionalCost(Cost::Decline)), p);
        assert_eq!(s.objects.get(turtle).damage, 6);
        assert_eq!(s.stack, rows[..2]);
        ceased(&s, &[&rows[2]]);
        let d = resolve(&mut s);
        offered(&s, &rows[..2], d, false);
        let d = answer(&mut s, Action::ChooseOptionalCost(Cost::Discard));
        discard(&s, &rows[..2], d, 1, None);
        views(&s, &lists, &rows);
        assert_eq!(s.objects.get(turtle).damage, 12);
        ceased(&s, &[&rows[2]]);
        let card = hand_card(&s, p, id("Plains"));
        priority(answer(&mut s, Action::Discard(vec![card])), p);
        assert_eq!(s.objects.get(turtle).zone, Zone::Graveyard);
        assert_eq!(s.stack, rows[..1]);
        priority(resolve(&mut s), p);
        assert!(s.stack.is_empty());
        assert_eq!(s.objects.get(spell).zone, Zone::Graveyard);
        ceased(&s, &[&rows[2], &rows[1]]);
    }
}

#[test]
fn two_zero_target_waltzes_discard_in_reverse_creation_order_before_the_original() {
    // engine.rs:33795 halts on copy 2 with Some(count 1, None). Only
    // [original, copy 1] remain. No target is required to get this far.
    for p in SEATS {
        let (mut s, lists) = setup(
            p,
            &[
                BURST, BURST, STORM, WALTZ, "Plains", "Plains", "Island", "Island",
            ],
            true,
            None,
        );
        for _ in 0..2 {
            paid(&mut s, p, BURST, &[Target::Player(p.opponent())], 1);
            finish(&mut s);
        }
        paid(&mut s, p, STORM, &[], 6);
        finish(&mut s);
        let spell = paid(&mut s, p, WALTZ, &[], 2);
        let rows = published(&mut s, spell, 2);
        let mut gone = vec![];
        for i in (0..=2).rev() {
            let d = resolve(&mut s);
            if i > 0 {
                discard(&s, &rows[..=i], d, 1, Some(1));
            } else {
                assert!(matches!(d, Decision::Discard { player, count: 1, .. } if player == p));
                assert_eq!(s.stack, rows[..1]);
            }
            views(&s, &lists, &rows);
            ceased(&s, &gone);
            let card = s.players[p.index()].hand[0];
            priority(answer(&mut s, Action::Discard(vec![card])), p);
            assert_eq!(s.objects.get(card).zone, Zone::Graveyard);
            assert_eq!(s.stack, rows[..i]);
            if i > 0 {
                gone.push(&rows[i]);
            }
            ceased(&s, &gone);
        }
        assert_eq!(s.players[p.index()].hand.len(), 1);
        assert_eq!(s.objects.get(spell).zone, Zone::Graveyard);
        views(&s, &lists, &rows);
    }
}

#[test]
fn intervening_essence_scatter_invalidates_both_refutes_before_the_loot() {
    // Control. With no legal target neither Refute should reach 33795.
    for p in SEATS {
        let (mut s, _, lions, rows) = line(p, REFUTE, &["Island"], false, None);
        let before = s.players[p.index()].clone();
        step(&mut s, Action::Pass).unwrap();
        paid(
            &mut s,
            p.opponent(),
            "Essence Scatter",
            &[Target::Object(lions)],
            2,
        );
        priority(resolve(&mut s), p);
        assert_eq!(s.objects.get(lions).zone, Zone::Graveyard);
        assert_eq!(s.stack, rows);
        s = reload(&s);
        priority(resolve(&mut s), p);
        fizzle(&mut s, &rows);
        assert_eq!(s.players[p.index()].hand, before.hand);
        assert_eq!(s.players[p.index()].library, before.library);
    }
}

#[test]
fn a_boundary_crossing_stops_at_the_copy_offer_discard_wait_or_cease() {
    // At engine.rs:33795 today neither the offer nor the discard-wait
    // receipt exists. The unbounded pilot gets Halted instead.
    for p in SEATS {
        for name in [BLAST, WALTZ] {
            let (mut s, _, lions, rows) = line(p, name, &["Plains"], false, None);
            step(&mut s, Action::Pass).unwrap();
            priority(next(&mut s), p.opponent());
            let receipt: fn(&Event) -> bool = if name == BLAST {
                |e| matches!(e, Event::SpellResolutionOptionalCostOfferedV1 { .. })
            } else {
                |e| matches!(e, Event::ResolutionDiscardWaitsV1 { .. })
            };
            interrupt_at(&s, Action::Pass, &rows[1], receipt);
            step(&mut s, Action::Pass).unwrap();
            let d = next(&mut s);
            let action = if name == BLAST {
                offered(&s, &rows, d, false);
                Action::ChooseOptionalCost(Cost::Decline)
            } else {
                discard(&s, &rows, d, 1, Some(1));
                Action::Discard(vec![lions])
            };
            interrupt_at(&s, action, &rows[1], |e| {
                matches!(e, Event::SpellCopyCeasedV1 { .. })
            });
        }
    }
}

#[test]
fn storm_facts_ignore_an_unseen_hand_swap_while_the_copy_waits() {
    // engine.rs:33795 currently returns Halted instead of a public
    // checkpoint for either the optional cost or the terminal discard.
    for p in SEATS {
        for viewer in SEATS {
            for name in [BLAST, REFUTE, WALTZ] {
                let world = |swap| {
                    let (mut s, lists, _, rows) = line(p, name, &["Island", "Plains"], true, swap);
                    let d = resolve(&mut s);
                    assert!(
                        matches!(
                            d,
                            Decision::ChooseOptionalCost { .. } | Decision::Discard { .. }
                        ),
                        "{d:?}"
                    );
                    views(&s, &lists, &rows);
                    let other = viewer.opponent();
                    let hidden = hand_card(
                        &s,
                        other,
                        id(if swap.is_some() { "Swamp" } else { "Plains" }),
                    );
                    (s.objects.get(hidden).card_def, capture(&s, viewer).unwrap())
                };
                let (a, first) = world(None);
                let (b, second) = world(Some(viewer.opponent()));
                assert_ne!(a, b);
                assert_eq!(first, second);
            }
        }
    }
}
