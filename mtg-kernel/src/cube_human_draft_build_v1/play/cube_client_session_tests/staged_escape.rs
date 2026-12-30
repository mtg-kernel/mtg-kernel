use super::*;
use crate::engine::{self, Action as Answer, CostKind, Decision};
use crate::heartfire_history_v1 as history;
use crate::policy_observation_v6::{EscapeStageV1, PendingStagedEscapeV1};
use crate::policy_surface_v5::PolicySurfaceV5;
use crate::rl::{self, PublicGraveyardCastRouteV1 as Route};
use crate::state::{CastMethodV4, Target};

mod known_discard;

pub(super) fn start(actor: PlayerId, mut state: GameState) -> FastActorSessionV1 {
    crate::flat_v9_history_v1::enable_v1(&mut state);
    client(actor, state)
}

pub(super) fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

pub(super) fn live(
    state: &GameState,
    viewer: PlayerId,
) -> crate::policy_observation_v6::ObservationV6 {
    rl::observe_policy_v6(state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1).unwrap()
}

fn cost(game: &FastActorSessionV1) -> PendingStagedEscapeV1 {
    let state = game.game_state();
    let actor = state.engine.pending_cast.as_ref().unwrap().controller;
    live(state, actor)
        .extensions
        .pending_staged_escape_v1
        .unwrap()
}

fn groups(
    game: &FastActorSessionV1,
) -> Vec<crate::policy_observation_v6::EscapeGroupV1<rl::CardStableRefV1>> {
    let EscapeStageV1::Paying { groups, .. } = cost(game).stage else {
        panic!("expected payment")
    };
    groups
}

pub(super) fn menu(game: &FastActorSessionV1) -> Vec<Action> {
    projected_menu(game).0
}

fn projected_menu(game: &FastActorSessionV1) -> (Vec<Action>, Value) {
    let d = decision(game);
    let (raw, rows, _) = {
        let _scope = crate::flat_policy_v6::v9_scope_v1();
        game.human_current_decision_input_v4(d, d.acting_player)
            .unwrap()
    };
    if let Some(pending) = &game.game_state().engine.pending_cast {
        let actor = pending.controller;
        let live = live(game.game_state(), actor);
        assert_eq!(
            raw.extensions.pending_staged_escape_v1,
            live.extensions.pending_staged_escape_v1
        );
        assert_eq!(
            raw.extensions.pending_cast_object_cost,
            live.extensions.pending_cast_object_cost
        );
    }
    let mut projector = HumanDecisionProjectorV1::new_v4(d.acting_player);
    let prompt = projector.project_current(game, d).unwrap();
    assert_eq!(prompt, projector.project_current(game, d).unwrap());
    assert_eq!(prompt.actions.len(), rows.len());
    assert!(prompt
        .actions
        .windows(2)
        .all(|pair| pair[0].label < pair[1].label));
    let human = serde_json::to_value(&prompt).unwrap();
    let staged = &raw.extensions.pending_staged_escape_v1;
    let shown = &human["state"]["extensions"]["pending_staged_escape_v1"];
    assert_eq!(shown.is_null(), staged.is_none());
    if let Some(record) = staged {
        assert!(raw.extensions.pending_cast_object_cost.is_none());
        assert!(shown["source"]["handle"].is_string());
        assert_eq!(
            shown["source"]["name"],
            crate::card_def::CARD_DEFS[record.source.card_db_id as usize].name
        );
        let text = shown.to_string();
        assert!(!text.contains("arena_id") && !text.contains("card_db_id"));
        if let EscapeStageV1::ChoosingRoute { .. } = &record.stage {
            assert_eq!(shown["stage"], serde_json::to_value(&record.stage).unwrap());
        }
        if let EscapeStageV1::Paying { groups, .. } = &record.stage {
            for (index, g) in groups.iter().enumerate() {
                let row = &shown["stage"]["groups"][index];
                let expected = serde_json::to_value(g).unwrap();
                for key in [
                    "kind",
                    "escape",
                    "count",
                    "min_card_types",
                    "covered_card_types",
                    "can_finish",
                    "finished",
                ] {
                    assert_eq!(row[key], expected[key]);
                }
                assert_eq!(row["selected"].as_array().unwrap().len(), g.selected.len());
                for (i, card) in g.selected.iter().enumerate() {
                    let pick = &row["selected"][i];
                    let card = card.as_ref().unwrap();
                    assert_eq!(
                        pick["name"],
                        crate::card_def::CARD_DEFS[card.card_db_id as usize].name
                    );
                    assert!(pick["handle"].is_string());
                }
            }
        }
    }
    for (row, &engine_index) in prompt
        .actions
        .iter()
        .zip(projector.engine_indexes_for_test())
    {
        let label = &row.label;
        let action = &rows[engine_index as usize];
        assert!(!label.is_empty());
        if let Some(choice) = game
            .game_state()
            .engine
            .pending_cast
            .as_ref()
            .and_then(|p| p.sphinx_lore_v1)
            .filter(|c| c.selected.is_none())
        {
            use engine::sphinx_lore_cast_v1::{options_record, RouteV1 as R};
            let choices = options_record(game.game_state(), choice.options_history_index).unwrap();
            let Action::ChooseEffectOption { option_index, .. } = action else {
                panic!()
            };
            let (route, cost) = match choices.routes[usize::from(*option_index)] {
                R::Breach => ("Underworld Breach escape", "exile 3"),
                R::Escape if shown.is_null() => ("Printed escape", "exile 5"),
                R::Escape => ("Printed escape", "at least 4 card types"),
                R::PrintedFlashback => ("Printed flashback", "{2}{R}"),
                R::Normal => ("graveyard permission", "{0}"),
                R::Snapcaster => ("Granted flashback", "{R}"),
                R::Retrace => ("Retrace", "discard a land"),
                _ => panic!(),
            };
            assert!(label.contains(route) && label.contains(cost), "{label}");
        }
        let Some(record) = staged else { continue };
        let EscapeStageV1::Paying {
            groups,
            order_chosen,
            ..
        } = &record.stage
        else {
            continue;
        };
        if !order_chosen {
            let Action::ChooseEffectOption { option_index, .. } = action else {
                panic!()
            };
            let group = if *option_index == 0 {
                "additional cost first"
            } else {
                "Breach exile first"
            };
            assert!(label.contains(group), "{label}");
            continue;
        }
        let g = groups
            .iter()
            .find(|g| !g.finished && g.count.is_none_or(|n| g.selected.len() < usize::from(n)))
            .unwrap();
        if let Some(types) = g.covered_card_types {
            assert!(
                label.contains(&format!("{} card", g.selected.len()))
                    && label.contains(&format!("{types} card type")),
                "{label}"
            );
        } else if let Some(n) = g.count {
            assert!(
                label.contains(if g.escape {
                    "Breach exile"
                } else {
                    "additional cost"
                }),
                "{label}"
            );
            assert!(
                label.contains(&format!("{} of {n}", g.selected.len())),
                "{label}"
            );
        } else {
            assert!(label.contains("improvise"), "{label}");
        }
        match action {
            Action::ChooseCostTarget { candidate, .. }
            | Action::ChooseEffectTarget {
                target: TargetRefV1::Object { object: candidate },
                ..
            } => {
                let name = crate::card_def::CARD_DEFS[candidate.card_db_id as usize].name;
                assert!(label.contains(&format!("{name} [")), "{label}");
                if g.escape && g.can_finish {
                    assert!(
                        label.starts_with(&format!("Also exile {name} [")),
                        "{label}"
                    );
                }
            }
            Action::FinishEffectSelection { .. } => {
                assert!(g.can_finish && label.starts_with("Finish"), "{label}")
            }
            other => panic!("{other:?}"),
        }
    }
    (rows, human)
}

