use super::*;
use crate::effect::{EffectTargetSelectionPurpose, PendingEffectChoice};
use crate::eternal_cards_v1::e3::{self, E3ChoiceV1};
use crate::eternal_legacy_e8a_v1::E8aOpV1;
use crate::eternal_vintage_e7b_v1::E7bOpV1;

/// The only item on the stack, `source`'s spell or ability of `kind`, taken
/// off the stack to resolve, as `resolve_top_of_stack` pops it.
fn resolving(state: &mut GameState, source: ObjectId, kind: StackItemKind) -> StackItem {
    let item = state.stack.pop().unwrap();
    assert_eq!((item.source, item.kind), (source, kind));
    assert!(state.stack.is_empty());
    item
}

/// Puts `mana` in P0's pool.
fn add_mana(state: &mut GameState, mana: &[(ManaColor, u8)]) {
    for &(color, amount) in mana {
        state.players[0].mana_pool[color.pool_index()] = amount;
    }
}

/// Casts `spell` from P0's hand, paying from `mana`, and takes the spell to
/// resolve.
fn cast_spell(state: &mut GameState, spell: ObjectId, mana: &[(ManaColor, u8)]) -> StackItem {
    add_mana(state, mana);
    begin_cast(state, P0, spell);
    finalize_cast(state, Vec::new()).unwrap();
    resolving(state, spell, StackItemKind::Spell)
}

/// Activates `source`'s ability `index`, paying from `mana`, and takes the
/// ability to resolve.
fn activate_ability(
    state: &mut GameState,
    source: ObjectId,
    index: u8,
    mana: &[(ManaColor, u8)],
) -> StackItem {
    add_mana(state, mana);
    begin_activation(state, P0, source, index);
    finalize_activation(state);
    resolving(state, source, StackItemKind::ActivatedAbility)
}

/// Moves `source` from P0's hand onto the battlefield. The driver's trigger
/// placement puts its entry trigger on the stack with `targets`, leaving an
/// open "up to one" slot empty, and the trigger is taken to resolve.
fn enter_with_trigger(state: &mut GameState, source: ObjectId, targets: &[Target]) -> StackItem {
    event::propose_and_commit(state, ProposedEvent::zone_change(source, Zone::Battlefield));
    collect_and_queue_triggers(state);
    let mut chosen = targets.iter();
    while let Some(decision) = drain_pending_triggers_or_decide(state) {
        assert!(
            matches!(&decision, Decision::ChooseTargets { spell, .. } if *spell == source),
            "{decision:?}"
        );
        match chosen.next() {
            Some(&target) => apply_choose_target(state, target).unwrap(),
            None => finish_optional_trigger_targets(state).unwrap(),
        }
    }
    assert!(chosen.next().is_none());
    let item = resolving(state, source, StackItemKind::TriggeredAbility);
    assert_eq!(item.targets, targets);
    item
}

/// The held resolution of `item`, a spell or ability the driver put on the
/// stack, with the context the driver builds for it.
fn held(state: &GameState, item: StackItem) -> EffectContinuation {
    let context = resolution_context(state, &item);
    EffectContinuation {
        resolving_item: item,
        ctx: context,
        frames: Vec::new(),
        choice: None,
        answered_choice_guard: None,
    }
}

fn take_choice(continuation: &mut EffectContinuation) -> E3ChoiceV1 {
    let Some(PendingEffectChoice::SelectTargets {
        purpose: EffectTargetSelectionPurpose::EternalV1 { choice },
        ..
    }) = continuation.choice.take()
    else {
        panic!("expected an Eternal selection")
    };
    *choice
}

fn offer(
    state: &mut GameState,
    item: StackItem,
    op: EternalOpV1,
) -> (EffectContinuation, E3ChoiceV1) {
    let mut pending = held(state, item);
    assert!(e3::drive(state, &mut pending, &op, vec![]).unwrap());
    let choice = take_choice(&mut pending);
    (pending, choice)
}

