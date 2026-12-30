use crate::{
    card_def::{self, CardCapability, CardType, Keywords, Subtype, TargetSpec, CARD_DEFS},
    engine::{self, Action, Decision},
    event::{self, CommittedEvent, ProposedEvent},
    ids::{ObjectId, PlayerId},
    mana::{ManaColor, Pip},
    policy_observation_v6::tests::put,
    state::{GameState, Target, Zone},
};
mod intersection;
fn ready(actor: PlayerId) -> GameState {
    let mut s = crate::extra_turn_v1::tests::ready(actor);
    crate::combat_damage_v1::enable_foundations_combat_v1(&mut s).unwrap();
    for _ in 0..10 {
        put(&mut s, actor, "Mountain", Zone::Battlefield);
    }
    s
}
fn next(s: &mut GameState) -> Decision {
    let d = engine::advance_until_decision(s);
    assert!(s.engine.halted.is_none(), "{d:?}");
    d
}
fn quiet(s: &mut GameState, d: Decision) {
    let a = match d {
        Decision::CastSpellOrPass { .. } => Action::Pass,
        Decision::OrderTriggers { pending, .. } => {
            Action::OrderTriggers((0..pending.len()).collect())
        }
        other => panic!("unexpected real resolution choice: {other:?}"),
    };
    engine::issue_and_step_for_test(s, a).unwrap();
}
fn settle(s: &mut GameState) {
    for _ in 0..80 {
        let d = next(s);
        if s.stack.is_empty()
            && s.engine.pending_cast.is_none()
            && s.engine.pending_effect.is_none()
            && s.engine.pending_triggers.is_empty()
        {
            assert!(matches!(d, Decision::CastSpellOrPass { .. }));
            return;
        }
        quiet(s, d);
    }
    panic!("actual resolution did not settle");
}
fn restore(s: &GameState) -> GameState {
    let copy: GameState = serde_json::from_slice(&serde_json::to_vec(s).unwrap()).unwrap();
    assert_eq!(s.state_hash(), copy.state_hash());
    copy
}
fn goblins(s: &GameState, actor: PlayerId) -> Vec<ObjectId> {
    s.players[actor.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|id| CARD_DEFS[usize::from(s.objects.get(*id).card_def)].name == "Goblin Token")
        .collect()
}
fn damage(s: &GameState, source: ObjectId, target: ObjectId) -> i32 {
    s.engine
        .event_history
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::Damage {
                source: from,
                target: Target::Object(to),
                amount,
            } if *from == source && *to == target => Some(*amount),
            _ => None,
        })
        .sum()
}
fn tapped(s: &GameState, actor: PlayerId) -> usize {
    s.players[actor.index()]
        .battlefield
        .iter()
        .filter(|id| s.objects.get(**id).tapped)
        .count()
}
fn announce(s: &mut GameState, actor: PlayerId, target: ObjectId, x: u16) -> ObjectId {
    let spell = put(s, actor, "Goblin Negotiation", Zone::Hand);
    announce_source(s, actor, spell, target, x);
    spell
}
fn announce_source(s: &mut GameState, actor: PlayerId, spell: ObjectId, target: ObjectId, x: u16) {
    assert!(
        matches!(next(s), Decision::CastSpellOrPass { player, castable_spells, .. }
        if player == actor && castable_spells.contains(&spell))
    );
    let before = tapped(s, actor);
    engine::issue_and_step_for_test(s, Action::CastSpell(spell)).unwrap();
    assert!(
        matches!(next(s), Decision::ChooseTargets { legal_targets, .. }
        if legal_targets.contains(&Target::Object(target))
            && !legal_targets.contains(&Target::Player(actor.opponent())))
    );
    engine::issue_and_step_for_test(s, Action::ChooseTarget(Target::Object(target))).unwrap();
    assert!(
        matches!(next(s), Decision::ChooseEffectOption { option_count, .. } if option_count > x)
    );
    engine::issue_and_step_for_test(s, Action::ChooseEffectOption(x)).unwrap();
    assert!(matches!(next(s), Decision::CastSpellOrPass { player, .. } if player == actor));
    assert!(s.engine.pending_cast.is_none());
    assert_eq!(s.objects.get(spell).zone, Zone::Stack);
    assert_eq!(tapped(s, actor) - before, usize::from(x) + 2);
    assert_eq!(s.stack.last().unwrap().v4.x_value, x);
}
#[test]
fn exact_partial_printing_reuses_existing_goblin_dependency() {
    let id = card_def::card_id_by_name("Goblin Negotiation").unwrap();
    assert_eq!(id, 456);
    let d = &CARD_DEFS[usize::from(id)];
    assert_eq!(d.capability, CardCapability::Full);
    assert_eq!(d.types, [CardType::Sorcery]);
    assert_eq!(d.colors, [ManaColor::R]);
    assert_eq!((d.mana_value, d.cost.generic, d.cost.x_count), (2, 0, 1));
    assert_eq!(d.cost.pips, [Pip::Colored(ManaColor::R); 2]);
    assert_eq!(d.target_spec, TargetSpec::Creature);
    card_def::preflight_fully_supported_deck(&[id]).unwrap();
    let token = &CARD_DEFS[usize::from(card_def::card_id_by_name("Goblin Token").unwrap())];
    assert!(token.is_token && token.has_full_support());
    assert_eq!(token.subtypes, [Subtype::Goblin]);
    assert_eq!(token.colors, [ManaColor::R]);
    assert_eq!((token.power, token.toughness), (Some(1), Some(1)));
    assert_eq!(token.keywords, Keywords::default());
}
#[test]
fn paid_x_zero_under_lethal_exact_lethal_and_excess_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for (x, expected) in [(0, 0), (1, 0), (2, 0), (5, 3)] {
            let mut s = ready(actor);
            let target = put(
                &mut s,
                actor.opponent(),
                "Axgard Cavalry",
                Zone::Battlefield,
            );
            let spell = announce(&mut s, actor, target, x);
            settle(&mut s);
            assert_eq!(damage(&s, spell, target), i32::from(x));
            assert_eq!(goblins(&s, actor).len(), expected);
            assert!(goblins(&s, actor.opponent()).is_empty());
            assert_eq!(
                s.objects.get(target).zone,
                if x < 2 {
                    Zone::Battlefield
                } else {
                    Zone::Graveyard
                }
            );
            assert_eq!(s.objects.get(spell).zone, Zone::Graveyard);
            for goblin in goblins(&s, actor) {
                assert_eq!(s.objects.get(goblin).owner, actor);
                assert_eq!(s.objects.get(goblin).controller, actor);
                assert!(s.objects.get(goblin).summoning_sick);
            }
        }
    }
}
#[test]
fn genuine_damage_already_marked_reduces_lethal_threshold() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        let first = put(&mut s, actor, "End the Festivities", Zone::Hand);
        next(&mut s);
        engine::issue_and_step_for_test(&mut s, Action::CastSpell(first)).unwrap();
        settle(&mut s);
        assert_eq!(s.objects.get(target).damage, 1);
        let spell = announce(&mut s, actor, target, 4);
        settle(&mut s);
        assert_eq!(damage(&s, spell, target), 4);
        assert_eq!(goblins(&s, actor).len(), 3);
    }
}
#[test]
fn paid_cast_target_illegal_or_new_incarnation_fizzles_all_instructions() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for reenter in [false, true] {
            let mut s = ready(actor);
            let target = put(
                &mut s,
                actor.opponent(),
                "Axgard Cavalry",
                Zone::Battlefield,
            );
            let spell = announce(&mut s, actor, target, 5);
            let old = s.objects.get(target).zone_change_count;
            // Primitive intervening zone changes exercise genuine cast target contracts.
            event::propose_and_commit(&mut s, ProposedEvent::zone_change(target, Zone::Hand));
            if reenter {
                event::propose_and_commit(
                    &mut s,
                    ProposedEvent::zone_change(target, Zone::Battlefield),
                );
            }
            assert!(s.objects.get(target).zone_change_count > old);
            settle(&mut s);
            assert_eq!(damage(&s, spell, target), 0);
            assert!(goblins(&s, actor).is_empty());
            assert_eq!(s.objects.get(target).damage, 0);
        }
    }
}
#[test]
fn season_doubles_actual_excess_batch_for_its_controller_only() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for own_season in [false, true] {
            let mut s = ready(actor);
            let holder = if own_season { actor } else { actor.opponent() };
            put(&mut s, holder, "Doubling Season", Zone::Battlefield);
            let target = put(&mut s, actor, "Axgard Cavalry", Zone::Battlefield);
            let spell = announce(&mut s, actor, target, 5);
            settle(&mut s);
            assert_eq!(damage(&s, spell, target), 5);
            assert_eq!(goblins(&s, actor).len(), if own_season { 6 } else { 3 });
            assert!(goblins(&s, actor.opponent()).is_empty());
        }
    }
}
#[test]
fn damage_doubling_changes_excess_but_never_the_chosen_x() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        put(&mut s, actor, "Twinflame Tyrant", Zone::Battlefield);
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        let spell = announce(&mut s, actor, target, 3);
        settle(&mut s);
        assert_eq!(damage(&s, spell, target), 6);
        assert_eq!(goblins(&s, actor).len(), 4);
    }
}
#[test]
fn real_crystal_prevention_means_no_damage_and_no_excess_tokens() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        put(
            &mut s,
            actor.opponent(),
            "Crystal Barricade",
            Zone::Battlefield,
        );
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        let spell = announce(&mut s, actor, target, 5);
        settle(&mut s);
        assert_eq!(damage(&s, spell, target), 0);
        assert_eq!(s.objects.get(target).zone, Zone::Battlefield);
        assert!(goblins(&s, actor).is_empty());
    }
}
#[test]
fn insufficient_red_and_unpayable_x_refuse_without_mutation() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = crate::extra_turn_v1::tests::ready(actor);
        put(&mut s, actor, "Mountain", Zone::Battlefield);
        for _ in 0..8 {
            put(&mut s, actor, "Island", Zone::Battlefield);
        }
        put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        let spell = put(&mut s, actor, "Goblin Negotiation", Zone::Hand);
        assert!(
            matches!(next(&mut s), Decision::CastSpellOrPass { castable_spells, .. } if !castable_spells.contains(&spell))
        );
        let before = s.state_hash();
        assert!(engine::issue_and_step_for_test(&mut s, Action::CastSpell(spell)).is_err());
        assert_eq!(s.state_hash(), before);
        put(&mut s, actor, "Mountain", Zone::Battlefield);
        engine::issue_and_step_for_test(&mut s, Action::CastSpell(spell)).unwrap();
        let Decision::ChooseTargets { legal_targets, .. } = next(&mut s) else {
            panic!("creature target");
        };
        engine::issue_and_step_for_test(&mut s, Action::ChooseTarget(legal_targets[0])).unwrap();
        assert!(matches!(
            next(&mut s),
            Decision::ChooseEffectOption {
                option_count: 9,
                ..
            }
        ));
        let before = s.state_hash();
        assert!(engine::issue_and_step_for_test(&mut s, Action::ChooseEffectOption(9)).is_err());
        assert_eq!(s.state_hash(), before);
    }
}
#[test]
fn native_pending_x_and_finalized_stack_round_trip_and_resolve_identically() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        let spell = put(&mut s, actor, "Goblin Negotiation", Zone::Hand);
        next(&mut s);
        engine::issue_and_step_for_test(&mut s, Action::CastSpell(spell)).unwrap();
        assert!(matches!(next(&mut s), Decision::ChooseTargets { .. }));
        engine::issue_and_step_for_test(&mut s, Action::ChooseTarget(Target::Object(target)))
            .unwrap();
        assert!(matches!(next(&mut s), Decision::ChooseEffectOption { .. }));
        let mut pending = restore(&s);
        for branch in [&mut s, &mut pending] {
            engine::issue_and_step_for_test(branch, Action::ChooseEffectOption(5)).unwrap();
            next(branch);
            assert_eq!(tapped(branch, actor), 7);
        }
        assert_eq!(s.state_hash(), pending.state_hash());
        let mut stacked = restore(&s);
        for branch in [&mut s, &mut pending, &mut stacked] {
            settle(branch);
        }
        assert_eq!(s.state_hash(), pending.state_hash());
        assert_eq!(s.state_hash(), stacked.state_hash());
        assert_eq!(goblins(&s, actor).len(), 3);
    }
}

