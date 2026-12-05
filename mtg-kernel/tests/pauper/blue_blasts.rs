//! Integration coverage for the symmetric Blue Elemental Blast / Hydroblast
//! implementation and the already-supported red blast pair.
//!
//! The bounded rules oracle is XMage commit
//! `0723fc0c2be922af47b0ef0539f28114cc23b998`: `BlueElementalBlast.java`
//! blob `55d1601c2021bd5238b6e739a0d952560dbbfd4f`, `Hydroblast.java` blob
//! `c256286f9bed6f201dd0af4bf6dc5b6aee3dd7af`, `Pyroblast.java` blob
//! `538356cc4a861dcace3f1959521cfe0fd29fa07f`, and
//! `RedElementalBlast.java` blob `0f0c804fe49c919e18e8950cc4bd3437fc1177b0`.
//! The shared `CounterTargetEffect`, `DestroyTargetEffect`, and
//! `ColorPredicate` blobs are respectively
//! `7f49db9876aa44ce8396a6693b2fc6e1f3e2977f`,
//! `5271b8fcb5f51cf28444fa8b93a2a664fb1ce287`, and
//! `6ec89935618501a6ec24d877309d0f0d36b05eb4`.
//!
//! Blue Elemental Blast filters for red while targets are chosen;
//! Hydroblast can target any spell/permanent and checks red only when it
//! resolves. XMage's color predicate reads dynamic `getColor(game)` and its
//! destroy effect honors indestructible/regeneration. This kernel slice is
//! deliberately bounded to the frozen pool's static card-definition colors:
//! no executable effect can change color, indestructible is enforced by the
//! shared destroy primitive, and no valid red target has regeneration.

use mtg_kernel::card_def::{card_id_by_name, TargetSpec, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::{self, CommittedEvent, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId, StackItemId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::rl::{legal_action_candidates_v1, ActionSemanticV1, TargetRefV1};
use mtg_kernel::state::{
    CastMethodV4, Counters, FinalizedCastBindingV1, GameObject, GameState, SpellCastOriginV4,
    SpellCastRouteV4, SpellCopyOriginV4, StackItem, StackItemKind, StackSourceContractV4,
    StackStateV4, Step, Target, Zone, DIAGNOSTIC_STATE_HASH_ALGORITHM,
};
use mtg_kernel::surface_v2::SurfaceDecision;

fn card_id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name} in CARD_DEFS"))
}

fn card_name(card_def: u16) -> String {
    CARD_DEFS[card_def as usize].name.to_string()
}

fn ready_game() -> GameState {
    let p0_library = [card_id("Island")];
    let p1_library = [card_id("Snow-Covered Forest")];
    let mut state =
        GameState::new_from_libraries(&p0_library, &p1_library, card_name, 0x424C_4153_5453);
    state.step = Step::Main1;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    put_object(&mut state, PlayerId::P0, "Island", Zone::Battlefield);
    state
}

fn ready_game_without_permanents() -> GameState {
    let p0_library = [card_id("Island")];
    let p1_library = [card_id("Snow-Covered Forest")];
    let mut state =
        GameState::new_from_libraries(&p0_library, &p1_library, card_name, 0x424C_4153_5454);
    state.step = Step::Main1;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state.players[PlayerId::P0.index()].mana_pool[ManaColor::U.pool_index()] = 1;
    state
}

fn next_stack_item_id(state: &mut GameState) -> StackItemId {
    state.engine.next_stack_item_id = state
        .engine
        .next_stack_item_id
        .checked_add(1)
        .expect("test stack-item identity space exhausted");
    StackItemId(state.engine.next_stack_item_id)
}

