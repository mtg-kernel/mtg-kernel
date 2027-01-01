//! The Cube flat observation (`ObservationTextModeV2::CubeFlatV1`) reports
//! public shroud, chosen-type restricted mana and the extra-turn schedule
//! that the generic flat observation refuses or omits.

use super::*;
use crate::policy_observation_v6::tests::{put, ready_state};

fn cube(state: &GameState) -> Result<ObservationV6> {
    observe_policy_v6_unhashed_for_cube_flat_policy(
        state,
        &PolicySurfaceV5::new(),
        PlayerId::P0,
        0,
        0,
        0,
        1,
    )
}

fn flat(state: &GameState) -> Result<ObservationV6> {
    observe_policy_v6_unhashed_for_flat_policy(
        state,
        &PolicySurfaceV5::new(),
        PlayerId::P0,
        0,
        0,
        0,
        1,
    )
}

/// No current producer turns a battlefield permanent face down in place.
/// Model that transition directly to exercise the historical-use boundary.
#[test]
fn cube_flat_face_down_uses_hide_printed_history_only_from_non_lookers() {
    use crate::state::{AbilityKindV4, FaceDownV1};
    for controller in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state();
        let host = put(&mut state, controller, "Manifold Key", Zone::Battlefield);
        let mode = ObservationTextModeV2::CubeFlatV1;
        let card =
            |state: &GameState, seat| public_card_for_viewer_v2(state, host, mode, seat).unwrap();
        let raw = |state: &GameState| public_card_v2(state, host, mode).unwrap();
        let other = controller.opponent();
        let v4 = &mut state.objects.get_mut(host).v4;
        v4.note_ability_use(AbilityKindV4::Activated, 0);
        v4.note_ability_use(AbilityKindV4::Activated, 1);
        v4.note_ability_use(AbilityKindV4::Mana, 0);
        assert_eq!(card(&state, controller), raw(&state));
        assert_eq!(card(&state, other), raw(&state));
        state.objects.get_mut(host).v4.face_down_v1 = Some(FaceDownV1 {
            disguised: true,
            lookers: 1 << controller.index(),
            hidden_by: None,
            hidden_by_source: None,
        });
        let hidden = card(&state, other);
        assert!(hidden.ability_uses_this_turn.is_empty());
        assert_eq!(card(&state, controller), raw(&state));
        let mut no_history = state.clone();
        no_history
            .objects
            .get_mut(host)
            .v4
            .ability_uses_this_turn
            .clear();
        assert_eq!(hidden, card(&no_history, other));
        assert_ne!(card(&state, controller), card(&no_history, controller));

        // The ordinary equipment grant follows two printed slots. Two
        // activations on one slot stay one count even after detachment.
        let v4 = &mut state.objects.get_mut(host).v4;
        v4.note_ability_use(AbilityKindV4::Activated, 2);
        v4.note_ability_use(AbilityKindV4::Activated, 2);
        v4.note_ability_use(AbilityKindV4::Activated, 4);
        let entry = |ability_index, uses| AbilityUsePublicV4 {
            ability_kind: AbilityKindV4::Activated,
            ability_index,
            uses,
        };
        assert_eq!(
            card(&state, other).ability_uses_this_turn,
            [entry(0, 2), entry(2, 1)]
        );
        assert_eq!(card(&state, controller), raw(&state));
        // A former controller can retain its look. Both seats now see the
        // unmodified record, including the old printed activations.
        state
            .objects
            .get_mut(host)
            .v4
            .face_down_v1
            .as_mut()
            .unwrap()
            .lookers = 3;
        assert_eq!(card(&state, other), raw(&state));
        assert_eq!(card(&state, controller), raw(&state));
    }
}

