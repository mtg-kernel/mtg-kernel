use super::*;
use crate::eternal_legacy_e8a_v1::{CloakExileV1, E8aOpV1};
use crate::eternal_vintage_e7b_v1::E7bOpV1;

#[test]
fn exile_effects_stop_before_their_link_counter_or_life_gain() {
    use E8aOpV1::*;
    for (name, op, from) in [
        ("Emperor of Bones", EmperorExileV1, Zone::Graveyard),
        ("Flickerwisp", FlickerwispV1, Zone::Battlefield),
        ("Lion Sash", LionSashExileV1, Zone::Graveyard),
        ("Skyclave Apparition", SkyclaveExileV1, Zone::Battlefield),
        ("Solitude", SolitudeV1, Zone::Battlefield),
    ] {
        let mut state = world();
        // Emperor of Bones's exile is its beginning-of-combat trigger and Lion
        // Sash's its activated ability, of a permanent already in play. The
        // others are entry triggers of the creature cast from hand.
        let cast = !matches!(op, EmperorExileV1 | LionSashExileV1);
        let zone = if cast { Zone::Hand } else { Zone::Battlefield };
        let source = put(&mut state, P0, name, zone);
        let target = put(&mut state, P1, "Wild Mongrel", from);
        let kind = if op == LionSashExileV1 {
            state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
            issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 0)).unwrap();
            StackItemKind::ActivatedAbility
        } else {
            if cast {
                // {1}{W}{W}, or Solitude's {3}{W}{W}.
                let generic = if op == SolitudeV1 { 3 } else { 1 };
                state.players[0].mana_pool[ManaColor::W.pool_index()] = 2;
                state.players[0].mana_pool[ManaColor::C.pool_index()] = generic;
                issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
            }
            StackItemKind::TriggeredAbility
        };
        let context = stack_context(&mut state, source, kind, Some(Target::Object(target)), &[]);
        let (fits, crossed) = boundary(
            &state,
            source,
            |s| standard_cards_v1::execute(&standard(EternalOpV1::E8aV1(op.clone())), &context, s),
            moved(target, from, Zone::Exile),
        );
        let tail = |s: &GameState| match op {
            EmperorExileV1 => s
                .eternal_v1
                .as_ref()
                .is_some_and(|e| !e.e8a.emperor_exiles.is_empty()),
            FlickerwispV1 => s
                .eternal_v1
                .as_ref()
                .is_some_and(|e| !e.e8a.end_step_returns.is_empty()),
            LionSashExileV1 => s.objects.get(source).counters.plus1_plus1 == 1,
            SkyclaveExileV1 => s
                .eternal_v1
                .as_ref()
                .is_some_and(|e| !e.e8a.skyclave_exiles.is_empty()),
            SolitudeV1 => s.players[1].life > state.players[1].life,
            _ => unreachable!(),
        };
        assert!(tail(&fits), "{name}");
        assert!(!tail(&crossed), "{name}");
        assert_eq!(crossed.objects.get(target).zone, Zone::Exile);
    }
}

#[test]
fn cloak_departure_keeps_the_outer_flickerwisp_source_on_a_nested_return() {
    for battlefield in [false, true] {
        let mut state = world();
        let source = put(&mut state, P0, "Flickerwisp", Zone::Hand);
        let cloak = put(
            &mut state,
            P1,
            "Cloak and Dagger, Entwined",
            Zone::Battlefield,
        );
        let first = put(&mut state, P1, "Wild Mongrel", Zone::Exile);
        let second = put(&mut state, P1, "Island", Zone::Exile);
        // Flickerwisp is cast; its entry trigger targets the Cloak.
        state.players[0].mana_pool[ManaColor::W.pool_index()] = 2;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
        issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
        let context = stack_context(
            &mut state,
            source,
            StackItemKind::TriggeredAbility,
            Some(Target::Object(cloak)),
            &[],
        );
        // The cards the Cloak exiled, recorded once the trigger is on the
        // stack.
        for (id, to_battlefield) in [(first, battlefield), (second, false)] {
            let record = CloakExileV1 {
                source: link(&state, cloak),
                card: link(&state, id),
                to_battlefield,
            };
            state
                .eternal_v1
                .get_or_insert_with(Default::default)
                .e8a
                .cloak_exiles
                .push(record);
        }
        let destination = if battlefield {
            Zone::Battlefield
        } else {
            Zone::Hand
        };
        let (fits, crossed) = boundary(
            &state,
            source,
            |s| {
                standard_cards_v1::execute(
                    &standard(EternalOpV1::E8aV1(E8aOpV1::FlickerwispV1)),
                    &context,
                    s,
                )
            },
            moved(first, Zone::Exile, destination),
        );
        assert_eq!(fits.objects.get(second).zone, Zone::Hand);
        assert_eq!(crossed.objects.get(second).zone, Zone::Exile);
        assert!(crossed.eternal_v1.unwrap().e8a.end_step_returns.is_empty());
    }
}