#[test]
fn imprint_and_sneak_stop_before_registering_the_moved_card() {
    for imprint in [true, false] {
        let mut state = world();
        let (name, op, destination) = if imprint {
            ("Chrome Mox", EternalOpV1::MayImprintFromHandV1, Zone::Exile)
        } else {
            (
                "Sneak Attack",
                EternalOpV1::SneakAttackV1,
                Zone::Battlefield,
            )
        };
        // Chrome Mox's imprint is its entry trigger; Sneak Attack's is its
        // {R} ability.
        let zone = if imprint {
            Zone::Hand
        } else {
            Zone::Battlefield
        };
        let source = put(&mut state, P0, name, zone);
        let card = put(&mut state, P0, "Wild Mongrel", Zone::Hand);
        let item = if imprint {
            enter_with_trigger(&mut state, source, &[])
        } else {
            activate_ability(&mut state, source, 0, &[(ManaColor::R, 1)])
        };
        let (pending, choice) = offer(&mut state, item, op);
        let (fits, crossed) = boundary(
            &state,
            source,
            |s| e3::finish_selection(s, &mut pending.clone(), &choice, &[Target::Object(card)]),
            moved(card, Zone::Hand, destination),
        );
        let registered = |s: &GameState| {
            if imprint {
                !e3::imprint_mana_colors(s, source).is_empty()
            } else {
                standard_cards_v1::is_hasty_copy_incarnation(
                    s,
                    AbilitySourceContractV4::capture(s, card),
                )
            }
        };
        assert!(registered(&fits));
        assert!(!registered(&crossed));
    }
}

#[test]
fn doomsday_stops_in_the_exile_batch_or_before_the_next_chosen_grave_card() {
    let mut state = world();
    let source = put(&mut state, P0, "Doomsday", Zone::Hand);
    let chosen = [
        put(&mut state, P0, "Island", Zone::Graveyard),
        put(&mut state, P0, "Swamp", Zone::Graveyard),
        put(&mut state, P0, "Daze", Zone::Library),
        put(&mut state, P0, "Gush", Zone::Library),
        put(&mut state, P0, "Brainstorm", Zone::Library),
    ];
    let discarded = put(&mut state, P0, "Island", Zone::Library);
    let next_discard = put(&mut state, P0, "Swamp", Zone::Library);
    let item = cast_spell(&mut state, source, &[(ManaColor::B, 3)]);
    let (pending, choice) = offer(&mut state, item, EternalOpV1::DoomsdayPileV1);
    let selected = chosen.map(Target::Object);
    for in_batch in [false, true] {
        let (first, from, to) = if in_batch {
            (discarded, Zone::Library, Zone::Exile)
        } else {
            (chosen[0], Zone::Graveyard, Zone::Library)
        };
        let (fits, crossed) = boundary(
            &state,
            source,
            |s| e3::finish_selection(s, &mut pending.clone(), &choice, &selected),
            moved(first, from, to),
        );
        assert_eq!(fits.players[0].library.as_slice(), &chosen);
        assert_eq!(crossed.objects.get(chosen[1]).zone, Zone::Graveyard);
        if in_batch {
            assert_eq!(crossed.objects.get(next_discard).zone, Zone::Library);
            assert_eq!(crossed.objects.get(chosen[0]).zone, Zone::Graveyard);
        }
    }
    // The batch's last card, or the one chosen graveyard card, is the
    // crossing, and the pile is then the whole library: it is not put in
    // its chosen order.
    for in_batch in [false, true] {
        let mut state = world();
        let source = put(&mut state, P0, "Doomsday", Zone::Hand);
        let kept = [
            put(&mut state, P0, "Daze", Zone::Library),
            put(&mut state, P0, "Gush", Zone::Library),
            put(&mut state, P0, "Brainstorm", Zone::Library),
            put(&mut state, P0, "Island", Zone::Library),
        ];
        let discarded = put(&mut state, P0, "Swamp", Zone::Library);
        let fifth_zone = if in_batch {
            Zone::Library
        } else {
            Zone::Graveyard
        };
        let fifth = put(&mut state, P0, "Island", fifth_zone);
        let item = cast_spell(&mut state, source, &[(ManaColor::B, 3)]);
        let (pending, choice) = offer(&mut state, item, EternalOpV1::DoomsdayPileV1);
        let mut pile = kept.to_vec();
        pile.push(fifth);
        pile.reverse();
        let selected: Vec<_> = pile.iter().copied().map(Target::Object).collect();
        let (first, from, to) = if in_batch {
            (discarded, Zone::Library, Zone::Exile)
        } else {
            (fifth, Zone::Graveyard, Zone::Library)
        };
        let (fits, crossed) = boundary(
            &state,
            source,
            |s| e3::finish_selection(s, &mut pending.clone(), &choice, &selected),
            moved(first, from, to),
        );
        assert_eq!(fits.players[0].library, pile);
        let order = crossed.players[0]
            .library
            .iter()
            .copied()
            .filter(|card| kept.contains(card))
            .collect::<Vec<_>>();
        assert_eq!(order, kept);
    }
}