/// Swift Reconfiguration makes a face-down creature an artifact, so
/// Saheeli's -2 can make it a copy until cleanup, also twice in a turn. The
/// uses from before a copy and from its time have slots with different
/// starts. What the other player sees never depends on the hidden card: not
/// the uses, whose slots count its abilities, and nothing else on the row.
#[test]
fn cube_flat_face_down_uses_across_a_copy_dont_count_the_hidden_abilities() {
    use crate::effect::ExecCtx;
    use crate::eternal_cube_c8b_v1::{begin_cleanup, saheeli_minus_two};
    use crate::state::{AbilityKindV4, AbilitySourceContractV4, FaceDownV1, StackTargetContractV4};
    let crew = u16::from(crate::eternal_cube_c9b_v1::SWIFT_RECONFIGURATION_CREW_INDEX);
    for controller in [PlayerId::P0, PlayerId::P1] {
        let seen = |hidden: &str| {
            let mut state = ready_state();
            let mut enters = |name: &str| put(&mut state, controller, name, Zone::Battlefield);
            let host = enters(hidden);
            let swift = enters("Swift Reconfiguration");
            let saheeli = enters("Saheeli, Sublime Artificer");
            // Two activated abilities, then none.
            let models = [enters("Walking Ballista"), enters("Llanowar Elves")];
            state.objects.get_mut(host).v4.face_down_v1 = Some(FaceDownV1 {
                disguised: true,
                lookers: 1 << controller.index(),
                hidden_by: None,
                hidden_by_source: None,
            });
            let [aura, permanent] = [swift, host].map(|id| state.objects.get(id).zone_change_count);
            state
                .attach_object_exact(swift, aura, host, permanent)
                .unwrap();
            let own = state.objects.get(host).card_def;
            // The second ability of a card in Agatha's Soul Cauldron.
            let ping = |state: &mut GameState| {
                let live = state.objects.get_mut(host);
                let printed = CARD_DEFS[usize::from(live.card_def)]
                    .activated_abilities
                    .len() as u16;
                live.v4
                    .note_ability_use(AbilityKindV4::Activated, printed + 2);
            };
            // The same row for the game saved and loaded.
            let row = |state: &GameState| {
                let card = |state: &GameState| {
                    let mode = ObservationTextModeV2::CubeFlatV1;
                    public_card_for_viewer_v2(state, host, mode, controller.opponent()).unwrap()
                };
                let saved = serde_json::to_vec(state).unwrap();
                let loaded: GameState = serde_json::from_slice(&saved).unwrap();
                assert_eq!(card(&loaded), card(state), "{hidden}");
                card(state)
            };
            ping(&mut state);
            let live = state.objects.get_mut(host);
            live.v4.note_ability_use(AbilityKindV4::Activated, crew);
            let mut rows = vec![row(&state)];
            for model in models {
                let mut minus_two = ExecCtx::no_targets(saheeli, controller);
                minus_two.ability_source_contract =
                    Some(AbilitySourceContractV4::capture(&state, saheeli));
                minus_two.targets = vec![Target::Object(host), Target::Object(model)];
                minus_two.target_contracts = minus_two
                    .targets
                    .iter()
                    .map(|target| StackTargetContractV4::try_capture(&state, *target).unwrap())
                    .collect();
                crate::effect::execute(&saheeli_minus_two(), &minus_two, &mut state);
                let copied = state.objects.get(model).card_def;
                assert_eq!(state.objects.get(host).card_def, copied, "{hidden}");
                rows.push(row(&state));
                ping(&mut state);
                rows.push(row(&state));
            }
            begin_cleanup(&mut state);
            assert_eq!(state.objects.get(host).card_def, own, "{hidden}");
            rows.push(row(&state));
            rows
        };
        // No activated ability, one, two and four.
        let plain = seen("Lightning Bolt");
        for hidden in ["Mother of Runes", "Manifold Key", "Umezawa's Jitte"] {
            assert_eq!(seen(hidden), plain, "{hidden}, {controller:?}");
        }
        // Each time the Crew ability first, then the Cauldron's.
        let uses = plain.iter().map(|card| {
            card.ability_uses_this_turn
                .iter()
                .map(|entry| (entry.ability_index, entry.uses))
                .collect::<Vec<_>>()
        });
        let expected = [
            [(0, 1), (2, 1)],
            [(0, 1), (1, 1)],
            [(0, 1), (1, 2)],
            [(0, 1), (1, 2)],
            [(0, 1), (1, 3)],
            [(0, 1), (1, 3)],
        ];
        assert_eq!(uses.collect::<Vec<_>>(), expected, "{controller:?}");
    }
}