#[test]
fn tamiyo_stops_in_exile_before_returning_transformed() {
    let mut state = world();
    let source = put(
        &mut state,
        P0,
        "Tamiyo, Inquisitive Student",
        Zone::Battlefield,
    );
    let context = ctx(&state, source, &[]);
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| {
            standard_cards_v1::execute(
                &standard(EternalOpV1::ExileThenReturnTransformedV1),
                &context,
                s,
            )
        },
        moved(source, Zone::Battlefield, Zone::Exile),
    );
    assert_eq!(fits.objects.get(source).v4.face_index, 1);
    assert_eq!(fits.objects.get(source).zone, Zone::Battlefield);
    assert_eq!(crossed.objects.get(source).zone, Zone::Exile);
}

#[test]
fn tamiyo_ultimate_stops_on_the_last_draw_before_lifting_the_hand_limit() {
    let mut state = world();
    let source = put(
        &mut state,
        P0,
        "Tamiyo, Inquisitive Student",
        Zone::Battlefield,
    );
    for _ in 0..6 {
        put(&mut state, P0, "Island", Zone::Library);
    }
    for _ in 0..3 {
        event::propose_and_commit(&mut state, event::ProposedEvent::draw(P0));
    }
    drive_to_item(
        &mut state,
        source,
        StackItemKind::TriggeredAbility,
        None,
        &[],
    );
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    assert_eq!(state.objects.get(source).v4.face_index, 1);
    crate::planeswalker_v1::change_loyalty(&mut state, source, 5);
    assert_eq!(crate::planeswalker_v1::loyalty(&state, source), Some(7));
    issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 2)).unwrap();
    drive_to_item(
        &mut state,
        source,
        StackItemKind::ActivatedAbility,
        None,
        &[],
    );
    assert_eq!(state.objects.get(source).zone, Zone::Graveyard);

    // No replacement choice. The second draw of the three-card library
    // commits even when its receipt crosses, but the hand-size change waits.
    let library = &state.players[0].library;
    assert_eq!(library.len(), 3);
    let unlimited = |s: &GameState| {
        s.eternal_v1
            .as_ref()
            .is_some_and(|eternal| eternal.no_maximum_hand_size[0])
    };
    assert!(!unlimited(&state));
    let (fits, crossed) = boundary(
        &state,
        source,
        resolve_top_of_stack,
        |e| matches!(e, CommittedEvent::Draw { player: P0, object: Some(card) } if *card == library[1]),
    );
    for branch in [&fits, &crossed] {
        assert!(branch.stack.is_empty());
        assert!(branch.engine.pending_effect.is_none());
        assert_eq!(branch.players[0].library, library[2..]);
        assert!(branch.players[0].hand.ends_with(&library[..2]));
        assert_eq!(branch.players[0].draws_this_turn, 5);
    }
    assert!(unlimited(&fits));
    assert!(!unlimited(&crossed));
}

#[test]
fn emrakul_graveyard_batch_stops_before_the_second_move_and_shuffle() {
    let mut state = world();
    // Two library cards, so a shuffle consumes randomness.
    for card in ["Plains", "Forest"] {
        put(&mut state, P0, card, Zone::Library);
    }
    let source = put(&mut state, P0, "Emrakul, the Aeons Torn", Zone::Hand);
    // Emrakul is put into the graveyard first, so its move is the batch's
    // first.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(source, Zone::Graveyard),
    );
    let second = put(&mut state, P0, "Island", Zone::Graveyard);
    let context = stack_context(
        &mut state,
        source,
        StackItemKind::TriggeredAbility,
        None,
        &[],
    );
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| {
            standard_cards_v1::execute(
                &standard(EternalOpV1::ShuffleGraveyardIntoLibrary),
                &context,
                s,
            )
        },
        moved(source, Zone::Graveyard, Zone::Library),
    );
    assert_eq!(fits.objects.get(second).zone, Zone::Library);
    assert_eq!(crossed.objects.get(second).zone, Zone::Graveyard);
    // The completed run shuffles the library; the crossed run does not.
    assert_ne!(fits.legacy_rng(), state.legacy_rng());
    assert_eq!(crossed.legacy_rng(), state.legacy_rng());
}

