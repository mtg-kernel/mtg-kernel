//! Mode authority lasts only as long as this test retains the live T13 caller.

use super::*;
use crate::flat_policy_v6::recorder_v1::SESSION_T13_V1;
use crate::flat_policy_v6::tests::action_coverage::{
    case_export_v1, rebuilt_at_v1, recorded_template_v1, without_hand_rule_v1,
};
use crate::rl::ActionSemanticV1::ChooseLondonMulligan;
use crate::rl_session::{FastActorDecisionV1, FastActorSessionV1};
use crate::state::GameState;

type Keep = (FastActorDecisionV1, Value, u32);

// Retained by the caller, independently of the visit supplied for import.
struct Live<'a> {
    request: &'a Value,
    position: usize,
    named: bool,
    keeps: [Keep; 2],
    game: FastActorSessionV1,
}

#[derive(Clone)]
struct Visit {
    part_hash: String,
    position: usize,
    key: u64,
    episode_hash: String,
    episode: ExpandedEpisodeV1,
    answers: [u32; 2],
    decision: FastActorDecisionV1,
    menu: Value,
    state: Value,
}

fn decision(game: &FastActorSessionV1) -> FastActorDecisionV1 {
    let FastActorResponseV1::Decision(d) = game.current_response() else {
        panic!("expected a decision");
    };
    d
}

fn mode(state: &GameState, named: bool) -> bool {
    state.hand_knowledge_by_name_v2 == named && !state.hand_departures_by_name_v1
}

fn play(request: &Value, named: bool) -> Vec<(Live<'_>, Visit)> {
    let input = bytes(request);
    let (part, selection) = check_part(&input).unwrap();
    assert_eq!(selection.is_some(), named);
    assert_eq!(part.episodes.len(), 2);
    let mut visits = Vec::new();
    for (position, episode) in part.episodes.into_iter().enumerate() {
        let raw = &request["episodes"][position];
        for fields in [request, raw] {
            let profile = named.then(|| json!("cube-hand/v2"));
            assert_eq!(fields.get(PROFILE), profile.as_ref());
            assert_eq!(
                fields.get(FLAG),
                named.then_some(Value::Bool(true)).as_ref()
            );
        }
        assert_eq!(episode.learner_seat as usize, position);
        assert_eq!(episode.hand_knowledge_by_name_v2, named);
        let mut game = trainer::episode_session_for_test_v1(&episode).unwrap();
        let keeps = [0, 1].map(|step| {
            assert!(game.pauper_london_pending_v1());
            assert!(mode(game.game_state(), named));
            let d = decision(&game);
            assert_eq!(d.step, step);
            let menu = game.diagnostic_current_action_semantics().unwrap();
            assert_eq!(menu.len(), d.legal_action_count as usize);
            let keep = menu
                .iter()
                .position(|a| {
                    matches!(
                        a,
                        ChooseLondonMulligan {
                            mulligan: false,
                            ..
                        }
                    )
                })
                .unwrap() as u32;
            game.step(d.episode_id, d.step, keep).unwrap();
            (d, json!(menu), keep)
        });
        assert_ne!(keeps[0].0.acting_player, keeps[1].0.acting_player);
        assert!(!game.pauper_london_pending_v1());
        for seat in &game.pauper_opening_record_v1().unwrap().seats {
            assert_eq!((seat.mulligans_taken, seat.kept_hand_size), (0, 7));
            assert_eq!(seat.exposed_pregame_decisions, 1);
        }
        let d = decision(&game);
        assert_eq!((d.step, d.substep_index, d.substep_count), (2, 0, 1));
        assert!(mode(game.game_state(), named));
        for (prior, _, _) in &keeps {
            assert_eq!(prior.episode_id, d.episode_id);
            assert_ne!(prior.physical_decision_id, d.physical_decision_id);
        }
        let visit = Visit {
            part_hash: sha(&input),
            position,
            key: part.first_key + position as u64,
            // Only v2 carries a selection. Bind the original here in the test.
            episode_hash: match &selection {
                Some(s) => s.episode_sha256[position].clone(),
                None => sha(&bytes(&json!(episode))),
            },
            episode,
            answers: keeps.each_ref().map(|keep| keep.2),
            decision: d,
            menu: json!(game.diagnostic_current_action_semantics().unwrap()),
            state: serde_json::to_value(game.game_state()).unwrap(),
        };
        let live = Live {
            request,
            position,
            named,
            keeps,
            game,
        };
        visits.push((live, visit));
    }
    visits
}