#[test]
fn cube_flat_observation_reports_public_shroud() {
    let mut state = ready_state();
    // No shroud: the field stays absent.
    assert!(cube(&state).unwrap().projection.public_shroud.is_none());
    put(&mut state, PlayerId::P0, "True Believer", Zone::Battlefield);
    let enchantress = put(
        &mut state,
        PlayerId::P1,
        "Argothian Enchantress",
        Zone::Battlefield,
    );
    let refused = flat(&state).unwrap_err().0;
    assert!(refused.contains("shroud"), "{refused}");
    let observation = cube(&state).unwrap();
    let shroud = observation.projection.public_shroud.unwrap();
    assert_eq!(shroud.players, [true, false]);
    assert_eq!(
        shroud
            .permanents
            .iter()
            .map(|card| card.arena_id)
            .collect::<Vec<_>>(),
        [enchantress.0]
    );
    // Text stays elided as in the generic flat observation.
    assert!(observation.kernel_version.is_empty());
}

#[test]
fn cube_flat_observation_reports_chosen_type_restricted_mana() {
    let mut state = ready_state();
    let land = put(&mut state, PlayerId::P0, "Forest", Zone::Battlefield);
    let restriction = crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(Some(
        crate::creature_types_v60::CreatureTypeV60::ALL[0],
    ));
    state.players[0]
        .restricted_mana_pool
        .0
        .push(crate::mana::RestrictedManaUnitV1 {
            color: crate::mana::ManaColor::G,
            restriction,
            source: crate::state::ObjectLinkV4 {
                object: land,
                zone_change_count: state.objects.get(land).zone_change_count,
            },
            source_card_def: state.objects.get(land).card_def,
        });
    let refused = flat(&state).unwrap_err().0;
    assert!(refused.contains("chosen-type"), "{refused}");
    let pools = cube(&state).unwrap().projection.restricted_mana.unwrap();
    assert_eq!(pools[0].len(), 1);
    assert_eq!(pools[0][0].restriction, restriction);
    assert_eq!(pools[0][0].source.as_ref().unwrap().arena_id, land.0);
    assert!(pools[1].is_empty());
}

#[test]
fn cube_flat_observation_reports_the_extra_turn_schedule() {
    use crate::engine::{self, Action, Decision};
    let mut state = ready_state();
    assert!(cube(&state).unwrap().projection.turn_schedule.is_none());
    let walk = put(&mut state, PlayerId::P0, "Time Walk", Zone::Hand);
    state.players[0].mana_pool[crate::mana::ManaColor::U.pool_index()] = 2;
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(walk)).unwrap();
    for _ in 0..32 {
        if state.extra_turn_v1.is_some() && state.stack.is_empty() {
            break;
        }
        match engine::advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } => {
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
            }
            other => panic!("expected Time Walk to resolve, got {other:?}"),
        }
    }
    assert!(
        state.extra_turn_v1.is_some(),
        "Time Walk did not schedule a turn"
    );
    let Decision::CastSpellOrPass { .. } = engine::advance_until_decision(&mut state) else {
        panic!("expected a priority decision after Time Walk");
    };
    let schedule = cube(&state).unwrap().projection.turn_schedule;
    assert_eq!(
        schedule,
        crate::extra_turn_public_v1::schedule(&state).unwrap()
    );
    assert!(schedule.is_some());
    assert!(flat(&state).is_err());
}

use crate::eternal_e5a_v1::phasing::{phase_in, phase_out};
use crate::heartfire_history_v1 as history;