#[derive(Debug, PartialEq)]
struct Point {
    d: FastActorDecisionV1,
    rows: Vec<Action>,
    human: Value,
    visible: [[u64; 2]; 2],
    state: u64,
    core: u64,
}

fn point(game: &FastActorSessionV1) -> Point {
    let state = game.game_state();
    let d = decision(game);
    let (rows, human) = projected_menu(game);
    let visible = SEATS.map(|viewer| {
        let obs = live(state, viewer);
        let h = history::observe(state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1).unwrap();
        history::validate(&h).unwrap();
        let staged = &obs.extensions.pending_staged_escape_v1;
        assert_eq!(staged, &h.extensions.pending_staged_escape_v1);
        assert_eq!(
            obs.extensions.pending_cast_object_cost,
            h.extensions.pending_cast_object_cost
        );
        if let Some(record) = staged {
            assert!(obs.extensions.pending_cast_object_cost.is_none());
            let mut expected = cost(game);
            if expected.controller != viewer.into() {
                match &mut expected.stage {
                    EscapeStageV1::ChoosingRoute { routes } => *routes = None,
                    EscapeStageV1::Paying {
                        groups, x_options, ..
                    } => {
                        *x_options = None;
                        for pick in groups.iter_mut().flat_map(|g| &mut g.selected) {
                            if pick.as_ref().is_some_and(|c| c.zone == Zone::Hand) {
                                *pick = None;
                            }
                        }
                    }
                }
            }
            assert_eq!(record, &expected);
        }
        [obs.visible_projection_hash, h.visible_projection_hash]
    });
    Point {
        d,
        rows,
        human,
        visible,
        state: game.diagnostic_state_hash(),
        core: game.privileged_core_environment_hash(),
    }
}