fn put_object(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = card_id(name);
    let id = state.objects.push(GameObject {
        card_def,
        name: name.to_string(),
        owner: player,
        controller: player,
        zone,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Counters::default(),
        attachments: Vec::new(),
        v4: mtg_kernel::state::ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    match zone {
        Zone::Hand => state.players[player.index()].hand.push(id),
        Zone::Battlefield => state.players[player.index()].battlefield.push(id),
        Zone::Library => state.players[player.index()].library.push(id),
        Zone::Graveyard => state.players[player.index()].graveyard.push(id),
        Zone::Exile => state.exile.push(id),
        Zone::Command => state.command.push(id),
        Zone::Stack => panic!("put_spell_on_stack owns stack objects"),
    }
    id
}

fn put_spell_on_stack(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    is_copy: bool,
    is_flashback: bool,
) -> ObjectId {
    if is_copy {
        assert!(
            !is_flashback,
            "supported copies have canonical normal provenance"
        );
        let parent = put_spell_on_stack(state, player, name, false, false);
        // Production copies inherit the parent's finalized stack choices while
        // recapturing provenance for their distinct virtual source object.
        let mut item = state.stack.pop().expect("physical parent was just pushed");
        let parent_object = state.objects.get(parent).clone();
        let id = state.objects.push(GameObject {
            card_def: parent_object.card_def,
            name: parent_object.name,
            owner: parent_object.owner,
            controller: parent_object.controller,
            zone: Zone::Stack,
            tapped: false,
            summoning_sick: false,
            damage: 0,
            counters: Counters::default(),
            attachments: Vec::new(),
            v4: mtg_kernel::state::ObjectStateV4::from_card_def(parent_object.card_def),
            spell_copy_origin: Some(SpellCopyOriginV4 {
                parent,
                parent_card_def: parent_object.card_def,
                parent_owner: parent_object.owner,
                parent_controller: parent_object.controller,
                parent_stack_zone_change_count: parent_object.zone_change_count,
                parent_was_copy: false,
                source_types_v1: mtg_kernel::source_type_hexproof_v1::copy_projection(
                    parent_object.card_def,
                    mtg_kernel::state::CastMethodV4::Normal,
                ),
            }),
            plotted_turn: None,
            zone_change_count: 0,
        });
        item.source = id;
        item.is_copy = true;
        item.is_flashback = false;
        item.v4.stack_item_id = next_stack_item_id(state);
        item.v4.cast_method = Some(CastMethodV4::Normal);
        item.v4.source_contract = Some(StackSourceContractV4::capture(
            state,
            id,
            CastMethodV4::Normal,
        ));
        state.stack.push(item);
        event::propose_and_commit(state, ProposedEvent::zone_change(parent, Zone::Graveyard));
        return id;
    }
    let card_def = card_id(name);
    let cast_method = if is_flashback {
        CastMethodV4::Flashback
    } else {
        CastMethodV4::Normal
    };
    let mut object_v4 = mtg_kernel::state::ObjectStateV4::from_card_def(card_def);
    object_v4.spell_cast_origin = Some(SpellCastOriginV4 {
        origin_zone: if is_flashback {
            Zone::Graveyard
        } else {
            Zone::Hand
        },
        origin_zone_change_count: 0,
        route: if is_flashback {
            SpellCastRouteV4::GraveyardFlashback
        } else {
            SpellCastRouteV4::Hand
        },
        finalized_method: Some(cast_method),
    });
    object_v4.finalized_cast_binding = Some(FinalizedCastBindingV1 {
        omniscience_cast_v1: Default::default(),
        sphinx_lore_cast_v1: Default::default(),
        greatwurm_payment_v1: Default::default(),
        x_value: 0,
        chosen_creature_cost: None,
        variable_targeting_kicked: None,
        mandatory_additional_cost: None,
    });
    let id = state.objects.push(GameObject {
        card_def,
        name: name.to_string(),
        owner: player,
        controller: player,
        zone: Zone::Stack,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Counters::default(),
        attachments: Vec::new(),
        v4: object_v4,
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 1,
    });
    let source_contract = StackSourceContractV4::capture(state, id, cast_method);
    let stack_item_id = next_stack_item_id(state);
    state.stack.push(StackItem {
        kind: StackItemKind::Spell,
        source: id,
        controller: player,
        targets: Vec::new(),
        is_copy,
        inline_effect: None,
        discarded: Vec::new(),
        is_flashback,
        mode_chosen: 0,
        madness_offer: false,
        kicked: false,
        v4: StackStateV4 {
            stack_item_id,
            source_contract: Some(source_contract),
            x_value: 0,
            ..StackStateV4::spell(cast_method)
        },
    });
    crate::publish_fixture_cast(state);
    id
}

fn mode_actions(state: &GameState, decision: &Decision) -> Vec<(u8, String)> {
    legal_action_candidates_v1(&SurfaceDecision::Decision(decision.clone()), state)
        .unwrap()
        .into_iter()
        .map(|candidate| match candidate.record.semantic {
            ActionSemanticV1::ChooseSpellMode { mode_index, .. } => {
                (mode_index, candidate.record.stable_id)
            }
            other => panic!("unexpected mode action: {other:?}"),
        })
        .collect()
}

fn target_actions(state: &GameState, decision: &Decision) -> Vec<(ObjectId, String)> {
    legal_action_candidates_v1(&SurfaceDecision::Decision(decision.clone()), state)
        .unwrap()
        .into_iter()
        .map(|candidate| match candidate.record.semantic {
            ActionSemanticV1::ChooseTarget {
                target: TargetRefV1::Object { object },
                ..
            } => (ObjectId(object.arena_id), candidate.record.stable_id),
            other => panic!("unexpected target action: {other:?}"),
        })
        .collect()
}

fn cast_for_mode(state: &mut GameState, blast: ObjectId, mode: u8) -> Decision {
    crate::issue_v1::step(state, Action::CastSpell(blast)).unwrap();
    let decision = engine::advance_until_decision(state);
    match decision {
        Decision::ChooseSpellMode {
            player: PlayerId::P0,
            spell,
            mode_count: 2,
            ..
        } if spell == blast => {
            crate::issue_v1::step(state, Action::ChooseSpellMode(mode)).unwrap();
            engine::advance_until_decision(state)
        }
        decision @ Decision::ChooseTargets { spell, .. } if spell == blast => {
            assert_eq!(
                state.engine.pending_cast.as_ref().unwrap().mode_chosen,
                Some(mode),
                "the sole viable mode must retain its printed index"
            );
            decision
        }
        other => panic!("expected a Blast mode/target decision, got {other:?}"),
    }
}

fn choose_target(state: &mut GameState, decision: &Decision, target: ObjectId) {
    assert!(matches!(
        decision,
        Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(target))
    ));
    crate::issue_v1::step(state, Action::ChooseTarget(Target::Object(target))).unwrap();
}

fn resolve_blast(state: &mut GameState, blast: ObjectId) -> Decision {
    loop {
        let decision = engine::advance_until_decision(state);
        if state.objects.get(blast).zone != Zone::Stack {
            return decision;
        }
        match decision {
            Decision::CastSpellOrPass { .. } => crate::issue_v1::step(state, Action::Pass).unwrap(),
            other => panic!("unexpected decision while resolving Blast: {other:?}"),
        }
    }
}

#[test]
fn blue_elemental_blast_filters_red_targets_and_stabilizes_rl_actions() {
    let mut state = ready_game();
    let red_spell = put_spell_on_stack(&mut state, PlayerId::P1, "Lightning Bolt", false, false);
    let blue_spell = put_spell_on_stack(&mut state, PlayerId::P1, "Counterspell", false, false);
    let red_permanent = put_object(&mut state, PlayerId::P1, "Guttersnipe", Zone::Battlefield);
    let blue_permanent = put_object(
        &mut state,
        PlayerId::P1,
        "Cryptic Serpent",
        Zone::Battlefield,
    );
    let blast = put_object(&mut state, PlayerId::P0, "Blue Elemental Blast", Zone::Hand);

    crate::issue_v1::step(&mut state, Action::CastSpell(blast)).unwrap();
    let mode_decision = engine::advance_until_decision(&mut state);
    assert!(matches!(
        mode_decision,
        Decision::ChooseSpellMode {
            spell,
            mode_count: 2,
            ..
        } if spell == blast
    ));
    let mode_snapshot = state.snapshot();
    let mode_hash = state.state_hash();
    let first_mode_actions = mode_actions(&state, &mode_decision);
    assert_eq!(
        first_mode_actions,
        vec![
            (0, "legal-action-v4:b582861bd901b918".to_string()),
            (1, "legal-action-v4:134dd78a2ef743b3".to_string()),
        ]
    );

    crate::issue_v1::step(&mut state, Action::ChooseSpellMode(0)).unwrap();
    let counter_targets = engine::advance_until_decision(&mut state);
    let first_counter_actions = target_actions(&state, &counter_targets);
    assert_eq!(
        first_counter_actions,
        vec![(red_spell, "legal-action-v4:f5e310ec485d9d3c".to_string(),)]
    );
    assert!(!first_counter_actions
        .iter()
        .any(|(id, _)| *id == blue_spell));

    state.restore(&mode_snapshot);
    assert_eq!(state.state_hash(), mode_hash);
    let restored_mode = engine::advance_until_decision(&mut state);
    assert_eq!(mode_actions(&state, &restored_mode), first_mode_actions);
    crate::issue_v1::step(&mut state, Action::ChooseSpellMode(1)).unwrap();
    let destroy_targets = engine::advance_until_decision(&mut state);
    let first_destroy_actions = target_actions(&state, &destroy_targets);
    assert_eq!(
        first_destroy_actions,
        vec![(
            red_permanent,
            "legal-action-v4:351b4f2ab6d707db".to_string(),
        )]
    );
    assert!(!first_destroy_actions
        .iter()
        .any(|(id, _)| *id == blue_permanent));

    let target_snapshot = state.snapshot();
    let target_hash = state.state_hash();
    choose_target(&mut state, &destroy_targets, red_permanent);
    state.restore(&target_snapshot);
    assert_eq!(state.state_hash(), target_hash);
    let restored_targets = engine::advance_until_decision(&mut state);
    assert_eq!(
        target_actions(&state, &restored_targets),
        first_destroy_actions
    );
}

#[test]
fn blue_blasts_with_zero_viable_modes_are_not_offered_or_castable() {
    for blast_name in ["Blue Elemental Blast", "Hydroblast"] {
        let mut state = ready_game_without_permanents();
        let blast = put_object(&mut state, PlayerId::P0, blast_name, Zone::Hand);
        let before = state.clone();

        let decision = engine::advance_until_decision(&mut state);
        assert!(matches!(
            decision,
            Decision::CastSpellOrPass {
                player: PlayerId::P0,
                ref castable_spells,
                ..
            } if !castable_spells.contains(&blast)
        ));
        assert_eq!(state, before, "{blast_name}");

        let error = engine::step(&mut state, Action::CastSpell(blast))
            .expect_err("a spell with no viable mode must fail closed");
        assert!(error.contains("not castable"), "{blast_name}: {error}");
        assert_eq!(state, before, "{blast_name}");
    }
}

#[test]
fn blue_pending_cast_is_frozen_into_diagnostic_hash_v8() {
    let mut state = ready_game();
    let synthetic_publication_at = state.engine.event_history.len();
    put_spell_on_stack(&mut state, PlayerId::P1, "Lightning Bolt", false, false);
    let red_permanent = put_object(&mut state, PlayerId::P1, "Guttersnipe", Zone::Battlefield);
    let blast = put_object(&mut state, PlayerId::P0, "Blue Elemental Blast", Zone::Hand);

    crate::issue_v1::step(&mut state, Action::CastSpell(blast)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseSpellMode {
            spell,
            mode_count: 2,
            ..
        } if spell == blast
    ));
    assert_eq!(
        state.engine.pending_cast.as_ref().unwrap().target_spec,
        TargetSpec::RedSpellOnStack
    );
    assert_eq!(
        DIAGNOSTIC_STATE_HASH_ALGORITHM,
        "fnv1a64-serde-json-game-state-envelope-v8"
    );
    let json = serde_json::to_string(&state).unwrap();
    assert!(json.contains("\"target_spec\":\"RedSpellOnStack\""));
    let restored: GameState = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, state);
    assert_eq!(
        restored.diagnostic_state_hash(),
        state.diagnostic_state_hash()
    );
    // Re-pinned for the pauper-meta-cards-v1 card lane's wave 1 (Task 13,
    // identity finalisation): `GameState::monarch` (added Task 11) is
    // serialized unconditionally, shifting the v8 envelope for every state
    // including this one. Old value: 0x64d0_7fde_5fbd_0f5a. New value is
    // this test's own live-computed hash, read directly from a failing run
    // (never hand-typed).
    // The sealed bytes predate the synthetic spell's publication pair.
    // Keep checking that historical shape while playing the current fixture
    // with valid publication evidence.
    let mut legacy = state.clone();
    assert!(matches!(
        legacy.engine.event_history.remove(synthetic_publication_at),
        mtg_kernel::event::CommittedEvent::PublishedCastIdentityV1 { .. }
    ));
    assert!(matches!(
        legacy.engine.event_history.remove(synthetic_publication_at),
        mtg_kernel::event::CommittedEvent::SpellCast { .. }
    ));
    assert_eq!(legacy.diagnostic_state_hash(), 0x0931_82a3_ee7d_afab);

    crate::issue_v1::step(&mut state, Action::ChooseSpellMode(1)).unwrap();
    let decision = engine::advance_until_decision(&mut state);
    assert!(matches!(
        decision,
        Decision::ChooseTargets {
            ref legal_targets,
            ..
        } if legal_targets.contains(&Target::Object(red_permanent))
    ));
    assert_eq!(
        state.engine.pending_cast.as_ref().unwrap().target_spec,
        TargetSpec::RedSpellOnStack,
        "the serialized primary spec stays fixed while mode 1 uses its own target spec"
    );
}