fn phased_pair() -> (GameState, ObjectId, ObjectId) {
    let mut state = crate::rl_session::human_opening_v1::cube_client_state_for(PlayerId::P0);
    let host = put(
        &mut state,
        PlayerId::P0,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    let gear = put(&mut state, PlayerId::P1, "Nettlecyst", Zone::Battlefield);
    state.objects.get_mut(host).attachments.push(gear);
    state.objects.get_mut(gear).v4.attached_to = Some(crate::state::ObjectLinkV4 {
        object: host,
        zone_change_count: state.objects.get(host).zone_change_count,
    });
    phase_out(&mut state, host);
    (state, host, gear)
}

fn captured(state: &GameState) -> Result<history::HeartfireHistoryObservationV1> {
    history::observe(state, &PolicySurfaceV5::new(), PlayerId::P0, 0, 0, 0, 1)
}

#[test]
fn cube_phasing_matches_schema_five_and_omits_empty_rows() {
    let (mut state, host, gear) = phased_pair();
    assert!(flat(&state).unwrap_err().0.contains("phased-out"));
    let surface = PolicySurfaceV5::new();
    for player in [PlayerId::P0, PlayerId::P1] {
        let schema = observe_policy_v5(&state, &surface, player, 0, 0, 0, 1).unwrap();
        let view =
            observe_policy_v6_unhashed_for_cube_flat_policy(&state, &surface, player, 0, 0, 0, 1)
                .unwrap();
        let mut rows = schema.projection.phased_out.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].card.attachments, [gear.0]);
        assert_eq!(rows[1].phased_out_with.as_ref(), Some(&rows[0].card.stable));
        assert_eq!(
            rows,
            history::observe(&state, &surface, player, 0, 0, 0, 1)
                .unwrap()
                .projection
                .phased_out
                .unwrap()
        );
        for row in &mut rows {
            row.card.card_name.clear();
        }
        assert_eq!(view.projection.phased_out.unwrap(), rows);
    }
    let old = cube(&state).unwrap().projection;
    state.objects.get_mut(host).counters.plus1_plus1 = 3;
    assert_ne!(cube(&state).unwrap().projection, old);
    phase_in(&mut state, PlayerId::P1);
    assert_eq!(
        cube(&state).unwrap().projection.phased_out.unwrap().len(),
        2
    );
    phase_in(&mut state, PlayerId::P0);
    let view = cube(&state).unwrap();
    assert!(serde_json::to_value(&view).unwrap()["projection"]
        .get("phased_out")
        .is_none());
    assert!(flat(&state).is_ok());
    let bytes = serde_json::to_vec(&view).unwrap();
    phase_out(&mut state, host);
    phase_in(&mut state, PlayerId::P0);
    assert_eq!(bytes, serde_json::to_vec(&cube(&state).unwrap()).unwrap());
}

#[test]
fn cube_and_history_reject_broken_parked_inventory_on_read() {
    let (state, host, gear) = phased_pair();
    for change in 0..9 {
        let mut bad = state.clone();
        let rows = &mut bad.eternal_v1.as_mut().unwrap().e5a.phased_out;
        match change {
            0 => rows[0].object.zone_change_count += 1,
            1 => rows.clear(),
            2 => rows.push(rows[0]),
            3 => rows[0].controller = PlayerId::P1,
            4 => rows[1].with = None,
            5 => rows[1].with.as_mut().unwrap().zone_change_count += 1,
            6 => bad.objects.get_mut(host).attachments.clear(),
            7 => bad.command.push(gear),
            _ => bad.players[0].battlefield.push(host),
        }
        let restored = serde_json::from_slice(&serde_json::to_vec(&bad).unwrap()).unwrap();
        assert!(cube(&restored).is_err(), "Cube accepted edit {change}");
        assert!(
            captured(&restored).is_err(),
            "history accepted edit {change}"
        );
    }
}

#[test]
fn rehashed_history_cannot_alias_a_host_or_invent_an_attachment() {
    let (state, _, _) = phased_pair();
    let good = captured(&state).unwrap();
    history::validate(&good).unwrap();
    for change in 0..9 {
        let mut bad = good.clone();
        let p = &mut bad.projection;
        let rows = p.phased_out.as_mut().unwrap();
        match change {
            0 => rows.push(rows[0].clone()),
            1 => rows[1].phased_out_with = None,
            2 => rows[1].phased_out_with.as_mut().unwrap().zone_change_count += 1,
            3 => rows[0].card.attachments.clear(),
            4 => p.surface.battlefield[0].push(rows[0].card.clone()),
            5 => rows[1].phases_in_attached_to = Some(rows[0].card.stable.clone()),
            6 => p.surface.object_relations.clear(),
            7 => p
                .surface
                .object_relations
                .push(ObjectRelationPublicV4::ExiledBy {
                    object: rows[0].card.stable.clone(),
                    exiled_by: rows[1].card.stable.clone(),
                }),
            _ => rows.clear(),
        }
        let mut json = serde_json::to_value(&bad).unwrap();
        json.as_object_mut()
            .unwrap()
            .remove("visible_projection_hash");
        bad.visible_projection_hash = stable_hash_json(&json).unwrap();
        assert!(
            history::validate(&bad)
                .unwrap_err()
                .0
                .contains("phased-out"),
            "{change}"
        );
    }
}
