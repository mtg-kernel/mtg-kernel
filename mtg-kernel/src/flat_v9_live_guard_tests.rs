//! Live FlatV9 public-state fixtures through the engine-window session.

use super::{decision_v1, v9_tensors_v1};
use crate::engine::{self, Action, Decision};
use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::ids::{ObjectId, PlayerId};
use crate::policy_observation_v6::tests::{advance_to_next_main_for, put, ready_state_for};
use crate::policy_observation_v6::ObservationV6;
use crate::rl::{ActionSemanticV1, GrantedAbilityPublicV1, TargetRefV1};
use crate::rl_session::FastActorSessionV1;
use crate::state::{GameState, Target, Zone};
use crate::surface_v2::PriorityModeV1;

fn ready(actor: PlayerId) -> GameState {
    let mut state = ready_state_for(actor);
    for seat in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..8 {
            put(&mut state, seat, "Forest", Zone::Library);
        }
    }
    crate::flat_v9_history_v1::enable_v1(&mut state);
    state
}

fn session(state: GameState) -> FastActorSessionV1 {
    let mut session = FastActorSessionV1::from_cube_v1_fixture_state(state.clone());
    session
        .install_fixture_state_preserving_limits_for_test(state, PriorityModeV1::EngineWindowsV1);
    session
}

fn raw(session: &FastActorSessionV1) -> ObservationV6 {
    session
        .flat_policy_observation_raw_v4(decision_v1(session))
        .unwrap()
}

fn take(session: &mut FastActorSessionV1, matches: impl Fn(&ActionSemanticV1) -> bool) {
    let decision = decision_v1(session);
    let actions = session.diagnostic_current_action_semantics().unwrap();
    let index = actions
        .iter()
        .position(matches)
        .unwrap_or_else(|| panic!("wanted action missing from live menu {actions:?}"));
    session
        .step(
            decision.episode_id,
            decision.step,
            index.try_into().unwrap(),
        )
        .unwrap();
}

fn activate_at(session: &mut FastActorSessionV1, object: ObjectId, ordinal: u8) {
    take(session, |row| {
        matches!(row, ActionSemanticV1::ActivateAbility { source, ability_index, .. }
            if source.arena_id == object.0 && *ability_index == ordinal)
    });
}

fn pass(session: &mut FastActorSessionV1) {
    take(session, |row| matches!(row, ActionSemanticV1::Pass { .. }));
}

fn resolve_stack(session: &mut FastActorSessionV1) {
    assert!(!session.game_state().stack.is_empty());
    for _ in 0..8 {
        if session.game_state().stack.is_empty() {
            return;
        }
        pass(session);
    }
    panic!("fixture stack did not settle");
}

fn target(session: &mut FastActorSessionV1, selected: ObjectId) {
    take(session, |row| {
        matches!(row, ActionSemanticV1::ChooseTarget { target: TargetRefV1::Object { object }, .. }
            | ActionSemanticV1::ChooseEffectTarget { target: TargetRefV1::Object { object }, .. }
            if object.arena_id == selected.0)
    });
}

fn refuses_observation(session: &FastActorSessionV1) -> bool {
    match v9_tensors_v1(session) {
        Ok(_) => false,
        Err(FlatDecisionErrorV2::ObservationContract) => true,
        Err(other) => panic!("unexpected FlatV9 error: {other:?}"),
    }
}

fn check_kaito_decision(
    live: &FastActorSessionV1,
    controller: PlayerId,
    observer: PlayerId,
    count: u16,
    record: &mut impl FnMut(&FastActorSessionV1, &str),
) {
    assert_eq!(decision_v1(live).acting_player, observer.into());
    let mut absolute = [0, 0];
    absolute[controller.index()] = count;
    assert_eq!(
        raw(live).projection.ninja_emblems,
        (count != 0).then_some(absolute)
    );
    let (_, tensor, _) = v9_tensors_v1(live).unwrap();
    let expected = [
        absolute[observer.index()],
        absolute[observer.opponent().index()],
    ]
    .map(|value| (f64::from(value) / 10.0) as f32);
    assert_eq!(tensor.state[270..272], expected);
    if count > 0 {
        assert!(matches!(
            super::v8_tensors_v1(live),
            Err(FlatDecisionErrorV2::ObservationContract)
        ));
    }
    record(
        live,
        &format!("ninja-{}-{}-{count}", controller.index(), observer.index()),
    );
}