// No scorer or exporter is reachable on a rejected binding.
fn bind(parent: Option<&Live<'_>>, visit: &Visit) -> Result<GameState, &'static str> {
    let live = parent.ok_or("missing parent")?;
    if visit.part_hash != sha(&bytes(live.request)) {
        return Err("part");
    }
    if visit.position != live.position
        || visit.key != live.request["first_key"].as_u64().unwrap() + live.position as u64
    {
        return Err("position or key");
    }
    if visit.episode.hand_knowledge_by_name_v2 != live.named {
        return Err("episode mode");
    }
    let raw = &live.request["episodes"][live.position];
    let mut spec = json!(visit.episode);
    if live.named {
        spec[PROFILE] = json!(PROFILE_V2);
    }
    if visit.episode_hash != sha(&bytes(raw)) || &spec != raw {
        return Err("episode");
    }
    if visit.answers != live.keeps.each_ref().map(|keep| keep.2)
        || visit.decision != decision(&live.game)
    {
        return Err("live decision");
    }
    let menu = live
        .game
        .diagnostic_current_action_semantics()
        .ok_or("menu")?;
    if json!(menu) != visit.menu {
        return Err("menu");
    }
    if !mode(live.game.game_state(), live.named) {
        return Err("live mode");
    }
    if visit.state.get(FLAG) != live.named.then_some(Value::Bool(true)).as_ref()
        || visit.state.get("hand_departures_by_name_v1").is_some()
    {
        return Err("saved mode");
    }
    if visit.state != json!(live.game.game_state()) {
        return Err("saved state");
    }
    let saved: GameState = serde_json::from_value(visit.state.clone()).map_err(|_| "decode")?;
    if !mode(&saved, live.named) || json!(saved) != visit.state {
        return Err("round trip");
    }
    Ok(saved)
}

fn rebuild(template: &FastActorSessionV1, state: GameState) -> FastActorSessionV1 {
    let slots: Vec<_> = (0..u32::try_from(state.objects.len()).unwrap()).collect();
    // Neither London answer is a substep of this physical decision.
    rebuilt_at_v1(template, state, &slots, &[]).unwrap()
}

fn cases(template: &FastActorSessionV1, (live, visit): &(Live<'_>, Visit)) -> [Value; 2] {
    let saved = bind(Some(live), visit).unwrap();
    let rebuilt = rebuild(template, saved);
    assert!(rebuilt.pauper_london_modes_v1().is_none());
    assert!(mode(rebuilt.game_state(), live.named));
    let menu = rebuilt.diagnostic_current_action_semantics().unwrap();
    assert_eq!(json!(menu), visit.menu);
    let d = decision(&rebuilt);
    assert_eq!(d.acting_player, visit.decision.acting_player);
    assert_eq!(d.decision_kind, visit.decision.decision_kind);
    assert_eq!((d.substep_index, d.substep_count), (0, 1));

    // B21 supplies its own counters, deck metadata and environment revision.
    [&live.game, &rebuilt].map(|game| {
        let d = decision(game);
        assert_eq!(d.legal_action_count as usize, menu.len());
        let case = case_export_v1(game, "basic".into()).unwrap();
        let obs = &case["observation"];
        assert_eq!(case["rust"], "Encodes");
        assert!(obs["extensions"]["flat_v9"].is_object());
        assert!(case["tensor"].is_object());
        assert_eq!(obs["step_index"], d.step);
        assert_eq!(obs["physical_decision_id"], d.physical_decision_id);
        let actions = case["legal_actions"].as_array().unwrap();
        assert!(!actions.is_empty());
        assert_eq!(actions.len(), menu.len());
        for (i, row) in menu.iter().enumerate() {
            let wire = crate::rl::make_legal_action_v5(i as u32, row.clone(), None).unwrap();
            assert_eq!(actions[i], json!(wire));
        }
        case
    })
}

#[test]
fn issue1342_t13_parity_requires_the_live_parent_even_for_identical_cases() {
    let named = part("uniform");
    let original = legacy(named.clone());
    let old = play(&original, false);
    let fresh = play(&named, true);
    let template = recorded_template_v1(SESSION_T13_V1).unwrap();
    assert!(mode(template.game_state(), false));

    let (live, visit) = &fresh[0];
    assert_eq!(bind(None, visit).err(), Some("missing parent"));
    assert_eq!(bind(Some(&old[0].0), visit).err(), Some("part"));
    assert_eq!(
        bind(Some(&fresh[1].0), visit).err(),
        Some("position or key")
    );
    let reject = |reason: &'static str, change: fn(&mut Visit)| {
        let mut wrong = visit.clone();
        change(&mut wrong);
        assert_eq!(bind(Some(live), &wrong).err(), Some(reason));
    };
    reject("position or key", |v| v.key += 1);
    reject("episode", |v| v.episode.id.push('x'));
    reject("episode", |v| v.episode_hash.clear());
    reject("episode mode", |v| {
        v.episode.hand_knowledge_by_name_v2 = false
    });
    reject("live decision", |v| v.decision.episode_id ^= 1);
    reject("live decision", |v| v.decision.step += 1);
    reject("live decision", |v| v.answers[0] ^= 1);
    reject("menu", |v| v.menu = json!([]));
    reject("saved mode", |v| {
        v.state["hand_departures_by_name_v1"] = json!(true);
    });
    reject("saved state", |v| v.state["players"] = Value::Null);

    // Show the actual unbound fallback separately, without scoring it.
    let mut stripped = visit.clone();
    stripped.state.as_object_mut().unwrap().remove(FLAG);
    assert_eq!(bind(Some(live), &stripped).err(), Some("saved mode"));
    let saved: GameState = serde_json::from_value(stripped.state).unwrap();
    assert!(mode(&saved, false));
    let fallback = rebuild(&template, saved);
    assert!(mode(fallback.game_state(), false));
    let menu = fallback.diagnostic_current_action_semantics().unwrap();
    assert_eq!(json!(menu), visit.menu);

    let mut visits = Vec::new();
    for (a, b) in old.iter().zip(&fresh) {
        assert_eq!(a.0.keeps, b.0.keeps);
        assert_eq!(a.1.decision, b.1.decision);
        let original_cases = cases(&template, a);
        let named_cases = cases(&template, b);
        for (x, y) in original_cases.iter().zip(&named_cases) {
            // The inputs differ only by the key that names the rule by name.
            assert_eq!(
                without_hand_rule_v1(&x["observation"], false),
                without_hand_rule_v1(&y["observation"], true)
            );
            assert_eq!(x["legal_actions"], y["legal_actions"]);
            assert_eq!(bytes(&x["tensor"]), bytes(&y["tensor"]));
        }
        for (visit, pair) in [(&a.1, original_cases), (&b.1, named_cases)] {
            let d = visit.decision;
            visits.push(json!({
                "binding": {
                    "part_sha256": visit.part_hash,
                    "episode_sha256": visit.episode_hash,
                    "position": visit.position,
                    "key": visit.key,
                    "answers": visit.answers,
                    "actor": d.acting_player,
                    "episode_id": d.episode_id,
                    "step": d.step,
                    "physical": d.physical_decision_id,
                    "substep": [d.substep_index, d.substep_count],
                },
                "cases": pair,
            }));
        }
    }
    // The existing parity and coverage exports stay unchanged. Only this synthetic
    // test has the requests and the live sessions together before reconstruction.
    if let Some(path) = std::env::var_os("MTG_KERNEL_FLAT_V9_T13_PARITY_OUT") {
        let document = json!({
            "schema": "flat-v9-t13-test-visits-1",
            "parents": [original, named],
            "visits": visits,
        });
        std::fs::write(path, bytes(&document)).unwrap();
    }
}