#[test]
fn ragavan_exiles_without_publishing_permission_on_crossing() {
    let mut state = world();
    let source = put(
        &mut state,
        P0,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    let top = state.players[1].library[0];
    // Ragavan attacks; its combat damage trigger goes on the stack.
    let context = stack_context(
        &mut state,
        source,
        StackItemKind::TriggeredAbility,
        None,
        &[source],
    );
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| {
            standard_cards_v1::execute(
                &standard(EternalOpV1::E7bV1(E7bOpV1::RagavanV1)),
                &context,
                s,
            )
        },
        moved(top, Zone::Library, Zone::Exile),
    );
    assert!(fits
        .engine
        .exile_play_permissions
        .iter()
        .any(|p| p.object == top));
    assert!(crossed.engine.exile_play_permissions.is_empty());
}

#[test]
fn cauldron_exile_stops_before_the_link_is_written() {
    let mut state = world();
    let source = put(&mut state, P0, "Agatha's Soul Cauldron", Zone::Battlefield);
    let target = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 0)).unwrap();
    let context = stack_context(
        &mut state,
        source,
        StackItemKind::ActivatedAbility,
        Some(Target::Object(target)),
        &[],
    );
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| standard_cards_v1::execute(&StandardOpV1::ExileTargetCardWithSource, &context, s),
        moved(target, Zone::Graveyard, Zone::Exile),
    );
    assert_eq!(
        fits.objects.get(target).v4.exiled_by,
        Some(link(&state, source))
    );
    assert_eq!(crossed.objects.get(target).v4.exiled_by, None);
}