pub(super) fn kaito_emblem_cases(mut record: impl FnMut(&FastActorSessionV1, &str)) {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        let kaito = put(
            &mut state,
            actor,
            "Kaito, Bane of Nightmares",
            Zone::Battlefield,
        );
        let mut live = session(state);
        check_kaito_decision(&live, actor, actor, 0, &mut record);

        for count in 1..=2 {
            activate_at(&mut live, kaito, 0);
            resolve_stack(&mut live);
            check_kaito_decision(&live, actor, actor, count, &mut record);
            pass(&mut live);
            check_kaito_decision(&live, actor, actor.opponent(), count, &mut record);
            if count == 1 {
                let mut state = live.game_state().clone();
                advance_to_next_main_for(&mut state, actor);
                live = session(state);
            }
        }
    }
}

#[test]
fn flat_v9_live_guard_kaito_emblem_counts() {
    kaito_emblem_cases(|_, _| {});
}

fn exile_with_cauldron(state: &mut GameState, cauldron: ObjectId, donor: ObjectId, host: ObjectId) {
    engine::advance_until_decision(state);
    engine::step(state, Action::ActivateAbility(cauldron, 0)).unwrap();
    let mut targets = [donor, host].into_iter();
    for _ in 0..32 {
        let action = match engine::advance_until_decision(state) {
            Decision::ChooseTargets { .. } => {
                Action::ChooseTarget(Target::Object(targets.next().unwrap()))
            }
            Decision::ChooseEffectTargets { .. } => {
                Action::ChooseEffectTarget(Target::Object(targets.next().unwrap()))
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                assert!(targets.next().is_none());
                assert_eq!(state.objects.get(donor).zone, Zone::Exile);
                return;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => panic!("unexpected Cauldron setup decision {other:?}"),
        };
        engine::step(state, action).unwrap();
    }
    panic!("Cauldron setup did not settle");
}

pub(super) fn cauldron_cases(mut record: impl FnMut(&FastActorSessionV1, &str)) {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        let cauldron = put(
            &mut state,
            actor,
            "Agatha's Soul Cauldron",
            Zone::Battlefield,
        );
        let host = put(&mut state, actor, "Elvish Mystic", Zone::Battlefield);
        let mother = put(&mut state, actor, "Mother of Runes", Zone::Graveyard);
        let ballista = put(&mut state, actor, "Walking Ballista", Zone::Graveyard);

        exile_with_cauldron(&mut state, cauldron, mother, host);
        advance_to_next_main_for(&mut state, actor);
        exile_with_cauldron(&mut state, cauldron, ballista, host);
        assert_eq!(state.objects.get(host).counters.plus1_plus1, 2);

        let mut live = session(state);
        let (_, actions) = live
            .diagnostic_current_decision_input_v4(decision_v1(&live))
            .unwrap();
        let (_, tensor, _) = v9_tensors_v1(&live).unwrap();
        let mut grants = Vec::new();
        for donor in [mother, ballista] {
            let (index, semantic) = actions
                .iter()
                .enumerate()
                .find(|(_, row)| {
                    matches!(row, ActionSemanticV1::ActivateAbility {
                    source, granted_ability: GrantedAbilityPublicV1(Some((printed, _))), ..
                } if source.arena_id == host.0 && printed.arena_id == donor.0)
                })
                .expect("each donor has a distinct action on the same host");
            let action =
                crate::rl::make_legal_action_v5(index as u32, semantic.clone(), None).unwrap();
            let references: Vec<_> = tensor
                .action_ref_action_indices
                .iter()
                .enumerate()
                .filter(|(_, action_index)| **action_index as usize == index)
                .map(|(row, _)| {
                    (
                        tensor.action_ref_card_ids[row],
                        tensor.action_ref_node_indices[row],
                    )
                })
                .collect();
            assert_eq!(references.len(), 2, "host first, then donor");
            let card_tokens = [host, donor].map(|id| {
                let raw = raw(&live);
                raw.projection
                    .surface
                    .battlefield
                    .iter()
                    .flatten()
                    .chain(&raw.projection.surface.exile)
                    .find(|card| card.stable.arena_id == id.0)
                    .unwrap()
                    .stable
                    .card_db_id
            });
            assert_eq!(references[0].0 as usize, usize::from(card_tokens[0]) + 1);
            assert_eq!(references[1].0 as usize, usize::from(card_tokens[1]) + 1);
            grants.push((action.stable_id, references));
        }
        assert_ne!(grants[0].0, grants[1].0);
        assert_eq!(grants[0].1[0], grants[1].1[0]);
        assert_ne!(grants[0].1[1], grants[1].1[1]);
        record(&live, &format!("cauldron-menu-{}", actor.index()));
        take(&mut live, |row| {
            matches!(row, ActionSemanticV1::ActivateAbility {
                source, granted_ability: GrantedAbilityPublicV1(Some((printed, _))), ..
            } if source.arena_id == host.0 && printed.arena_id == mother.0)
        });
        let pending = raw(&live)
            .projection
            .surface
            .engine_context
            .pending_activation
            .unwrap();
        assert_eq!(pending.source.unwrap().arena_id, host.0);
        let (donor, ordinal) = pending.granted_ability.unwrap();
        assert_eq!(donor.arena_id, mother.0);
        assert!(matches!(
            super::v8_tensors_v1(&live),
            Err(FlatDecisionErrorV2::ObservationContract)
        ));
        let (_, pending_tensor, _) = v9_tensors_v1(&live).unwrap();
        assert_eq!(pending_tensor.state[272..274], [1.0, 0.0]);
        assert!(pending_tensor.state[274..290]
            .iter()
            .any(|column| *column != 0.0));
        record(&live, &format!("cauldron-pending-{}", actor.index()));

        target(&mut live, host);
        let observed = raw(&live);
        let item = observed.projection.surface.stack.last().unwrap();
        assert_eq!(item.source.arena_id, host.0);
        assert_eq!(item.granted_ability, Some((donor, ordinal)));
        assert!(matches!(
            super::v8_tensors_v1(&live),
            Err(FlatDecisionErrorV2::ObservationContract)
        ));
        let (_, stack_tensor, _) = v9_tensors_v1(&live).unwrap();
        assert_eq!(stack_tensor.state[272..274], [0.0, 1.0 / 128.0]);
        assert_ne!(pending_tensor.state[274..290], stack_tensor.state[274..290]);
        record(&live, &format!("cauldron-stack-{}", actor.index()));
        for _ in 0..8 {
            let actions = live.diagnostic_current_action_semantics().unwrap();
            if actions
                .iter()
                .any(|row| matches!(row, ActionSemanticV1::ChooseEffectOption { .. }))
            {
                take(&mut live, |row| {
                    matches!(
                        row,
                        ActionSemanticV1::ChooseEffectOption {
                            option_index: 0,
                            ..
                        }
                    )
                });
            } else if live.game_state().stack.is_empty() {
                break;
            } else {
                pass(&mut live);
            }
        }
        assert!(live.game_state().stack.is_empty());
        let (_, resolved_tensor, _) = v9_tensors_v1(&live).unwrap();
        assert_eq!(resolved_tensor.state[272..290], [0.0; 18]);
    }
}