#[test]
fn paid_toughness_increase_changes_excess_at_resolution() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        put(&mut s, actor, "Forest", Zone::Battlefield);
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        let growth = put(&mut s, actor, "Giant Growth", Zone::Hand);
        next(&mut s);
        engine::issue_and_step_for_test(&mut s, Action::CastSpell(growth)).unwrap();
        assert!(matches!(next(&mut s), Decision::ChooseTargets { .. }));
        engine::issue_and_step_for_test(&mut s, Action::ChooseTarget(Target::Object(target)))
            .unwrap();
        settle(&mut s);
        assert_eq!(tapped(&s, actor), 1);
        assert_eq!(engine::effective_toughness(&s, target), 5);
        let spell = announce(&mut s, actor, target, 6);
        settle(&mut s);
        assert_eq!(damage(&s, spell, target), 6);
        assert_eq!(goblins(&s, actor).len(), 1);
    }
}

#[test]
fn paid_stack_season_count_overflow_refuses_before_damage_or_removal_both_seats_restore() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        // Primitive board setup uses 64 actual registered Season permanents.
        // This triggers the existing usize count overflow without allocating tokens.
        for _ in 0..64 {
            put(&mut s, actor, "Doubling Season", Zone::Battlefield);
        }
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        let spell = announce(&mut s, actor, target, 3);
        assert_eq!(tapped(&s, actor), 5);
        engine::issue_and_step_for_test(&mut s, Action::Pass).unwrap();
        assert!(
            matches!(next(&mut s), Decision::CastSpellOrPass { player, .. } if player == actor.opponent())
        );
        engine::issue_and_step_for_test(&mut s, Action::Pass).unwrap();
        assert_eq!(s.engine.priority_passes, [true, true]);
        let mut restored = restore(&s);
        let before = serde_json::to_value(&s).unwrap();
        let hash = s.state_hash();
        for branch in [&mut s, &mut restored] {
            assert!(
                matches!(engine::advance_until_decision(branch), Decision::Halted { source, .. } if source == spell)
            );
            assert_eq!(branch.objects.get(target).damage, 0);
            assert_eq!(damage(branch, spell, target), 0);
            assert_eq!(branch.objects.get(spell).zone, Zone::Stack);
            assert_eq!(branch.stack.len(), 1);
            assert_eq!(branch.stack[0].source, spell);
            assert!(goblins(branch, actor).is_empty());
            // Only the diagnostic halt may differ. Compare the complete world,
            // including stack, paid mana, replacements and every event journal.
            let mut unchanged = branch.clone();
            unchanged.engine.halted = None;
            assert_eq!(serde_json::to_value(&unchanged).unwrap(), before);
            assert_eq!(unchanged.state_hash(), hash);
        }
        assert_eq!(s.state_hash(), restored.state_hash());
    }
}