pub(super) fn submit(game: &mut FastActorSessionV1, index: usize) {
    let d = decision(game);
    let mut projector = HumanDecisionProjectorV1::new_v4(d.acting_player);
    let prompt = projector.project_current(game, d).unwrap();
    let displayed = projector
        .engine_indexes_for_test()
        .iter()
        .position(|&i| i as usize == index)
        .unwrap();
    let request = HumanActionRequestV1 {
        prompt_seq: prompt.prompt_seq,
        action_index: prompt.actions[displayed].action_index,
    };
    let receipt = projector.submit(game, request).unwrap();
    assert_eq!(receipt.action_index as usize, displayed);
    assert_eq!(decision(game).step, d.step + 1);
}

// Submit each bound Cube row twice, once live and once after both restores.
pub(super) fn play(game: &mut FastActorSessionV1, matches: impl Fn(&Action) -> bool) {
    let before = point(game);
    let index = before
        .rows
        .iter()
        .position(matches)
        .unwrap_or_else(|| panic!("missing action in {:?}", before.rows));
    let snapshot = game.snapshot_v1();
    let saved = reload(game.game_state());
    submit(game, index);
    let after = point(game);
    game.restore_v1(&snapshot);
    assert_eq!(point(game), before);
    *game.kernel_search_state_mut_for_test_v1() = saved;
    assert_eq!(point(game), before);
    submit(game, index);
    assert_eq!(point(game), after);
}

pub(super) fn cast(game: &mut FastActorSessionV1, spell: ObjectId) {
    play(
        game,
        |a| matches!(a,Action::CastSpell{source,..} if source.arena_id==spell.0),
    );
}

pub(super) fn option(game: &mut FastActorSessionV1, index: u16) {
    play(
        game,
        |a| matches!(a,Action::ChooseEffectOption{option_index,..} if *option_index==index),
    );
}

pub(super) fn pick(game: &mut FastActorSessionV1, id: ObjectId) {
    play(game, |a| {
        matches!(a,Action::ChooseCostTarget{candidate,..} |
        Action::ChooseTarget{target:TargetRefV1::Object{object:candidate},..} |
        Action::ChooseEffectTarget{target:TargetRefV1::Object{object:candidate},..} if candidate.arena_id==id.0)
    });
}

pub(super) fn finish(game: &mut FastActorSessionV1) {
    play(game, |a| matches!(a, Action::FinishEffectSelection { .. }));
}

pub(super) fn pass(game: &mut FastActorSessionV1) {
    play(game, |a| matches!(a, Action::Pass { .. }));
}

fn pass_on_spell(game: &mut FastActorSessionV1, spell: ObjectId) {
    assert!(game.game_state().engine.pending_cast.is_none());
    assert_eq!(game.game_state().stack.last().unwrap().source, spell);
    pass(game);
    pass(game);
}

pub(super) fn resolve(game: &mut FastActorSessionV1, spell: ObjectId, zone: Zone) {
    pass_on_spell(game, spell);
    assert_eq!(
        game.game_state().objects.get(spell).zone,
        zone,
        "{spell:?} after both passes, pending {:?} with menu {:?}",
        decision(game).decision_kind,
        game.diagnostic_current_action_semantics()
    );
}

fn fuel(state: &mut GameState, actor: PlayerId, n: usize) -> Vec<ObjectId> {
    (0..n)
        .map(|_| put(state, actor, "Island", Zone::Graveyard))
        .collect()
}

fn goyf(actor: PlayerId, extra: usize) -> (GameState, ObjectId, Vec<ObjectId>) {
    let mut state = cube_client_state_for(actor);
    state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 3;
    let spell = put(&mut state, actor, "Nethergoyf", Zone::Graveyard);
    let mut picks: Vec<_> = ["Island", "Mishra's Bauble", "Ponder", "Lightning Bolt"]
        .map(|name| put(&mut state, actor, name, Zone::Graveyard))
        .into();
    picks.extend(fuel(&mut state, actor, extra));
    (state, spell, picks)
}

#[test]
fn nethergoyf_replays_repeats_extra_exile_finish_and_exhaustion() {
    for actor in SEATS {
        for extra in [0, 1, 3] {
            let (state, spell, mut picks) = goyf(actor, extra);
            let mut game = start(actor, state);
            cast(&mut game, spell);
            if extra == 3 {
                picks.swap(1, 4);
                picks.swap(2, 4);
                picks.swap(3, 4);
            }
            let mut used = 0;
            while game.game_state().engine.pending_cast.is_some() {
                let group = &groups(&game)[0];
                let covered = used - usize::from(extra == 3 && used > 1);
                assert_eq!(group.min_card_types, Some(4));
                assert_eq!(group.covered_card_types, Some(covered.min(4) as u8));
                assert_eq!(group.selected.len(), used);
                assert_eq!(group.can_finish, covered >= 4);
                assert_eq!(
                    group.can_finish,
                    menu(&game)
                        .iter()
                        .any(|a| matches!(a, Action::FinishEffectSelection { .. }))
                );
                if group.can_finish && (extra == 1 || used == 6) {
                    finish(&mut game);
                    break;
                }
                pick(&mut game, picks[used]);
                used += 1;
            }
            resolve(&mut game, spell, Zone::Battlefield);
            let n = if extra == 3 { 6 } else { 4 };
            assert_eq!(game.game_state().exile.len(), n);
            assert!(picks[..n]
                .iter()
                .all(|id| game.game_state().exile.contains(id)));
        }
    }
}