#[test]
fn hydroblast_can_target_any_color_but_only_counters_red() {
    for (target_name, should_counter) in [("Lightning Bolt", true), ("Counterspell", false)] {
        let mut state = ready_game();
        let target = put_spell_on_stack(&mut state, PlayerId::P1, target_name, false, false);
        let hydro = put_object(&mut state, PlayerId::P0, "Hydroblast", Zone::Hand);
        let decision = cast_for_mode(&mut state, hydro, 0);
        choose_target(&mut state, &decision, target);
        resolve_blast(&mut state, hydro);

        assert_eq!(state.objects.get(hydro).zone, Zone::Graveyard);
        assert_eq!(
            state.objects.get(target).zone,
            if should_counter {
                Zone::Graveyard
            } else {
                Zone::Stack
            },
            "Hydroblast target {target_name}"
        );
    }
}

#[test]
fn both_blue_blasts_counter_red_copies_and_flashback_spells_correctly() {
    for blast_name in ["Blue Elemental Blast", "Hydroblast"] {
        let mut copied = ready_game();
        let target = put_spell_on_stack(&mut copied, PlayerId::P1, "Lightning Bolt", true, false);
        let blast = put_object(&mut copied, PlayerId::P0, blast_name, Zone::Hand);
        let decision = cast_for_mode(&mut copied, blast, 0);
        choose_target(&mut copied, &decision, target);
        resolve_blast(&mut copied, blast);
        assert_eq!(copied.objects.get(target).zone, Zone::Stack, "{blast_name}");
        assert!(!copied.players[1].graveyard.contains(&target));
        assert!(!copied.exile.contains(&target));
        assert!(!copied.engine.event_history.iter().any(|event| matches!(
            event,
            CommittedEvent::ZoneChange { object, .. } if *object == target
        )));

        let mut flashback = ready_game();
        let target = put_spell_on_stack(&mut flashback, PlayerId::P1, "Lava Dart", false, true);
        let blast = put_object(&mut flashback, PlayerId::P0, blast_name, Zone::Hand);
        let decision = cast_for_mode(&mut flashback, blast, 0);
        choose_target(&mut flashback, &decision, target);
        resolve_blast(&mut flashback, blast);
        assert_eq!(
            flashback.objects.get(target).zone,
            Zone::Exile,
            "{blast_name}"
        );
        assert!(flashback.exile.contains(&target));
        assert!(!flashback.players[1].graveyard.contains(&target));
    }
}