#[test]
fn swift_reconfiguration_stops_before_attachment() {
    let mut state = world();
    let source = put(&mut state, P0, "Swift Reconfiguration", Zone::Hand);
    let target = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
    begin_cast(&mut state, P0, source);
    apply_choose_target(&mut state, Target::Object(target)).unwrap();
    finalize_cast(&mut state, Vec::new()).unwrap();
    let (fits, crossed) = boundary(
        &state,
        source,
        resolve_top_of_stack,
        moved(source, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(
        fits.objects.get(source).v4.attached_to,
        Some(link(&state, target))
    );
    assert_eq!(crossed.objects.get(source).v4.attached_to, None);
    assert!(crossed.objects.get(target).attachments.is_empty());
}

fn incubator_from_sunfall(state: &mut GameState) -> ObjectId {
    put(state, P1, "Llanowar Elves", Zone::Battlefield);
    let sunfall = put(state, P0, "Sunfall", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::W.pool_index()] = 2;
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 3;
    issue_and_step_for_test(state, Action::CastSpell(sunfall)).unwrap();
    drive_to_item(state, sunfall, StackItemKind::Spell, None, &[]);
    assert_eq!(resolve_top_of_stack(state), ResolutionProgress::Complete);

    let [incubator] = state.players[P0.index()].battlefield.as_slice() else {
        panic!("Sunfall created one token");
    };
    let incubator = *incubator;
    let token = state.objects.get(incubator);
    assert_eq!(
        token.card_def,
        card_def::card_id_by_name("Incubator Token").unwrap()
    );
    assert_eq!(token.counters.plus1_plus1, 1);

    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
    issue_and_step_for_test(state, Action::ActivateAbility(incubator, 0)).unwrap();
    drive_to_item(state, incubator, StackItemKind::ActivatedAbility, None, &[]);
    assert_eq!(resolve_top_of_stack(state), ResolutionProgress::Complete);
    assert_eq!(state.objects.get(incubator).v4.face_index, 1);
    incubator
}

#[test]
fn chariot_copy_stops_at_creation_and_at_the_copied_face() {
    for (token, doubled, transformed) in [
        ("Green Cat Token", false, false),
        ("Green Cat Token", true, false),
        ("Incubator Token", false, true),
    ] {
        let mut state = world();
        let incubator = transformed.then(|| incubator_from_sunfall(&mut state));
        let greaves = put(&mut state, P0, "Lightning Greaves", Zone::Battlefield);
        let source = put(&mut state, P0, "Esika's Chariot", Zone::Hand);
        state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
        issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
        drive_to_item(&mut state, source, StackItemKind::Spell, None, &[]);
        assert_eq!(
            resolve_top_of_stack(&mut state),
            ResolutionProgress::Complete
        );
        drive_to_item(
            &mut state,
            source,
            StackItemKind::TriggeredAbility,
            None,
            &[],
        );
        assert_eq!(
            resolve_top_of_stack(&mut state),
            ResolutionProgress::Complete
        );

        let cat_def = card_def::card_id_by_name("Green Cat Token").unwrap();
        let cats: Vec<_> = state.players[0]
            .battlefield
            .iter()
            .copied()
            .filter(|id| state.objects.get(*id).card_def == cat_def)
            .collect();
        assert_eq!(cats.len(), 2);
        let def = card_def::card_id_by_name(token).unwrap();
        let original = incubator.unwrap_or(cats[0]);
        if transformed {
            put(
                &mut state,
                P0,
                "Staff of the Storyteller",
                Zone::Battlefield,
            );
        }
        if doubled {
            let elspeth = put(&mut state, P0, "Elspeth, Storm Slayer", Zone::Battlefield);
            crate::planeswalker_v1::add_loyalty_counters(&mut state, elspeth, 5);
        }

        issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 0)).unwrap();
        for cat in cats {
            let target = Target::Object(cat);
            assert!(matches!(
                advance_until_decision(&mut state),
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&target)
            ));
            step(&mut state, Action::ChooseEffectTarget(target)).unwrap();
        }
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets {
                can_finish: true,
                ..
            }
        ));
        step(&mut state, Action::FinishEffectSelection).unwrap();
        drive_to_item(
            &mut state,
            source,
            StackItemKind::ActivatedAbility,
            None,
            &[],
        );
        assert_eq!(
            resolve_top_of_stack(&mut state),
            ResolutionProgress::Complete
        );

        // Equip the crewed Chariot so it can attack on the turn it enters.
        issue_and_step_for_test(&mut state, Action::ActivateAbility(greaves, 0)).unwrap();
        drive_to_item(
            &mut state,
            greaves,
            StackItemKind::ActivatedAbility,
            Some(Target::Object(source)),
            &[],
        );
        assert_eq!(
            resolve_top_of_stack(&mut state),
            ResolutionProgress::Complete
        );
        assert!(can_attack(&state, source));
        drive_to_item(
            &mut state,
            source,
            StackItemKind::TriggeredAbility,
            Some(Target::Object(original)),
            &[source],
        );
        assert_eq!(
            state.stack.last().unwrap().targets,
            [Target::Object(original)]
        );
        let (fits, crossed) = boundary(&state, source, resolve_top_of_stack, |e| {
            if transformed {
                matches!(e, CommittedEvent::Transformed { object, face_index: 1 } if *object != original)
            } else {
                matches!(e, CommittedEvent::CreateToken { token_def, .. } if *token_def == def)
            }
        });
        assert!(fits.stack.is_empty());
        assert!(crossed.stack.is_empty());
        let copies = |s: &GameState| {
            s.players[0]
                .battlefield
                .iter()
                .filter(|&&id| id != original && s.objects.get(id).card_def == def)
                .count()
        };
        let initial = copies(&state);
        assert_eq!(copies(&fits) - initial, if doubled { 2 } else { 1 });
        assert_eq!(copies(&crossed) - initial, 1);
        if transformed {
            assert!(
                fits.eternal_v1
                    .unwrap()
                    .c3c
                    .staff_tokens
                    .last()
                    .unwrap()
                    .creature
            );
            assert!(
                !crossed
                    .eternal_v1
                    .unwrap()
                    .c3c
                    .staff_tokens
                    .last()
                    .unwrap()
                    .creature
            );
        }
    }
}