#[test]
fn nethergoyf_counts_grist_as_two_types_and_can_go_past_four() {
    for actor in SEATS {
        let (mut state, spell, cards) = goyf(actor, 0);
        let grist = put(&mut state, actor, "Grist, the Hunger Tide", Zone::Graveyard);
        let mut game = start(actor, state);
        cast(&mut game, spell);
        for (id, types) in [(grist, 2), (cards[0], 3), (cards[1], 4), (cards[2], 5)] {
            pick(&mut game, id);
            let group = &groups(&game)[0];
            assert_eq!(group.covered_card_types, Some(types));
            assert_eq!(group.can_finish, types >= 4);
        }
        finish(&mut game);
        resolve(&mut game, spell, Zone::Battlefield);
        assert_eq!(game.game_state().exile.len(), 4);
    }
}

#[test]
fn staged_escape_at_search_depth_limit_keeps_its_value() {
    for actor in SEATS {
        let (mut state, spell, _) = goyf(actor, 2);
        state.players[actor.opponent().index()].life = 10;
        let game = start(actor, state);
        crate::kernel_native_search_opponent_v1::assert_escape_value_at_cutoff_v1(&game, spell);
    }
}

#[test]
fn staged_escape_refuses_scoring_and_search_before_writing() {
    for actor in SEATS {
        let (state, spell, picks) = goyf(actor, 2);
        let mut game = start(actor, state);
        cast(&mut game, spell);
        for id in &picks[..4] {
            let before = point(&game);
            crate::flat_policy_v6::tests::assert_staged_escape_refusal(&game);
            assert_eq!(before, point(&game));
            pick(&mut game, *id);
        }
        crate::flat_policy_v6::tests::assert_staged_escape_refusal(&game);
    }
}

fn breach(actor: PlayerId, name: &str, color: ManaColor, mana: u8) -> (GameState, ObjectId) {
    let mut state = cube_client_state_for(actor);
    put(&mut state, actor, "Underworld Breach", Zone::Battlefield);
    state.players[actor.index()].mana_pool[color.pool_index()] = mana;
    let spell = put(&mut state, actor, name, Zone::Graveyard);
    (state, spell)
}

#[test]
fn oculus_exiles_nine_in_either_order() {
    for actor in SEATS {
        for order in [0, 1] {
            let (mut state, spell) = breach(actor, "Abhorrent Oculus", ManaColor::U, 3);
            let cards = fuel(&mut state, actor, 10);
            let mut game = start(actor, state);
            cast(&mut game, spell);
            assert!(matches!(
                cost(&game).stage,
                EscapeStageV1::Paying {
                    order_chosen: false,
                    ..
                }
            ));
            option(&mut game, order);
            let n = if order == 0 { 6 } else { 3 };
            for (i, &id) in cards[..9].iter().enumerate() {
                let g = groups(&game);
                assert_eq!(g.len(), 2);
                assert_eq!(g[0].escape, order == 1);
                assert_eq!(g[0].count, Some(n as u8));
                assert_eq!(g[0].selected.len(), i.min(n));
                assert_eq!(g[1].selected.len(), i.saturating_sub(n));
                assert_eq!(g[1].count, Some((9 - n) as u8));
                pick(&mut game, id);
            }
            resolve(&mut game, spell, Zone::Battlefield);
            assert_eq!(game.game_state().exile.len(), 9);
        }
    }
}

#[test]
fn tinker_sacrifice_can_supply_a_breach_exile() {
    for actor in SEATS {
        let (mut state, spell) = breach(actor, "Tinker", ManaColor::U, 3);
        let artifact = put(&mut state, actor, "Mishra's Bauble", Zone::Battlefield);
        put(&mut state, actor, "Urza's Bauble", Zone::Battlefield);
        let cards = fuel(&mut state, actor, 4);
        let mut game = start(actor, state);
        cast(&mut game, spell);
        option(&mut game, 0);
        pick(&mut game, artifact);
        let g = groups(&game);
        assert_eq!(g[0].kind, CostKind::SacrificeArtifacts);
        assert_eq!(g[0].selected[0].as_ref().unwrap().zone, Zone::Battlefield);
        for id in [artifact, cards[0], cards[1]] {
            pick(&mut game, id);
        }
        pass_on_spell(&mut game, spell);
        // Tinker suspends resolution for an artifact search even in an empty library.
        assert_eq!(game.game_state().objects.get(spell).zone, Zone::Stack);
        let search = live(game.game_state(), actor)
            .extensions
            .decision_local_library
            .unwrap();
        assert_eq!(search.chooser, actor.into());
        assert!(search.cards.is_empty());
        assert!(matches!(
            menu(&game).as_slice(),
            [Action::FinishEffectSelection { source, selected_count: 0, .. }]
                if source.arena_id == spell.0
        ));
        finish(&mut game);
        assert_eq!(game.game_state().objects.get(spell).zone, Zone::Graveyard);
        assert!(game.game_state().exile.contains(&artifact));
    }
}