fn shield_primitive(s: &mut GameState, source: ObjectId, target: ObjectId, remaining: i32) {
    // No current FDN card grants this numeric shield. This is the existing
    // replacement primitive around a genuine paid Goblin Negotiation cast.
    let id = s.engine.next_replacement_id;
    s.engine.next_replacement_id += 1;
    s.engine.active_replacements.push(event::ActiveReplacement {
        id,
        source,
        kind: event::ReplacementEffectKind::PreventNextDamage {
            target: Target::Object(target),
            remaining,
        },
    });
}
fn wait_ordering(s: &mut GameState, affected: PlayerId) {
    for _ in 0..12 {
        let d = next(s);
        if let Decision::ChooseEffectOption { player, .. } = d {
            assert!(crate::effect::crystal_prevention_v1::is_choice(s));
            assert_eq!(player, affected);
            return;
        }
        quiet(s, d);
    }
    panic!("actual affected-player ordering did not appear");
}
fn choice_slot(s: &GameState, kind: &str) -> u16 {
    use crate::effect::{
        crystal_prevention_v1::PreventionV1, EffectOptionChoicePurpose, PendingEffectChoice,
    };
    let Some(PendingEffectChoice::ChooseOption {
        purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
        ..
    }) = s
        .engine
        .pending_effect
        .as_ref()
        .and_then(|p| p.choice.as_ref())
    else {
        panic!("actual replacement menu");
    };
    choice
        .options
        .iter()
        .position(|option| {
            matches!(
                (kind, option),
                ("double", PreventionV1::Multiplier(_))
                    | ("numeric", PreventionV1::Replacement(_))
                    | ("crystal", PreventionV1::Barricade(_))
            )
        })
        .unwrap() as u16
}
fn ordered_finish_with_restores(s: &mut GameState, first: &str) {
    let mut first = Some(first);
    loop {
        let mut restored = restore(s);
        let slot = first.take().map_or(0, |kind| choice_slot(s, kind));
        for branch in [&mut *s, &mut restored] {
            let facts = super::public_ordering_stage(branch).unwrap().unwrap();
            assert_eq!(facts.original_x, 3);
            assert_eq!(facts.lethal_damage, 2);
            engine::issue_and_step_for_test(branch, Action::ChooseEffectOption(slot)).unwrap();
        }
        assert_eq!(s.state_hash(), restored.state_hash());
        if s.engine.pending_effect.as_ref().unwrap().choice.is_none() {
            // The final answer has committed its actual damage, while the
            // retained frame has not created any tokens or moved the spell.
            let mut before_completion = restore(s);
            assert!(goblins(s, s.active_player).is_empty());
            for branch in [&mut *s, &mut restored, &mut before_completion] {
                settle(branch);
            }
            assert_eq!(s.state_hash(), restored.state_hash());
            assert_eq!(s.state_hash(), before_completion.state_hash());
            return;
        }
        assert!(matches!(next(s), Decision::ChooseEffectOption { .. }));
    }
}
#[test]
fn actual_numeric_prevention_and_doubling_orders_have_different_excess_both_seats_restore_every_choice(
) {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for (first, dealt, tokens) in [("double", 5, 6), ("numeric", 4, 4)] {
            let mut s = ready(actor);
            let tyrant = put(&mut s, actor, "Twinflame Tyrant", Zone::Battlefield);
            put(&mut s, actor, "Doubling Season", Zone::Battlefield);
            let target = put(
                &mut s,
                actor.opponent(),
                "Axgard Cavalry",
                Zone::Battlefield,
            );
            shield_primitive(&mut s, tyrant, target, 1);
            let spell = announce(&mut s, actor, target, 3);
            wait_ordering(&mut s, actor.opponent());
            let frozen_cast = s
                .engine
                .event_history
                .iter()
                .find_map(|event| match event {
                    CommittedEvent::ThousandYearStormV1 {
                        journal:
                            crate::effect::thousand_year_storm_v1::JournalV1::Cast {
                                spell: row, ..
                            },
                    } if row.source == spell => Some(row.as_ref().clone()),
                    _ => None,
                })
                .unwrap();
            assert!(frozen_cast.v4.crystal_prevention_started_v1.is_empty());
            engine::validate_copy_snapshot(&s, &frozen_cast).unwrap();
            let start = s
                .stack
                .iter()
                .find(|row| row.source == spell)
                .unwrap()
                .v4
                .crystal_prevention_started_v1
                .0
                .unwrap();
            for forged in 0..4 {
                let mut bad = restore(&s);
                if forged < 2 {
                    let row = bad
                        .stack
                        .iter_mut()
                        .find(|row| row.source == spell)
                        .unwrap();
                    if forged == 0 {
                        row.v4.crystal_prevention_started_v1.0 = Some(start + 1);
                    } else {
                        row.v4.x_value += 1;
                    }
                } else {
                    let CommittedEvent::CrystalPreventionBoundaryV1 { boundary } =
                        &mut bad.engine.event_history[start as usize]
                    else {
                        panic!("native initial Crystal boundary")
                    };
                    if forged == 2 {
                        boundary.root = crate::effect::EffectOp::Sequence(Vec::new());
                    } else {
                        boundary.pending = None;
                    }
                }
                let before = bad.clone();
                assert!(engine::validate_copy_snapshot(&bad, &frozen_cast).is_err());
                assert_eq!(bad, before);
            }
            ordered_finish_with_restores(&mut s, first);
            assert_eq!(damage(&s, spell, target), dealt);
            assert_eq!(goblins(&s, actor).len(), tokens);
            let completed = super::public_completed(&s).unwrap();
            assert_eq!(completed.len(), 1);
            assert_eq!(completed[0].actual_damage, dealt);
            assert_eq!(completed[0].excess, (dealt - 2) as u32);
            assert_eq!(completed[0].tokens_created, tokens as u64);
            assert_eq!(s.objects.get(spell).zone, Zone::Graveyard);
        }
    }
}
#[test]
fn actual_crystal_prevention_selected_first_completes_once_without_damage_or_tokens() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        let tyrant = put(&mut s, actor, "Twinflame Tyrant", Zone::Battlefield);
        put(
            &mut s,
            actor.opponent(),
            "Crystal Barricade",
            Zone::Battlefield,
        );
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        shield_primitive(&mut s, tyrant, target, 1);
        let spell = announce(&mut s, actor, target, 3);
        wait_ordering(&mut s, actor.opponent());
        ordered_finish_with_restores(&mut s, "crystal");
        assert_eq!(damage(&s, spell, target), 0);
        assert!(goblins(&s, actor).is_empty());
        assert_eq!(s.objects.get(target).zone, Zone::Battlefield);
        assert_eq!(super::public_completed(&s).unwrap()[0].tokens_created, 0);
    }
}
#[test]
fn genuine_foreign_owned_exile_permission_cast_keeps_captured_controller_for_excess_tokens() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        let tyrant = put(&mut s, actor, "Twinflame Tyrant", Zone::Battlefield);
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        let spell = put(&mut s, actor.opponent(), "Goblin Negotiation", Zone::Hand);
        event::propose_and_commit(&mut s, ProposedEvent::zone_change(spell, Zone::Exile));
        // Existing play-permission primitive, followed by the genuine paid cast.
        s.engine
            .exile_play_permissions
            .push(engine::PlayPermission {
                without_mana_cost: Default::default(),
                any_mana_type: Default::default(),
                object: spell,
                holder: actor,
                zone_change_generation: s.objects.get(spell).zone_change_count,
                play_or_cast: engine::PlayOrCast::Cast,
                expiry: engine::PlayPermissionExpiry::EndOfTurn,
            });
        shield_primitive(&mut s, tyrant, target, 1);
        announce_source(&mut s, actor, spell, target, 3);
        wait_ordering(&mut s, actor.opponent());
        ordered_finish_with_restores(&mut s, "numeric");
        assert_eq!(damage(&s, spell, target), 4);
        assert_eq!(goblins(&s, actor).len(), 2);
        assert!(goblins(&s, actor.opponent()).is_empty());
        assert_eq!(s.objects.get(spell).owner, actor.opponent());
        assert!(s.players[actor.opponent().index()]
            .graveyard
            .contains(&spell));
    }
}
#[test]
fn native_pending_ordering_refuses_stale_source_target_reentry_and_changed_actor() {
    use crate::effect::{EffectOptionChoicePurpose, PendingEffectChoice};
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        let tyrant = put(&mut s, actor, "Twinflame Tyrant", Zone::Battlefield);
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        shield_primitive(&mut s, tyrant, target, 1);
        let spell = announce(&mut s, actor, target, 3);
        wait_ordering(&mut s, actor.opponent());
        for changed in 0..3 {
            let mut stale = restore(&s);
            if changed < 2 {
                let object = if changed == 0 { spell } else { target };
                // Raw zone-commit primitive invalidates a saved continuation;
                // this is an incarnation guard test, not priority during resolution.
                event::commit(&mut stale, ProposedEvent::zone_change(object, Zone::Exile));
                event::commit(
                    &mut stale,
                    ProposedEvent::zone_change(
                        object,
                        if changed == 0 {
                            Zone::Hand
                        } else {
                            Zone::Battlefield
                        },
                    ),
                );
            } else {
                let Some(PendingEffectChoice::ChooseOption {
                    player,
                    purpose: EffectOptionChoicePurpose::CrystalPreventionV1 { choice },
                    ..
                }) = stale
                    .engine
                    .pending_effect
                    .as_mut()
                    .unwrap()
                    .choice
                    .as_mut()
                else {
                    unreachable!()
                };
                *player = actor;
                choice.chooser = actor;
            }
            let before = serde_json::to_vec(&stale).unwrap();
            assert!(
                engine::issue_and_step_for_test(&mut stale, Action::ChooseEffectOption(0)).is_err()
            );
            assert_eq!(serde_json::to_vec(&stale).unwrap(), before);
            assert!(goblins(&stale, actor).is_empty());
            assert_eq!(damage(&stale, spell, target), 0);
        }
    }
}