fn resolve_without_late_reads(state: &mut GameState) {
    use crate::step_bound_v1::late_reads_v1;

    late_reads_v1::take();
    let _ = resolve_top_of_stack(state);
    let reads = late_reads_v1::take();
    assert!(reads.is_empty(), "{reads:?}");
}

#[test]
fn incinerate_stops_on_damage_before_forbidding_regeneration() {
    let mut state = world();
    let target = put(&mut state, P1, "Gurmag Angler", Zone::Battlefield);
    let source = put(&mut state, P0, "Incinerate", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    drive_to_item(
        &mut state,
        source,
        StackItemKind::Spell,
        Some(Target::Object(target)),
        &[],
    );

    let (fits, crossed) = boundary(&state, source, resolve_without_late_reads, |event| {
        matches!(event, CommittedEvent::Damage {
            source: spell, target: Target::Object(id), amount: 3
        } if *spell == source && *id == target)
    });
    let forbidden = |s: &GameState| {
        s.eternal_v1.as_ref().is_some_and(|e| {
            e.p1a
                .no_regeneration
                .iter()
                .any(|(id, _)| *id == link(s, target))
        })
    };
    assert_eq!(fits.objects.get(target).damage, 3);
    assert!(forbidden(&fits));
    assert_eq!(crossed.objects.get(target).damage, 3);
    assert!(!forbidden(&crossed));
}

#[test]
fn brushhopper_exile_stops_before_scheduling_its_return() {
    let mut state = world();
    let hopper = put(&mut state, P0, "Anurid Brushhopper", Zone::Battlefield);
    let first = put(&mut state, P0, "Island", Zone::Hand);
    let second = put(&mut state, P0, "Swamp", Zone::Hand);
    put(&mut state, P0, "Forest", Zone::Hand);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(hopper, 0)).unwrap();
    issue_and_step_for_test(&mut state, Action::Discard(vec![first, second])).unwrap();
    drive_to_item(
        &mut state,
        hopper,
        StackItemKind::ActivatedAbility,
        None,
        &[],
    );
    assert_eq!(state.players[0].graveyard.len(), 2);

    let (fits, crossed) = boundary(
        &state,
        hopper,
        resolve_without_late_reads,
        moved(hopper, Zone::Battlefield, Zone::Exile),
    );
    for s in [&fits, &crossed] {
        assert_eq!(s.objects.get(hopper).zone, Zone::Exile);
    }
    let returns = &fits.eternal_v1.as_ref().unwrap().p1a.end_step_returns;
    assert_eq!(returns.len(), 1);
    assert_eq!(returns[0].card, link(&fits, hopper));
    assert!(crossed
        .eternal_v1
        .as_ref()
        .is_none_or(|e| e.p1a.end_step_returns.is_empty()));
}

#[test]
fn thief_of_existence_stops_on_exile_before_granting_the_leaves_trigger() {
    let mut state = world();
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    let thief = put(&mut state, P0, "Thief of Existence", Zone::Hand);
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(thief)).unwrap();
    drive_to_item(
        &mut state,
        thief,
        StackItemKind::TriggeredAbility,
        Some(Target::Object(ring)),
        &[],
    );
    let (fits, crossed) = boundary(
        &state,
        thief,
        resolve_without_late_reads,
        moved(ring, Zone::Battlefield, Zone::Exile),
    );
    for s in [&fits, &crossed] {
        assert_eq!(s.objects.get(ring).zone, Zone::Exile);
        assert_eq!(s.objects.get(thief).zone, Zone::Stack);
    }
    let grants = &fits.eternal_v1.as_ref().unwrap().e9b.thief_grants;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].object, thief);
    assert_eq!(
        grants[0].zone_change_count,
        state.objects.get(thief).zone_change_count + 1
    );
    assert!(crossed
        .eternal_v1
        .as_ref()
        .is_none_or(|e| e.e9b.thief_grants.is_empty()));
}