#[test]
fn bone_shards_hides_discard_and_reused_exile_until_payment() {
    for actor in SEATS {
        let mut first = None;
        for index in [0, 1] {
            let (mut state, spell) = breach(actor, "Bone Shards", ManaColor::B, 1);
            let choices =
                ["Forest", "Mountain"].map(|name| put(&mut state, actor, name, Zone::Hand));
            let victim = put(
                &mut state,
                actor.opponent(),
                "Llanowar Elves",
                Zone::Battlefield,
            );
            put(
                &mut state,
                actor.opponent(),
                "Birds of Paradise",
                Zone::Battlefield,
            );
            let cards = fuel(&mut state, actor, 4);
            let mut game = start(actor, state);
            cast(&mut game, spell);
            if matches!(menu(&game)[0], Action::ChooseSpellMode { .. }) {
                play(&mut game, |a| {
                    matches!(a, Action::ChooseSpellMode { mode_index: 1, .. })
                });
            }
            pick(&mut game, victim);
            option(&mut game, 0);
            let mut opponent_bytes = Vec::new();
            for group in 0..2 {
                pick(&mut game, choices[index]);
                let g = groups(&game);
                let shown = g[group].selected[0].as_ref().unwrap();
                assert_eq!(shown.arena_id, choices[index].0);
                assert_eq!(shown.zone, Zone::Hand);
                let other = live(game.game_state(), actor.opponent());
                let h = history::observe(
                    game.game_state(),
                    &PolicySurfaceV5::new(),
                    actor.opponent(),
                    0,
                    0,
                    0,
                    1,
                )
                .unwrap();
                opponent_bytes.push(
                    serde_json::to_vec(&(
                        &other,
                        h,
                        crate::human_bo3_v1::cube_state_for_test(&other),
                    ))
                    .unwrap(),
                );
            }
            if let Some(previous) = first.as_ref() {
                assert_eq!(&opponent_bytes, previous);
            }
            first = Some(opponent_bytes);
            pick(&mut game, cards[0]);
            pick(&mut game, cards[1]);
            resolve(&mut game, spell, Zone::Graveyard);
            assert!(game.game_state().exile.contains(&choices[index]));
            assert_eq!(game.game_state().objects.get(victim).zone, Zone::Graveyard);
        }
    }
}

fn check_fixed_breach(game: &FastActorSessionV1, spell: ObjectId) {
    let state = game.game_state();
    let expected = super::breach_escape::fixed_cost(state, spell, 3, &[]);
    super::breach_escape::public_cost(state, Some(&expected));
}

fn pay_discard_and_breach(
    game: &mut FastActorSessionV1,
    spell: ObjectId,
    discarded: ObjectId,
    cards: &[ObjectId],
) {
    for viewer in SEATS {
        let ext = live(game.game_state(), viewer).extensions;
        assert!(ext.pending_cast_object_cost.is_none());
        let EscapeStageV1::Paying {
            breach: true,
            costs_chosen: true,
            order_chosen: false,
            groups,
            ..
        } = ext.pending_staged_escape_v1.unwrap().stage
        else {
            panic!("expected the payment order menu for {viewer:?}")
        };
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].kind, CostKind::DiscardCards);
        assert_eq!(groups[0].count, Some(1));
        assert!(groups[1].escape);
        assert_eq!(groups[1].count, Some(3));
        assert!(groups.iter().all(|group| group.selected.is_empty()));
    }
    option(game, 0);
    pick(game, discarded);
    for &id in &cards[..3] {
        pick(game, id);
    }
    assert_eq!(
        game.game_state().stack.last().unwrap().discarded,
        [discarded]
    );
    resolve(game, spell, Zone::Graveyard);
    let state = game.game_state();
    assert_eq!(state.objects.get(discarded).zone, Zone::Graveyard);
    assert!(cards[..3]
        .iter()
        .all(|&id| state.objects.get(id).zone == Zone::Exile));
}