#[test]
fn atraxa_stops_after_the_first_chosen_card_reaches_hand() {
    let mut state = world();
    let source = put(&mut state, P0, "Atraxa, Grand Unifier", Zone::Hand);
    let first = put(&mut state, P0, "Island", Zone::Library);
    // A revealed card no pick can take, above the second pick: it goes to
    // the bottom only after both picks reach the hand.
    let bottom = put(&mut state, P0, "Island", Zone::Library);
    let second = put(&mut state, P0, "Wild Mongrel", Zone::Library);
    let item = enter_with_trigger(&mut state, source, &[]);
    let (mut pending, choice) = offer(&mut state, item, EternalOpV1::AtraxaRevealV1);
    assert!(
        e3::finish_selection(&mut state, &mut pending, &choice, &[Target::Object(first)]).unwrap()
    );
    let choice = take_choice(&mut pending);
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| e3::finish_selection(s, &mut pending.clone(), &choice, &[Target::Object(second)]),
        moved(first, Zone::Library, Zone::Hand),
    );
    assert_eq!(fits.objects.get(second).zone, Zone::Hand);
    assert_eq!(crossed.objects.get(second).zone, Zone::Library);
    assert_eq!(fits.players[0].library.as_slice(), &[bottom]);
    // No unpicked card goes to the bottom after the crossing.
    assert_eq!(crossed.players[0].library.as_slice(), &[bottom, second]);
}

#[test]
fn stoneforge_wishclaw_and_cloak_stop_before_their_following_effects() {
    for (name, op, owner, from, to, picked) in [
        (
            "Stoneforge Mystic",
            E8aOpV1::StoneforgeSearchV1,
            P0,
            Zone::Library,
            Zone::Hand,
            "Lion Sash",
        ),
        (
            "Wishclaw Talisman",
            E8aOpV1::WishclawSearchV1,
            P0,
            Zone::Library,
            Zone::Hand,
            "Island",
        ),
        (
            "Cloak and Dagger, Entwined",
            E8aOpV1::CloakAndDaggerV1,
            P1,
            Zone::Hand,
            Zone::Exile,
            "Wild Mongrel",
        ),
    ] {
        let mut state = world();
        let source = put(&mut state, P0, name, Zone::Hand);
        let card = put(&mut state, owner, picked, from);
        let wishclaw = op == E8aOpV1::WishclawSearchV1;
        if wishclaw {
            // Three more library cards, so the shuffle after the search
            // draws randomness, and an opponent's Wan Shi Tong, Librarian,
            // which records the search as the library is shuffled.
            for other in ["Swamp", "Daze", "Gush"] {
                put(&mut state, P0, other, Zone::Library);
            }
            put(&mut state, P1, "Wan Shi Tong, Librarian", Zone::Battlefield);
        }
        let targets = if op == E8aOpV1::CloakAndDaggerV1 {
            vec![Target::Player(P1)]
        } else {
            vec![]
        };
        // Stoneforge Mystic's search and Cloak and Dagger's exile are entry
        // triggers. Wishclaw Talisman enters with its three wish counters and
        // its search is its {1}, {T} ability.
        let item = if wishclaw {
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(source, Zone::Battlefield),
            );
            activate_ability(&mut state, source, 0, &[(ManaColor::C, 1)])
        } else {
            enter_with_trigger(&mut state, source, &targets)
        };
        let (pending, choice) = offer(&mut state, item, EternalOpV1::E8aV1(op.clone()));
        let (fits, crossed) = boundary(
            &state,
            source,
            |s| e3::finish_selection(s, &mut pending.clone(), &choice, &[Target::Object(card)]),
            moved(card, from, to),
        );
        let tail = |s: &GameState| match op {
            E8aOpV1::StoneforgeSearchV1 => s
                .known_hand_cards(P1, P0)
                .iter()
                .any(|entry| entry.object == card),
            E8aOpV1::WishclawSearchV1 => s.objects.get(source).controller == P1,
            E8aOpV1::CloakAndDaggerV1 => s
                .eternal_v1
                .as_ref()
                .is_some_and(|e| !e.e8a.cloak_exiles.is_empty()),
            _ => unreachable!(),
        };
        assert!(tail(&fits), "{name}");
        assert!(!tail(&crossed), "{name}");
        if wishclaw {
            // The library is shuffled and the search recorded before control
            // changes (eternal_legacy_e8a_v1.rs `shuffle`): neither happens
            // after the crossing.
            let searches = |s: &GameState| {
                s.eternal_v1
                    .as_ref()
                    .map_or(0, |e| e.c8c.librarian_search_triggers.len())
            };
            let library = |s: &GameState| {
                let mut cards = s.players[0].library.clone();
                cards.retain(|&other| other != card);
                cards
            };
            assert_eq!(searches(&fits), searches(&state) + 1);
            assert_eq!(crossed.legacy_rng(), state.legacy_rng());
            assert_eq!(
                crossed.environment_randomization_v2(),
                state.environment_randomization_v2()
            );
            assert_eq!(library(&crossed), library(&state));
            assert_eq!(searches(&crossed), searches(&state));
        }
    }
}