#[test]
fn consultation_stops_before_searching_or_exiling_the_remaining_reveals() {
    use crate::step_bound_v1::late_reads_v1;

    let mut state = world();
    let six = (0..6)
        .map(|_| put(&mut state, P0, "Island", Zone::Library))
        .collect::<Vec<_>>();
    let miss = put(&mut state, P0, "Swamp", Zone::Library);
    let found = put(&mut state, P0, "Lightning Bolt", Zone::Library);
    let last = put(&mut state, P0, "Mountain", Zone::Library);
    let source = put(&mut state, P0, "Demonic Consultation", Zone::Hand);
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    let context = stack_context(&mut state, source, StackItemKind::Spell, None, &[]);
    let named = state.objects.get(found).card_def;
    let op = standard(EternalOpV1::E7bV1(E7bOpV1::ConsultationV1 { named }));
    let run = |s: &mut GameState| {
        late_reads_v1::take();
        standard_cards_v1::execute(&op, &context, s);
        let reads = late_reads_v1::take();
        assert!(reads.is_empty(), "{reads:?}");
    };
    for (card, to) in [
        (six[0], Zone::Exile),
        (six[5], Zone::Exile),
        (found, Zone::Hand),
    ] {
        let (fits, crossed) = boundary(&state, source, run, moved(card, Zone::Library, to));
        assert_eq!(fits.players[0].library, [last]);
        assert_eq!(fits.players[0].hand, [found]);
        assert_eq!(fits.objects.get(miss).zone, Zone::Exile);
        assert!(six
            .iter()
            .all(|&id| fits.objects.get(id).zone == Zone::Exile));
        assert_eq!(crossed.objects.get(card).zone, to);
        assert_eq!(crossed.objects.get(miss).zone, Zone::Library);
        if card == six[0] {
            assert_eq!(crossed.objects.get(six[1]).zone, Zone::Library);
        }
        if card != found {
            assert_eq!(crossed.objects.get(found).zone, Zone::Library);
        }
    }
}

#[test]
fn creeping_chill_stops_on_exile_before_drain() {
    let mut state = world();
    let source = put(&mut state, P0, "Creeping Chill", Zone::Graveyard);
    let context = ctx(&state, source, &[]);
    let op = standard(EternalOpV1::E7bV1(E7bOpV1::ExileSourceThenDrainV1));
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| standard_cards_v1::execute(&op, &context, s),
        moved(source, Zone::Graveyard, Zone::Exile),
    );
    assert_eq!(fits.players[0].life, state.players[0].life + 3);
    assert_eq!(fits.players[1].life, state.players[1].life - 3);
    assert_eq!(crossed.objects.get(source).zone, Zone::Exile);
    assert_eq!(crossed.players[0].life, state.players[0].life);
    assert_eq!(crossed.players[1].life, state.players[1].life);
}

#[test]
fn master_of_death_stops_at_life_payment_before_returning_to_hand() {
    let mut state = world();
    let source = put(&mut state, P0, "Master of Death", Zone::Graveyard);
    let context = ctx(&state, source, &[]);
    let op = standard(EternalOpV1::E7bV1(E7bOpV1::MasterOfDeathV1));
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| standard_cards_v1::execute(&op, &context, s),
        |e| {
            matches!(
                e,
                CommittedEvent::LifeLoss {
                    player: P0,
                    amount: 1
                }
            )
        },
    );
    assert_eq!(fits.players[0].life, state.players[0].life - 1);
    assert_eq!(crossed.players[0].life, fits.players[0].life);
    assert_eq!(fits.objects.get(source).zone, Zone::Hand);
    assert_eq!(crossed.objects.get(source).zone, Zone::Graveyard);
}

#[test]
fn haunting_echoes_stops_in_either_exile_batch_before_shuffling() {
    use crate::environment_randomization_v2::PhysicalOwnerV2;

    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries_environment_v2(&[], &[island; 2], crate::rl::card_name, 17);
    state.step = Step::Main1;
    let source = put(&mut state, P0, "Haunting Echoes", Zone::Hand);
    let zones = [
        Zone::Graveyard,
        Zone::Graveyard,
        Zone::Library,
        Zone::Library,
    ];
    let cards = zones.map(|zone| put(&mut state, P1, "Mogg Fanatic", zone));
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
    issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    drive_to_item(
        &mut state,
        source,
        StackItemKind::Spell,
        Some(Target::Player(P1)),
        &[],
    );

    let ordinals = |s: &GameState| {
        let rng = s.environment_randomization_v2().unwrap();
        [PhysicalOwnerV2::P0, PhysicalOwnerV2::P1].map(|owner| rng.next_live_shuffle_ordinal(owner))
    };
    assert_eq!(ordinals(&state), [0, 0]);
    // Cross on the first and last receipt of each batch. Even the last
    // library exile must stop before the shuffle of the two remaining cards.
    for (at, card) in cards.into_iter().enumerate() {
        let (fits, crossed) = boundary(
            &state,
            source,
            resolve_without_late_reads,
            moved(card, zones[at], Zone::Exile),
        );
        assert_eq!(ordinals(&fits), [0, 1]);
        assert_eq!(ordinals(&crossed), [0, 0]);
        for (index, id) in cards.into_iter().enumerate() {
            assert_eq!(fits.objects.get(id).zone, Zone::Exile);
            let expected = if index <= at {
                Zone::Exile
            } else {
                zones[index]
            };
            assert_eq!(crossed.objects.get(id).zone, expected);
        }
    }
}