#[test]
fn paid_flash_control_response_preserves_creature_target_and_excess_both_seats_restore() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut s = ready(actor);
        // Existing registered permission makes the genuine control sorcery a
        // legal response to Goblin Negotiation. Both spells pay their full cost.
        put(&mut s, actor, "High Fae Trickster", Zone::Battlefield);
        let response = put(&mut s, actor, "Involuntary Employment", Zone::Hand);
        let target = put(
            &mut s,
            actor.opponent(),
            "Axgard Cavalry",
            Zone::Battlefield,
        );
        let incarnation = s.objects.get(target).zone_change_count;
        let spell = announce(&mut s, actor, target, 3);
        let announced_target = s.stack.last().unwrap().v4.target_contracts[0];
        assert!(
            matches!(next(&mut s), Decision::CastSpellOrPass { player, castable_spells, .. }
            if player == actor && castable_spells.contains(&response))
        );
        engine::issue_and_step_for_test(&mut s, Action::CastSpell(response)).unwrap();
        assert!(
            matches!(next(&mut s), Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(target)))
        );
        engine::issue_and_step_for_test(&mut s, Action::ChooseTarget(Target::Object(target)))
            .unwrap();
        assert!(
            matches!(next(&mut s), Decision::CastSpellOrPass { player, .. } if player == actor)
        );
        assert_eq!(tapped(&s, actor), 9); // X3+RR, then3R.
        assert_eq!(s.stack.len(), 2);
        let mut response_restore = restore(&s);
        for branch in [&mut s, &mut response_restore] {
            let mut completed = false;
            for _ in 0..16 {
                let decision = next(branch);
                if branch.objects.get(response).zone == Zone::Graveyard
                    && branch.stack.len() == 1
                    && branch.engine.pending_effect.is_none()
                {
                    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
                    completed = true;
                    break;
                }
                quiet(branch, decision);
            }
            assert!(completed);
            assert_eq!(branch.stack[0].source, spell);
            assert_eq!(branch.objects.get(target).controller, actor);
            assert_eq!(branch.objects.get(target).owner, actor.opponent());
            assert_eq!(branch.objects.get(target).zone_change_count, incarnation);
            assert!(engine::target_contract_matches_live(
                branch,
                Target::Object(target),
                announced_target
            ));
        }
        assert_eq!(s.state_hash(), response_restore.state_hash());
        let mut after_control_restore = restore(&s);
        for branch in [&mut s, &mut response_restore, &mut after_control_restore] {
            settle(branch);
            assert_eq!(damage(branch, spell, target), 3);
            assert_eq!(goblins(branch, actor).len(), 1);
            assert!(goblins(branch, actor.opponent()).is_empty());
            let completed = super::public_completed(branch).unwrap();
            assert_eq!(completed.len(), 1);
            assert_eq!(completed[0].actual_damage, 3);
            assert_eq!(completed[0].excess, 1);
            assert_eq!(completed[0].tokens_created, 1);
            assert_eq!(branch.objects.get(spell).zone, Zone::Graveyard);
            assert_eq!(branch.objects.get(target).zone, Zone::Graveyard);
        }
        assert_eq!(s.state_hash(), response_restore.state_hash());
        assert_eq!(s.state_hash(), after_control_restore.state_hash());
    }
}