#[test]
fn bitter_triumph_switches_to_staged_escape_on_discard_choice() {
    for actor in SEATS {
        let (mut state, spell) = breach(actor, "Bitter Triumph", ManaColor::B, 2);
        let victim = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let discard = put(&mut state, actor, "Forest", Zone::Hand);
        let cards = fuel(&mut state, actor, 4);
        let life = state.players[actor.index()].life;
        let mut game = start(actor, state);
        cast(&mut game, spell);
        check_fixed_breach(&game, spell);
        pick(&mut game, victim);
        check_fixed_breach(&game, spell);
        play(&mut game, |a| {
            matches!(
                a,
                Action::ChooseCastMode {
                    mode: engine::CastMode::Normal,
                    ..
                }
            )
        });
        pay_discard_and_breach(&mut game, spell, discard, &cards);
        assert_eq!(game.game_state().players[actor.index()].life, life);
        assert_eq!(game.game_state().objects.get(victim).zone, Zone::Graveyard);
    }
}

#[test]
fn escalated_collective_brutality_switches_to_staged_escape_after_last_target() {
    for actor in SEATS {
        let (mut state, spell) = breach(actor, "Collective Brutality", ManaColor::B, 2);
        let victim = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let discard = put(&mut state, actor, "Forest", Zone::Hand);
        let cards = fuel(&mut state, actor, 4);
        let mut game = start(actor, state);
        cast(&mut game, spell);
        check_fixed_breach(&game, spell);
        // Mode 5 gives a creature -2/-2 and drains the opponent for two.
        play(&mut game, |a| {
            matches!(a, Action::ChooseSpellMode { mode_index: 5, .. })
        });
        check_fixed_breach(&game, spell);
        pick(&mut game, victim);
        check_fixed_breach(&game, spell);
        let opponent = TargetRefV1::Player {
            player: actor.opponent().into(),
        };
        play(
            &mut game,
            |a| matches!(a, Action::ChooseTarget { target, .. } if target == &opponent),
        );
        pay_discard_and_breach(&mut game, spell, discard, &cards);
        let state = game.game_state();
        assert_eq!(state.objects.get(victim).zone, Zone::Graveyard);
        assert_eq!(state.players[actor.index()].life, 22);
        assert_eq!(state.players[actor.opponent().index()].life, 18);
    }
}

#[test]
fn kappa_can_finish_without_tapping_or_after_two_artifacts() {
    for actor in SEATS {
        for taps in [0, 2] {
            let (mut state, spell) = breach(actor, "Kappa Cannoneer", ManaColor::U, 6 - taps);
            let artifacts = ["Mishra's Bauble", "Urza's Bauble", "Mishra's Bauble"]
                .map(|name| put(&mut state, actor, name, Zone::Battlefield));
            let cards = fuel(&mut state, actor, 4);
            let mut game = start(actor, state);
            cast(&mut game, spell);
            for &id in &cards[..3] {
                let g = groups(&game);
                assert_eq!(g[1].kind, CostKind::TapPermanents);
                assert!(!g[1].can_finish);
                pick(&mut game, id);
            }
            for &id in &artifacts[..usize::from(taps)] {
                assert!(!groups(&game)[1].can_finish);
                pick(&mut game, id);
            }
            let g = groups(&game);
            assert_eq!(g[1].selected.len(), usize::from(taps));
            assert!(g[1].can_finish);
            finish(&mut game);
            resolve(&mut game, spell, Zone::Battlefield);
            assert_eq!(
                artifacts
                    .iter()
                    .filter(|&&id| game.game_state().objects.get(id).tapped)
                    .count(),
                usize::from(taps)
            );
        }
    }
}

fn install(state: &mut GameState, actor: PlayerId, name: &str, target: ObjectId) {
    let grant = put(state, actor, name, Zone::Hand);
    let (color, amount) = if name == "Snapcaster Mage" {
        (ManaColor::U, 2)
    } else {
        (ManaColor::B, 3)
    };
    state.players[actor.index()].mana_pool[color.pool_index()] = amount;
    engine::issue_and_step_for_test(state, Answer::CastSpell(grant)).unwrap();
    for _ in 0..20 {
        let answer = match engine::advance_until_decision(state) {
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return
            }
            Decision::CastSpellOrPass { .. } => Answer::Pass,
            Decision::OrderTriggers { pending, .. } => {
                Answer::OrderTriggers((0..pending.len()).collect())
            }
            Decision::ChooseTargets { .. } => Answer::ChooseTarget(Target::Object(target)),
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(target)) =>
            {
                Answer::ChooseEffectTarget(Target::Object(target))
            }
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => Answer::FinishEffectSelection,
            other => panic!("unexpected grant decision {other:?}"),
        };
        engine::step(state, answer).unwrap();
    }
    panic!("grant did not resolve")
}

fn route(game: &mut FastActorSessionV1, expected: [Route; 2], index: u16) {
    let record = cost(game);
    assert_eq!(
        record.stage,
        EscapeStageV1::ChoosingRoute {
            routes: Some(expected.to_vec())
        }
    );
    let actor = game
        .game_state()
        .engine
        .pending_cast
        .as_ref()
        .unwrap()
        .controller;
    let other = live(game.game_state(), actor.opponent());
    let redacted = other.extensions.pending_staged_escape_v1.unwrap();
    assert_eq!(
        redacted.stage,
        EscapeStageV1::ChoosingRoute { routes: None }
    );
    assert_eq!(record.source, redacted.source);
    crate::flat_policy_v6::tests::assert_staged_escape_refusal(game);
    option(game, index);
}