#[test]
fn processor_stops_at_token_creation_before_recording_paid_minion_size() {
    use crate::eternal_premodern_p3f_v1::{processor_payment, read_state, MINION_TOKEN};

    let mut state = world();
    let source = put(&mut state, P0, "Phyrexian Processor", Zone::Hand);
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 4;
    issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    drive_to_item(&mut state, source, StackItemKind::Spell, None, &[]);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    let life = state.players[0].life;
    issue_and_step_for_test(&mut state, Action::ChooseEffectOption(7)).unwrap();
    assert_eq!(state.players[0].life, life - 7);
    assert_eq!(processor_payment(&state, source), Some(7));

    state.players[0].mana_pool[ManaColor::C.pool_index()] = 4;
    issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 0)).unwrap();
    drive_to_item(
        &mut state,
        source,
        StackItemKind::ActivatedAbility,
        None,
        &[],
    );
    let def = card_def::card_id_by_name(MINION_TOKEN).unwrap();
    let (fits, crossed) = boundary(
        &state,
        source,
        resolve_without_late_reads,
        |event| matches!(event, CommittedEvent::CreateToken { token_def, .. } if *token_def == def),
    );
    let Some(CommittedEvent::CreateToken { object, .. }) = crossed.engine.event_history.last()
    else {
        panic!("the crossing receipt created the Minion");
    };
    assert_eq!(crossed.objects.get(*object).zone, Zone::Battlefield);
    assert!(read_state(&crossed).unwrap().minions.is_empty());
    assert_eq!(
        read_state(&fits).unwrap().minions,
        [(link(&fits, *object), 7)]
    );
}

#[test]
fn nomads_split_stops_before_prevention_on_the_remaining_damage() {
    use crate::step_bound_v1::late_reads_v1;

    let mut state = world();
    let nomads = put(&mut state, P0, "Nomads en-Kor", Zone::Battlefield);
    let recipient = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    let source = put(&mut state, P1, "Questing Beast", Zone::Battlefield);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(nomads, 0)).unwrap();
    drive_to_item(
        &mut state,
        nomads,
        StackItemKind::ActivatedAbility,
        Some(Target::Object(recipient)),
        &[],
    );
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );

    // Exercise the public replacement pass directly. The higher-level event
    // dispatcher batches splits. Questing Beast's combat damage skips the
    // prevention frontier, so the redirect commits its point recursively.
    let ProposedEvent::Damage(mut damage) =
        ProposedEvent::damage(source, Target::Object(nomads), 4)
    else {
        unreachable!()
    };
    damage.is_combat = true;
    let redirected = CommittedEvent::Damage {
        source,
        target: Target::Object(recipient),
        amount: 1,
    };
    let (fits, crossed) = boundary(
        &state,
        source,
        |s| {
            late_reads_v1::take();
            let residual = event::apply_replacements(s, ProposedEvent::Damage(damage.clone()));
            let reads = late_reads_v1::take();
            assert!(reads.is_empty(), "{reads:?}");
            if steps_since_decision_v1(s) > STEP_BOUND_V1 {
                assert_eq!(residual, None);
            } else {
                assert_eq!(
                    residual,
                    Some(ProposedEvent::Damage(event::DamageProposed {
                        amount: 3,
                        ..damage.clone()
                    }))
                );
            }
        },
        |event| event == &redirected,
    );
    for branch in [&fits, &crossed] {
        assert_eq!(branch.objects.get(recipient).damage, 1);
        assert_eq!(branch.objects.get(nomads).damage, 0);
    }
}