#[test]
fn paid_native_wide_x_preserves_legacy254_pool_headroom_auto300_copy_counter_and_restore_both_seats(
) {
    use crate::next_five_public_v59::tests::{wide_x_scene_v59, WideXSceneV59 as Scene};
    for actor in [PlayerId::P0, PlayerId::P1] {
        for scene in [
            Scene::Low1,
            Scene::Legacy254,
            Scene::Automatic300,
            Scene::FloatingRed255,
            Scene::MixedFloating,
        ] {
            let (mut s, spell, target, x) = wide_x_scene_v59(actor, scene);
            let initially_tapped = tapped(&s, actor);
            let initial_mana: usize = s.players[actor.index()]
                .mana_pool
                .iter()
                .map(|&n| usize::from(n))
                .sum();
            let history = s.engine.event_history.len();
            engine::issue_and_step_for_test(&mut s, Action::CastSpell(spell)).unwrap();
            assert!(matches!(next(&mut s), Decision::ChooseTargets { .. }));
            engine::issue_and_step_for_test(&mut s, Action::ChooseTarget(Target::Object(target)))
                .unwrap();
            assert!(
                matches!(next(&mut s), Decision::ChooseEffectOption { option_count, .. } if option_count > x)
            );
            let saved = restore(&s);
            engine::issue_and_step_for_test(&mut s, Action::ChooseEffectOption(x)).unwrap();
            let pending = s.engine.pending_cast.as_ref().unwrap();
            assert_eq!(pending.selected_x_v59(), Some(x));
            if x > 255 {
                assert_eq!(pending.x_value, None);
                assert_eq!(pending.wide_x_value_v59, Some(x));
                for (low, wide) in [(Some(0), Some(256)), (None, Some(255))] {
                    let mut forged = restore(&s);
                    let p = forged.engine.pending_cast.as_mut().unwrap();
                    p.x_value = low;
                    p.wide_x_value_v59 = wide;
                    let before = forged.clone();
                    assert!(engine::validate_pending_cast(
                        &forged,
                        forged.engine.pending_cast.as_ref().unwrap()
                    )
                    .is_err());
                    assert_eq!(forged, before);
                }
            } else {
                assert_eq!(pending.x_value, Some(u8::try_from(x).unwrap()));
                assert_eq!(pending.wide_x_value_v59, None);
                assert!(!serde_json::to_string(pending)
                    .unwrap()
                    .contains("wide_x_value_v59"));
            }
            let selected = restore(&s);
            assert_eq!(selected, s);
            assert!(
                matches!(next(&mut s), Decision::CastSpellOrPass { player, .. } if player == actor)
            );
            assert_eq!(s.players[actor.index()].mana_pool, [0; 6]);
            assert_eq!(
                tapped(&s, actor) - initially_tapped + initial_mana,
                usize::from(x) + 2
            );
            let row = s.stack.iter().find(|r| r.source == spell).unwrap().clone();
            assert_eq!(row.v4.x_value, x);
            assert_eq!(row.targets, [Target::Object(target)]);
            engine::validated_stack_item_target_spec(&row, &s).unwrap();
            let taps = s.engine.event_history[history..]
                .iter()
                .filter(|e| matches!(e, CommittedEvent::Tap { .. }))
                .count();
            let adds = s.engine.event_history[history..]
                .iter()
                .filter(|e| matches!(e, CommittedEvent::ManaAdded { .. }))
                .count();
            assert_eq!(taps, usize::from(x) + 2 - initial_mana);
            assert_eq!(adds, taps);
            let paid = restore(&s);
            let mut replay = saved;
            engine::issue_and_step_for_test(&mut replay, Action::ChooseEffectOption(x)).unwrap();
            next(&mut replay);
            assert_eq!(replay, paid);
            assert_eq!(replay.state_hash(), paid.state_hash());
            // Labelled native copy/counter primitives on the actual genuinely
            // paid source row. These do not claim another paid copy printing.
            engine::materialize_copy_snapshot(
                &mut replay,
                &row,
                actor.opponent(),
                row.targets.clone(),
                row.v4.target_contracts.clone(),
            )
            .unwrap();
            let copy = replay.stack.last().unwrap().clone();
            assert!(copy.is_copy);
            assert_eq!(copy.controller, actor.opponent());
            assert_eq!(copy.v4.x_value, x);
            engine::counter_stack_item_by_id(&mut replay, copy.v4.stack_item_id)
                .unwrap()
                .unwrap();
            assert!(replay
                .stack
                .iter()
                .any(|r| r.v4.stack_item_id == row.v4.stack_item_id));
            settle(&mut replay);
            assert_eq!(damage(&replay, spell, target), i32::from(x));
            assert_eq!(replay.objects.get(target).zone, Zone::Battlefield);
            assert_eq!(replay.objects.get(target).damage, u32::from(x));
            assert!(goblins(&replay, actor).is_empty());
        }
    }
}