#[test]
fn blue_blast_destroy_modes_are_filtered_at_targeting_vs_checked_at_resolution() {
    for (blast_name, target_name, should_destroy) in [
        ("Blue Elemental Blast", "Guttersnipe", true),
        ("Hydroblast", "Guttersnipe", true),
        ("Hydroblast", "Cryptic Serpent", false),
    ] {
        let mut state = ready_game();
        let target = put_object(&mut state, PlayerId::P1, target_name, Zone::Battlefield);
        let blast = put_object(&mut state, PlayerId::P0, blast_name, Zone::Hand);
        let decision = cast_for_mode(&mut state, blast, 1);
        choose_target(&mut state, &decision, target);
        resolve_blast(&mut state, blast);
        assert_eq!(state.objects.get(blast).zone, Zone::Graveyard);
        assert_eq!(
            state.objects.get(target).zone,
            if should_destroy {
                Zone::Graveyard
            } else {
                Zone::Battlefield
            },
            "{blast_name} targeting {target_name}"
        );
    }

    let mut filtered = ready_game();
    let blue = put_object(
        &mut filtered,
        PlayerId::P1,
        "Cryptic Serpent",
        Zone::Battlefield,
    );
    let red = put_object(
        &mut filtered,
        PlayerId::P1,
        "Guttersnipe",
        Zone::Battlefield,
    );
    let blast = put_object(
        &mut filtered,
        PlayerId::P0,
        "Blue Elemental Blast",
        Zone::Hand,
    );
    let decision = cast_for_mode(&mut filtered, blast, 1);
    let targets = target_actions(&filtered, &decision)
        .into_iter()
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    assert_eq!(targets, vec![red]);
    assert!(!targets.contains(&blue));
}