#[test]
fn minsc_sacrifice_and_reflexive_damage_stop_before_their_journals() {
    let mut state = world();
    let source = put(&mut state, P0, "Minsc & Boo, Timeless Heroes", Zone::Hand);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(source, Zone::Battlefield),
    );
    // The fixture starts after the planeswalker's entry trigger.
    state.engine.event_log.clear();
    let boo = put(&mut state, P0, "Boo Token", Zone::Battlefield);
    let mongrel = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    let draw = put(&mut state, P0, "Island", Zone::Library);
    begin_activation(&mut state, P0, source, 1);
    finalize_activation(&mut state);
    let row = state.stack.pop().unwrap();
    let op = EternalOpV1::E7bV1(E7bOpV1::MinscSacrificeV1);
    // The resolving item is the actual loyalty activation.
    let mut pending = held(&state, row);
    assert!(e3::drive(&mut state, &mut pending, &op, vec![]).unwrap());
    let choice = take_choice(&mut pending);
    let (mut paid, crossed) = boundary(
        &state,
        source,
        |s| e3::finish_selection(s, &mut pending.clone(), &choice, &[Target::Object(boo)]),
        moved(boo, Zone::Battlefield, Zone::Graveyard),
    );
    assert!(crossed
        .eternal_v1
        .as_ref()
        .is_none_or(|e| e.e7b.queued_triggers.is_empty()));
    assert_eq!(
        paid.eternal_v1.as_ref().unwrap().e7b.queued_triggers.len(),
        1
    );
    // A creature that is not a Hamster has no sacrifice journal: its
    // reflexive trigger is queued right after the move.
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| e3::finish_selection(s, &mut pending.clone(), &choice, &[Target::Object(mongrel)]),
        moved(mongrel, Zone::Battlefield, Zone::Graveyard),
    );
    assert_eq!(
        fits.eternal_v1.as_ref().unwrap().e7b.queued_triggers.len(),
        1
    );
    assert!(crossed
        .eternal_v1
        .as_ref()
        .is_none_or(|e| e.e7b.queued_triggers.is_empty()));
    start_at(&mut paid, 0);
    collect_and_queue_triggers(&mut paid);
    assert!(matches!(
        drain_pending_triggers_or_decide(&mut paid),
        Some(Decision::ChooseTargets { .. })
    ));
    apply_choose_target(&mut paid, Target::Player(P1)).unwrap();
    assert!(drain_pending_triggers_or_decide(&mut paid).is_none());
    assert_eq!(paid.stack.last().unwrap().source, source);
    let (fits, crossed) = boundary(
        &paid,
        source,
        resolve_top_of_stack,
        |e| matches!(e, CommittedEvent::Damage { source: id, target: Target::Player(P1), .. } if *id == source),
    );
    assert_eq!(fits.objects.get(draw).zone, Zone::Hand);
    assert_eq!(crossed.objects.get(draw).zone, Zone::Library);
    assert!(!crossed.engine.event_history.iter().any(|e| matches!(e,
        CommittedEvent::EternalOwnedDrawV1 { journal } if matches!(**journal,
            crate::eternal_cards_v1::owned_draws_v1::JournalV1::MinscDamageCompleted { .. }))));
}