#[test]
fn flat_v9_live_guard_two_cauldron_donors() {
    cauldron_cases(|_, _| {});
}

fn check_crew_boundaries(
    live: &mut FastActorSessionV1,
    source: ObjectId,
    contributors: &[ObjectId],
) {
    let pending = |live: &FastActorSessionV1| {
        let observed = raw(live);
        assert!(
            !observed
                .projection
                .surface
                .engine_context
                .pending_activation
                .unwrap()
                .crew_finished
        );
        assert!(!refuses_observation(live));
    };
    pending(live);
    for &contributor in contributors {
        target(live, contributor);
    }
    pending(live);
    take(live, |row| {
        matches!(row, ActionSemanticV1::FinishEffectSelection { .. })
    });
    let surface = raw(live).projection.surface;
    assert!(!surface
        .engine_context
        .pending_activation
        .is_some_and(|pending| pending.crew_finished));
    assert!(!refuses_observation(live));
    assert_eq!(surface.stack.last().unwrap().source.arena_id, source.0);
    for &contributor in contributors {
        assert!(live.game_state().objects.get(contributor).tapped);
    }
}

#[test]
fn flat_v9_live_guard_crew_boundaries() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for (name, ordinal, members, generated) in [
            ("Smuggler's Copter", 0, 1, false),
            ("Esika's Chariot", 0, 1, false),
            ("Shorikai, Genesis Engine", 1, 2, false),
            ("Caustic Bronco", 0, 1, false),
            ("Myr Enforcer", 0, 2, true),
        ] {
            let mut state = ready(actor);
            let vehicle = put(&mut state, actor, name, Zone::Battlefield);
            let contributors: Vec<_> = (0..members)
                .map(|_| put(&mut state, actor, "Myr Enforcer", Zone::Battlefield))
                .collect();
            let spell = generated.then(|| {
                let color = crate::mana::ManaColor::W;
                state.players[actor.index()].mana_pool[color.pool_index()] = 1;
                put(&mut state, actor, "Swift Reconfiguration", Zone::Hand)
            });
            let mut live = session(state);
            if let Some(spell) = spell {
                take(
                    &mut live,
                    |row| matches!(row, ActionSemanticV1::CastSpell { source, .. } if source.arena_id == spell.0),
                );
                target(&mut live, vehicle);
                resolve_stack(&mut live);
            }
            assert!(!refuses_observation(&live));
            if generated {
                // Swift Reconfiguration installs a dedicated runtime index.
                take(&mut live, |row| {
                    matches!(row, ActionSemanticV1::ActivateAbility { source, .. }
                    if source.arena_id == vehicle.0)
                });
            } else {
                activate_at(&mut live, vehicle, ordinal);
            }
            check_crew_boundaries(&mut live, vehicle, &contributors);
        }
    }
}