#[test]
fn breach_or_will_six_and_snapcaster_resolve_both_routes() {
    for actor in SEATS {
        for grant in ["Yawgmoth's Will", "Six", "Snapcaster Mage"] {
            for index in [0, 1] {
                let bolt = grant == "Snapcaster Mage";
                let name = if bolt {
                    "Lightning Bolt"
                } else {
                    "Lotus Petal"
                };
                let (mut state, spell) = breach(actor, name, ManaColor::R, 0);
                let cards = fuel(&mut state, actor, 4);
                let mut lands = Vec::new();
                let alternative = if grant == "Six" {
                    put(&mut state, actor, grant, Zone::Battlefield);
                    lands = ["Forest", "Mountain"]
                        .map(|n| put(&mut state, actor, n, Zone::Hand))
                        .into();
                    Route::Retrace
                } else {
                    install(&mut state, actor, grant, spell);
                    if bolt {
                        Route::SnapcasterFlashback
                    } else {
                        Route::GraveyardPermission
                    }
                };
                state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
                let life = state.players[actor.opponent().index()].life;
                let mut game = start(actor, state);
                cast(&mut game, spell);
                route(&mut game, [Route::BreachEscape, alternative], index);
                if bolt {
                    play(
                        &mut game,
                        |a| matches!(a,Action::ChooseTarget{target:TargetRefV1::Player{player},..} if *player==actor.opponent().into()),
                    );
                }
                if index == 0 {
                    for &id in &cards[..3] {
                        pick(&mut game, id);
                    }
                } else if grant == "Six" {
                    play(&mut game, |a| match a {
                        Action::ChooseCostTarget { candidate, .. } => {
                            candidate.arena_id == lands[0].0
                        }
                        Action::Discard { cards, .. } => cards[0].arena_id == lands[0].0,
                        _ => false,
                    });
                }
                let item = game.game_state().stack.last().unwrap();
                assert_eq!(
                    item.v4.cast_method == Some(CastMethodV4::Escape),
                    index == 0
                );
                let destination = match (bolt, index) {
                    (true, 0) => Zone::Graveyard,
                    (true, _) => Zone::Exile,
                    _ => Zone::Battlefield,
                };
                resolve(&mut game, spell, destination);
                if bolt {
                    assert_eq!(
                        game.game_state().players[actor.opponent().index()].life,
                        life - 3
                    );
                }
                if grant == "Six" {
                    assert_eq!(
                        game.game_state().objects.get(lands[0]).zone == Zone::Graveyard,
                        index == 1
                    );
                }
                for &id in &cards[..3] {
                    assert_eq!(
                        game.game_state().objects.get(id).zone == Zone::Exile,
                        index == 0
                    );
                }
            }
        }
    }
}

#[test]
fn nethergoyf_routes_switch_to_variable_or_fixed_payment() {
    for actor in SEATS {
        for index in [0, 1] {
            let (mut state, spell, cards) = goyf(actor, 1);
            put(&mut state, actor, "Underworld Breach", Zone::Battlefield);
            let mut game = start(actor, state);
            cast(&mut game, spell);
            route(
                &mut game,
                [Route::PrintedEscape, Route::BreachEscape],
                index,
            );
            let n = if index == 0 { 4 } else { 3 };
            for &id in &cards[..n] {
                let ext = live(game.game_state(), actor).extensions;
                assert_eq!(ext.pending_staged_escape_v1.is_some(), index == 0);
                assert_eq!(ext.pending_cast_object_cost.is_some(), index == 1);
                pick(&mut game, id);
            }
            if index == 0 {
                finish(&mut game);
            }
            resolve(&mut game, spell, Zone::Battlefield);
            assert_eq!(game.game_state().exile.len(), n);
        }
    }
}

#[test]
fn flashback_first_and_printed_fixed_route_menus_keep_their_hashes_and_score() {
    for actor in SEATS {
        for name in [
            "Faithless Looting",
            "Uro, Titan of Nature's Wrath",
            "Phlage, Titan of Fire's Fury",
        ] {
            let (mut state, spell) = breach(actor, name, ManaColor::R, 3);
            for color in [ManaColor::G, ManaColor::U, ManaColor::W] {
                state.players[actor.index()].mana_pool[color.pool_index()] = 2;
            }
            fuel(&mut state, actor, 6);
            let mut game = start(actor, state);
            cast(&mut game, spell);
            assert_eq!(menu(&game).len(), 2);
            let state = game.game_state();
            let fixed = (name != "Faithless Looting")
                .then(|| super::breach_escape::fixed_cost(state, spell, 5, &[]));
            super::breach_escape::public_cost(state, fixed.as_ref());
            crate::flat_policy_v6::tests::v9_tensors_v1(&game).unwrap();
        }
    }
}