/// Keep the held continuation observable. E3 settles the halt even if a leaf
/// has already staged a choice after the crossing.
fn choice_at_receipt(
    origin: &GameState,
    held: &EffectContinuation,
    run: impl Fn(&mut GameState, &mut EffectContinuation) -> Result<bool, String>,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> ((GameState, EffectContinuation), GameState) {
    use crate::step_bound_v1::{late_reads_v1, work_exceeded_v1, RECONSTRUCTION_CROSSED_V1};

    let (fit, (crossed, _)) = around_receipt(
        origin,
        |s| {
            let mut pending = held.clone();
            late_charges_v1::take();
            late_charges_v1::take_crossings();
            late_reads_v1::take();
            late_writes_v1::take();
            let result = run(s, &mut pending);
            let charges = late_charges_v1::take();
            let reads = late_reads_v1::take();
            let writes = late_writes_v1::take();
            assert!(charges.is_empty(), "{charges:?}");
            assert!(reads.is_empty(), "{reads:?}");
            assert!(writes.is_empty(), "{writes:?}");
            let crossed = work_exceeded_v1(s);
            assert_eq!(late_charges_v1::take_crossings(), u64::from(crossed));
            if crossed {
                assert_eq!(steps_since_decision_v1(s), STEP_BOUND_V1 + 1);
                assert_eq!(result.unwrap_err(), RECONSTRUCTION_CROSSED_V1);
                assert_eq!(
                    s.engine.halted,
                    Some((UnsupportedMechanic::StepBoundExceeded, held.ctx.source))
                );
                assert!(pending.choice.is_none());
            } else {
                assert_eq!(s.engine.halted, None);
                assert!(result.unwrap());
                assert!(pending.choice.is_some());
            }
            pending
        },
        receipt,
    );
    (fit, crossed)
}

#[test]
fn ringleader_stops_at_each_goblin_before_building_the_bottom_order() {
    use crate::eternal_premodern_p1a_v1::{P1aChoiceV1, P1aOpV1};

    let mut state = world();
    let first = put(&mut state, P0, "Mogg Fanatic", Zone::Library);
    let island = put(&mut state, P0, "Island", Zone::Library);
    let second = put(&mut state, P0, "Goblin Lackey", Zone::Library);
    let swamp = put(&mut state, P0, "Swamp", Zone::Library);
    let source = put(&mut state, P0, "Goblin Ringleader", Zone::Hand);
    let item = enter_with_trigger(&mut state, source, &[]);
    let pending = held(&state, item);
    let op = EternalOpV1::P1aV1(P1aOpV1::RingleaderV1);
    let run = |s: &mut GameState, p: &mut EffectContinuation| e3::drive(s, p, &op, vec![]);
    let (_, stopped) = choice_at_receipt(
        &state,
        &pending,
        run,
        moved(first, Zone::Library, Zone::Hand),
    );
    assert_eq!(stopped.objects.get(first).zone, Zone::Hand);
    assert_eq!(stopped.objects.get(second).zone, Zone::Library);

    let ((fits, mut offered), stopped) = choice_at_receipt(
        &state,
        &pending,
        run,
        moved(second, Zone::Library, Zone::Hand),
    );
    for s in [&fits, &stopped] {
        assert_eq!(s.players[0].hand, [first, second]);
        assert_eq!(s.players[0].library, [island, swamp]);
    }
    let choice = take_choice(&mut offered);
    assert_eq!(
        choice.kind,
        e3::E3ChoiceKindV1::P1aV1(P1aChoiceV1::RingleaderBottomV1)
    );
    assert_eq!(
        choice.candidates,
        [Target::Object(island), Target::Object(swamp)]
    );
    assert!(choice.ordered);
    assert_eq!((choice.min, choice.max), (2, 2));
}

#[test]
fn ice_tap_stops_before_scheduling_the_draw() {
    use crate::eternal_premodern_p1a_v1::P1aOpV1;

    let mut state = world();
    let top = put(&mut state, P0, "Island", Zone::Library);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let source = put(&mut state, P0, "Fire // Ice", Zone::Hand);
    // Fund either half so that the driver asks which one to cast.
    add_mana(&mut state, &[(ManaColor::U, 1), (ManaColor::R, 1)]);
    issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseSpellMode(1)).unwrap();
    drive_to_item(
        &mut state,
        source,
        StackItemKind::Spell,
        Some(Target::Object(elves)),
        &[],
    );
    let item = resolving(&mut state, source, StackItemKind::Spell);
    let pending = held(&state, item);
    let op = EternalOpV1::P1aV1(P1aOpV1::IceV1);
    let (fit, stopped) = around_receipt(
        &state,
        |s| {
            let mut p = pending.clone();
            let result = e3::drive(s, &mut p, &op, vec![]);
            (result, p.frames)
        },
        |e| matches!(e, CommittedEvent::Tap { object } if *object == elves),
    );
    let (fits, (result, frames)) = fit;
    assert!(!result.unwrap());
    assert_eq!(steps_since_decision_v1(&fits), STEP_BOUND_V1);
    assert!(matches!(
        frames.as_slice(),
        [crate::effect::EffectFrame::Program {
            op: EffectOp::DrawCards { count: 1, .. },
            ..
        }]
    ));
    let (crossed, (result, frames)) = stopped;
    assert_eq!(
        result.unwrap_err(),
        crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1
    );
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    assert!(frames.is_empty());
    for s in [&fits, &crossed] {
        assert!(s.objects.get(elves).tapped);
        assert_eq!(s.objects.get(top).zone, Zone::Library);
    }
}