#[test]
fn flat_v9_live_guard_granted_saddle_finishes_before_priority() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        let cauldron = put(
            &mut state,
            actor,
            "Agatha's Soul Cauldron",
            Zone::Battlefield,
        );
        let mount = put(&mut state, actor, "Elvish Mystic", Zone::Battlefield);
        let bronco = put(&mut state, actor, "Caustic Bronco", Zone::Graveyard);
        let contributor = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        exile_with_cauldron(&mut state, cauldron, bronco, mount);
        let mut live = session(state);
        take(&mut live, |row| {
            matches!(row, ActionSemanticV1::ActivateAbility {
            source, granted_ability: GrantedAbilityPublicV1(Some((donor, 0))), ..
        } if source.arena_id == mount.0 && donor.arena_id == bronco.0)
        });
        check_crew_boundaries(&mut live, mount, &[contributor]);
    }
}

#[test]
fn flat_v9_live_guard_copied_crew_finishes_before_priority() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready(actor);
        let copter = put(
            &mut state,
            actor.opponent(),
            "Smuggler's Copter",
            Zone::Battlefield,
        );
        let mirror = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
        let contributor = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        for color in [crate::mana::ManaColor::U, crate::mana::ManaColor::C] {
            state.players[actor.index()].mana_pool[color.pool_index()] = 4;
        }
        let mut live = session(state);
        take(&mut live, |row| {
            matches!(row, ActionSemanticV1::CastSpell { source, .. }
            if source.arena_id == mirror.0)
        });
        for _ in 0..8 {
            if live.game_state().objects.get(mirror).zone == Zone::Battlefield {
                break;
            }
            let actions = live.diagnostic_current_action_semantics().unwrap();
            if actions.iter().any(|row| {
                matches!(row, ActionSemanticV1::ChooseEffectTarget {
                target: TargetRefV1::Object { object }, ..
            } if object.arena_id == copter.0)
            }) {
                target(&mut live, copter);
            } else if actions
                .iter()
                .any(|row| matches!(row, ActionSemanticV1::FinishEffectSelection { .. }))
            {
                take(&mut live, |row| {
                    matches!(row, ActionSemanticV1::FinishEffectSelection { .. })
                });
            } else {
                pass(&mut live);
            }
        }
        assert_eq!(
            engine::effective_name(live.game_state(), mirror),
            "Smuggler's Copter"
        );
        activate_at(&mut live, mirror, 0);
        check_crew_boundaries(&mut live, mirror, &[contributor]);
    }
}