fn rehashed_history(
    view: &history::HeartfireHistoryObservationV1,
    edit: impl FnOnce(&mut Value),
) -> history::HeartfireHistoryObservationV1 {
    let mut value = serde_json::to_value(view).unwrap();
    edit(&mut value["extensions"]);
    value
        .as_object_mut()
        .unwrap()
        .remove("visible_projection_hash");
    value["visible_projection_hash"] = rl::stable_hash_json(&value).unwrap().into();
    serde_json::from_value(value).unwrap()
}

fn bad_history(view: &history::HeartfireHistoryObservationV1, edit: impl FnOnce(&mut Value)) {
    assert!(history::validate(&rehashed_history(view, edit)).is_err());
}

#[test]
fn altered_state_and_rehashed_history_cannot_forge_exiles_or_finish() {
    let actor = PlayerId::P0;
    let (mut state, spell, cards) = goyf(actor, 2);
    let foreign = put(&mut state, actor.opponent(), "Swamp", Zone::Graveyard);
    engine::issue_and_step_for_test(&mut state, Answer::CastSpell(spell)).unwrap();
    for &id in &cards[..2] {
        engine::issue_and_step_for_test(&mut state, Answer::ChooseCostTarget(id)).unwrap();
    }
    let _ = engine::advance_until_decision(&mut state);
    let surface = PolicySurfaceV5::new();
    let h = history::observe(&state, &surface, actor, 0, 0, 0, 1).unwrap();
    history::validate(&h).unwrap();
    let unchanged = rehashed_history(&h, |_| {});
    history::validate(&unchanged).unwrap();
    assert_eq!(unchanged, h);
    for bad in [foreign, cards[0], spell, ObjectId(u32::MAX)] {
        let mut changed = reload(&state);
        changed
            .engine
            .pending_cast
            .as_mut()
            .unwrap()
            .sacrifice_chosen[1] = bad;
        assert!(rl::policy_observation_extensions_cube_v1(&changed, actor).is_err());
        assert!(history::observe(&changed, &surface, actor, 0, 0, 0, 1).is_err());
    }
    let mut stale = reload(&state);
    stale.objects.get_mut(spell).zone_change_count += 1;
    assert!(rl::policy_observation_extensions_cube_v1(&stale, actor).is_err());
    let mut wrong = reload(&state);
    wrong
        .engine
        .pending_cast
        .as_mut()
        .unwrap()
        .escape_exile_finished_v1 = true;
    assert!(rl::policy_observation_extensions_cube_v1(&wrong, actor).is_err());
    let mut missing = reload(&state);
    missing.players[actor.index()]
        .graveyard
        .retain(|id| *id != cards[0]);
    assert!(rl::policy_observation_extensions_cube_v1(&missing, actor).is_err());
    let key = "pending_staged_escape_v1";
    for (field, value) in [
        ("min_card_types", 3.into()),
        ("covered_card_types", 4.into()),
        ("finished", true.into()),
        ("can_finish", true.into()),
    ] {
        bad_history(&h, |ext| ext[key]["stage"]["groups"][0][field] = value);
    }
    bad_history(&h, |ext| {
        ext[key]["stage"]["groups"][0]["selected"][0]["zone_change_count"] = 99.into()
    });
    bad_history(&h, |ext| {
        ext[key]["stage"]["groups"][0]["selected"][1] =
            serde_json::to_value(rl::card_ref(&state, foreign).unwrap()).unwrap()
    });
    bad_history(&h, |ext| {
        ext[key]["stage"]["groups"][0]["selected"][0] = Value::Null
    });
    bad_history(&h, |ext| {
        let picks = &mut ext[key]["stage"]["groups"][0]["selected"];
        picks[1] = picks[0].clone();
    });
    bad_history(&h, |ext| {
        ext["pending_cast_object_cost"] = serde_json::json!({
            "source":ext[key]["source"],"controller":ext[key]["controller"],"cast_method":CastMethodV4::Escape,
            "cost_kind":CostKind::ExileFromGraveyard,"required_count":3,"selected":[],"remaining_count":3
        })
    });
    for &id in &cards[2..4] {
        engine::issue_and_step_for_test(&mut state, Answer::ChooseCostTarget(id)).unwrap();
    }
    engine::issue_and_step_for_test(&mut state, Answer::FinishEffectSelection).unwrap();
    let finished = reload(&state);
    let ext = live(&finished, actor).extensions;
    let EscapeStageV1::Paying { groups, .. } = ext.pending_staged_escape_v1.unwrap().stage else {
        panic!("expected payment")
    };
    assert!(groups[0].finished && !groups[0].can_finish);
    history::validate(&history::observe(&finished, &surface, actor, 0, 0, 0, 1).unwrap()).unwrap();
}