#[test]
fn rancid_earth_stops_at_the_land_move_before_threshold_damage() {
    for count in [6, 7] {
        let threshold = count == 7;
        let mut state = world();
        for _ in 0..count {
            put(&mut state, P0, "Island", Zone::Graveyard);
        }
        let land = put(&mut state, P1, "Island", Zone::Battlefield);
        let creature = put(&mut state, P1, "Thraben Inspector", Zone::Battlefield);
        let source = put(&mut state, P0, "Rancid Earth", Zone::Hand);
        state.players[0].mana_pool[ManaColor::B.pool_index()] = 2;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
        issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
        drive_to_item(
            &mut state,
            source,
            StackItemKind::Spell,
            Some(Target::Object(land)),
            &[],
        );

        let (fits, crossed) = boundary(
            &state,
            source,
            resolve_without_late_reads,
            moved(land, Zone::Battlefield, Zone::Graveyard),
        );
        for branch in [&fits, &crossed] {
            assert_eq!(branch.objects.get(land).zone, Zone::Graveyard);
        }
        for player in [P0, P1] {
            let before = state.players[player.index()].life;
            assert_eq!(
                fits.players[player.index()].life,
                before - i32::from(threshold)
            );
            assert_eq!(crossed.players[player.index()].life, before);
        }
        assert_eq!(fits.objects.get(creature).damage, u32::from(threshold));
        assert_eq!(crossed.objects.get(creature).damage, 0);
    }
}

#[test]
fn sagittars_volley_stops_before_scanning_the_remaining_fliers() {
    let mut state = world();
    let mine = put(&mut state, P0, "Kor Skyfisher", Zone::Battlefield);
    let target = put(&mut state, P1, "Kor Skyfisher", Zone::Battlefield);
    let other = put(&mut state, P1, "Kor Skyfisher", Zone::Battlefield);
    let ground = put(&mut state, P1, "Thraben Inspector", Zone::Battlefield);
    let source = put(&mut state, P0, "Sagittars' Volley", Zone::Hand);
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
    drive_to_item(
        &mut state,
        source,
        StackItemKind::Spell,
        Some(Target::Object(target)),
        &[],
    );

    let (fits, crossed) = boundary(
        &state,
        source,
        resolve_without_late_reads,
        moved(target, Zone::Battlefield, Zone::Graveyard),
    );
    for branch in [&fits, &crossed] {
        assert_eq!(branch.objects.get(target).zone, Zone::Graveyard);
        assert_eq!(branch.objects.get(mine).damage, 0);
        assert_eq!(branch.objects.get(ground).damage, 0);
    }
    assert_eq!(fits.objects.get(other).damage, 1);
    assert_eq!(crossed.objects.get(other).damage, 0);
}

#[test]
fn room_entry_stops_before_unlocking_either_cast_half() {
    for (mode, door) in [(CastMode::Normal, 0), (CastMode::Alternative, 1)] {
        let mut state = world();
        let room = put(&mut state, P0, "Unholy Annex // Ritual Chamber", Zone::Hand);
        // Keep both halves affordable so the cast mode is a real choice.
        state.players[0].mana_pool[ManaColor::B.pool_index()] = 2;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
        issue_and_step_for_test(&mut state, Action::CastSpell(room)).unwrap();
        issue_and_step_for_test(&mut state, Action::ChooseCastMode(mode)).unwrap();
        drive_to_item(&mut state, room, StackItemKind::Spell, None, &[]);

        let (fits, crossed) = boundary(
            &state,
            room,
            resolve_without_late_reads,
            moved(room, Zone::Stack, Zone::Battlefield),
        );
        for (branch, expected) in [(&fits, Some(door)), (&crossed, None)] {
            let live = branch.objects.get(room);
            assert_eq!(live.zone, Zone::Battlefield);
            for half in 0..=1 {
                assert_eq!(
                    standard_cards_v1::door_unlocked(branch, room, half),
                    expected == Some(half)
                );
            }
            let unlocks = branch
                .engine
                .event_log
                .iter()
                .filter_map(|event| match event {
                    CommittedEvent::RoomDoorUnlockedV1 {
                        object,
                        zone_change_count,
                        door,
                    } => Some((*object, *zone_change_count, *door)),
                    _ => None,
                });
            assert!(unlocks.eq(expected.map(|half| (room, live.zone_change_count, half))));
        }
    }
}