#[test]
fn stale_red_spell_targets_fizzle_both_blue_blasts_without_double_moving() {
    for blast_name in ["Blue Elemental Blast", "Hydroblast"] {
        let mut state = ready_game();
        let target = put_spell_on_stack(&mut state, PlayerId::P1, "Lightning Bolt", false, false);
        let blast = put_object(&mut state, PlayerId::P0, blast_name, Zone::Hand);
        let decision = cast_for_mode(&mut state, blast, 0);
        choose_target(&mut state, &decision, target);
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert!(state.engine.pending_cast.is_none());

        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(target, Zone::Graveyard),
        );
        resolve_blast(&mut state, blast);

        assert_eq!(
            state.objects.get(blast).zone,
            Zone::Graveyard,
            "{blast_name}"
        );
        assert_eq!(
            state.objects.get(target).zone,
            Zone::Graveyard,
            "{blast_name}"
        );
        assert_eq!(
            state.players[PlayerId::P1.index()]
                .graveyard
                .iter()
                .filter(|&&id| id == target)
                .count(),
            1,
            "{blast_name} must not move a stale target twice"
        );
    }
}

#[test]
fn existing_red_blasts_retain_the_same_modal_targeting_contract() {
    let mut state = ready_game();
    put_object(&mut state, PlayerId::P0, "Mountain", Zone::Battlefield);
    let blue_spell = put_spell_on_stack(&mut state, PlayerId::P1, "Counterspell", false, false);
    let red_spell = put_spell_on_stack(&mut state, PlayerId::P1, "Lightning Bolt", false, false);
    let pyro = put_object(&mut state, PlayerId::P0, "Pyroblast", Zone::Hand);
    let pyro_decision = cast_for_mode(&mut state, pyro, 0);
    let pyro_targets = target_actions(&state, &pyro_decision)
        .into_iter()
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    assert!(pyro_targets.contains(&blue_spell));
    assert!(pyro_targets.contains(&red_spell));

    let mut reb_state = ready_game();
    put_object(&mut reb_state, PlayerId::P0, "Mountain", Zone::Battlefield);
    let blue_spell = put_spell_on_stack(&mut reb_state, PlayerId::P1, "Counterspell", false, false);
    let red_spell =
        put_spell_on_stack(&mut reb_state, PlayerId::P1, "Lightning Bolt", false, false);
    let reb = put_object(
        &mut reb_state,
        PlayerId::P0,
        "Red Elemental Blast",
        Zone::Hand,
    );
    let reb_decision = cast_for_mode(&mut reb_state, reb, 0);
    assert_eq!(
        target_actions(&reb_state, &reb_decision)
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        vec![blue_spell]
    );
    assert_ne!(blue_spell, red_spell);
}