#[test]
fn ichorid_stops_when_its_chosen_black_creature_moves_to_exile() {
    let mut state = world();
    let source = put(&mut state, P0, "Ichorid", Zone::Graveyard);
    let other = put(&mut state, P0, "Gurmag Angler", Zone::Graveyard);
    let item = resolving_item(&state, source, StackItemKind::TriggeredAbility, &[]);
    let (pending, choice) = offer(&mut state, item, EternalOpV1::E7bV1(E7bOpV1::IchoridV1));
    assert_eq!(choice.candidates, [Target::Object(other)]);
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| {
            let mut p = pending.clone();
            let answer = e3::finish_selection(s, &mut p, &choice, &[Target::Object(other)]);
            if crate::step_bound_v1::work_exceeded_v1(s) {
                assert_eq!(
                    answer.unwrap_err(),
                    crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1
                );
            } else {
                assert!(!answer.unwrap());
            }
        },
        moved(other, Zone::Graveyard, Zone::Exile),
    );
    assert_eq!(fits.objects.get(other).zone, Zone::Exile);
    assert_eq!(fits.objects.get(source).zone, Zone::Battlefield);
    assert_eq!(crossed.objects.get(other).zone, Zone::Exile);
    assert_eq!(crossed.objects.get(source).zone, Zone::Graveyard);
}

#[test]
fn chain_of_vapor_stops_at_return_sacrifice_marker_and_land_move() {
    use crate::eternal_vintage_e7b_v1::E7bChoiceV1;

    let mut state = world();
    let source = put(&mut state, P0, "Chain of Vapor", Zone::Hand);
    let target = put(&mut state, P1, "Wild Mongrel", Zone::Battlefield);
    let land = put(&mut state, P1, "Island", Zone::Battlefield);
    let other = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    add_mana(&mut state, &[(ManaColor::U, 1)]);
    begin_cast(&mut state, P0, source);
    apply_choose_target(&mut state, Target::Object(target)).unwrap();
    finalize_cast(&mut state, Vec::new()).unwrap();
    let item = resolving(&mut state, source, StackItemKind::Spell);
    let pending = held(&state, item);
    let op = EternalOpV1::E7bV1(E7bOpV1::ChainOfVaporV1);

    let ((returned, mut pending), stopped) = choice_at_receipt(
        &state,
        &pending,
        |s, p| e3::drive(s, p, &op, vec![]),
        moved(target, Zone::Battlefield, Zone::Hand),
    );
    assert_eq!(stopped.objects.get(target).zone, Zone::Hand);
    assert_eq!(stopped.objects.get(land).zone, Zone::Battlefield);
    assert_eq!(steps_since_decision_v1(&returned), STEP_BOUND_V1);
    let choice = take_choice(&mut pending);
    assert_eq!(
        choice.kind,
        e3::E3ChoiceKindV1::E7bV1(E7bChoiceV1::ChainSacrificeV1)
    );
    assert_eq!(choice.player, P1);
    assert_eq!(choice.candidates, [Target::Object(land)]);

    let sacrifice = |s: &mut GameState, p: &mut EffectContinuation| {
        e3::finish_selection(s, p, &choice, &[Target::Object(land)])
    };
    let ((marker_fit, _), marker_crossed) = choice_at_receipt(
        &returned,
        &pending,
        sacrifice,
        |e| matches!(e, CommittedEvent::Sacrificed { object, controller_before: P1, .. } if *object == land),
    );
    assert_eq!(marker_crossed.objects.get(land).zone, Zone::Battlefield);

    let ((paid, mut next), move_crossed) = choice_at_receipt(
        &returned,
        &pending,
        sacrifice,
        moved(land, Zone::Battlefield, Zone::Graveyard),
    );
    // With the marker at 65,536 the move itself is the crossing record.
    assert_eq!(steps_since_decision_v1(&marker_fit), STEP_BOUND_V1 + 1);
    assert_eq!(marker_fit, move_crossed);
    assert_eq!(move_crossed.objects.get(land).zone, Zone::Graveyard);
    assert_eq!(steps_since_decision_v1(&paid), STEP_BOUND_V1);
    assert_eq!(paid.objects.get(land).zone, Zone::Graveyard);
    let copy = take_choice(&mut next);
    assert_eq!(
        copy.kind,
        e3::E3ChoiceKindV1::E7bV1(E7bChoiceV1::ChainCopyTargetV1)
    );
    assert_eq!(copy.player, P1);
    assert_eq!(copy.candidates, [Target::Object(other)]);
}

#[test]
fn beseech_stops_on_the_hand_move_before_shuffling_or_offering_the_cast() {
    use crate::environment_randomization_v2::PhysicalOwnerV2;
    use crate::eternal_e5a_v1::{E5aChoiceV1, E5aOpV1};

    let mut state =
        GameState::new_from_libraries_environment_v2(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    let payment = put(&mut state, P0, "Chrome Mox", Zone::Battlefield);
    let source = put(&mut state, P0, "Beseech the Mirror", Zone::Hand);
    let first = put(&mut state, P0, "Island", Zone::Library);
    let card = put(&mut state, P0, "Wild Mongrel", Zone::Library);
    let last = put(&mut state, P0, "Swamp", Zone::Library);

    // Paying bargain makes the next offer observable on the exact fit.
    add_mana(&mut state, &[(ManaColor::B, 4)]);
    begin_cast(&mut state, P0, source);
    apply_choose_optional_additional_cost(&mut state, 1).unwrap();
    assert!(drain_pending_cast_or_decide(&mut state).is_none());
    assert_eq!(state.objects.get(payment).zone, Zone::Graveyard);
    let item = resolving(&mut state, source, StackItemKind::Spell);
    let (pending, search) = offer(&mut state, item, EternalOpV1::E5aV1(E5aOpV1::BeseechV1));
    assert_eq!(
        search.kind,
        e3::E3ChoiceKindV1::E5aV1(E5aChoiceV1::BeseechSearchV1 { bargained: true })
    );

    let ordinal = |s: &GameState| {
        s.environment_randomization_v2()
            .unwrap()
            .next_live_shuffle_ordinal(PhysicalOwnerV2::P0)
    };
    assert_eq!(ordinal(&state), 0);
    let ((fit, mut next), crossed) = choice_at_receipt(
        &state,
        &pending,
        |s, p| e3::finish_selection(s, p, &search, &[Target::Object(card)]),
        moved(card, Zone::Library, Zone::Hand),
    );
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.players[0].hand, [card]);
    assert_eq!(ordinal(&fit), 1);
    let cast = take_choice(&mut next);
    assert_eq!(
        cast.kind,
        e3::E3ChoiceKindV1::E5aV1(E5aChoiceV1::BeseechCastV1)
    );
    assert_eq!(cast.candidates, [Target::Object(card)]);
    assert_eq!(cast.bindings, [crate::eternal_e5a_v1::bind(&fit, card)]);

    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    assert_eq!(crossed.players[0].hand, [card]);
    assert_eq!(crossed.players[0].library, [first, last]);
    assert_eq!(ordinal(&crossed), 0);
}
