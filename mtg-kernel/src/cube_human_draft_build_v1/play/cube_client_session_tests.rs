//! Exercise the draft client's actual London handoff and fixed-seat bindings.
//! The short positions start just before the relevant decision. The two
//! transport games below play from the deal to a natural terminal.

use super::*;
use crate::card_def::card_id_by_name;
use crate::cube_pod_runner_v1::A2_GAME_CAPS;
use crate::cube_seat_package_v1::tests::test_directory;
use crate::cube_seat_v1::canonical_deck;
use crate::event::{propose_and_commit, ProposedEvent};
use crate::human_bo3_v1::HumanDecisionV1;
use crate::ids::ObjectId;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::rl::{ActionSemanticV1 as Action, TargetRefV1};
use crate::rl_session::human_opening_v1::cube_client_state_for;
use crate::rl_session::{FastActorDecisionV1, FastActorSessionV1};
use crate::state::{GameState, ObjectLinkV4, Step, Zone};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::rc::Rc;
use std::sync::Mutex;

mod breach_escape;
mod hand_knowledge;
mod phasing;
mod staged_escape;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const SAHEELI: &str = "Saheeli, Sublime Artificer";
const PASS: &str = "Pass priority";

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap()
}

fn client(actor: PlayerId, state: GameState) -> FastActorSessionV1 {
    let mut opening = HumanOpeningV1::new_cube_limited(
        1,
        2,
        A2_GAME_CAPS,
        [vec![id("Island"); 40], vec![id("Mountain"); 40]],
        actor,
    )
    .unwrap();
    opening.keep().unwrap();
    let mut game = opening.into_session().unwrap();
    game.install_cube_client_position_for_test(state);
    game
}

fn decision(game: &FastActorSessionV1) -> FastActorDecisionV1 {
    match game.current_response() {
        FastActorResponseV1::Decision(d) => d,
        FastActorResponseV1::Terminal(t) => panic!("unexpected stop: {}", t.terminal_reason),
    }
}

/// Select a displayed label, including when the player-facing sort differs
/// from the live row order. A receipt alone does not prove play continued.
fn choose(game: &mut FastActorSessionV1, actor: PlayerId, prefix: &str) -> HumanDecisionV1 {
    choose_matching(game, actor, |_, label| label.starts_with(prefix))
}

fn choose_matching(
    game: &mut FastActorSessionV1,
    actor: PlayerId,
    matches: impl Fn(&HumanDecisionV1, &str) -> bool,
) -> HumanDecisionV1 {
    let d = decision(game);
    let mut projector = HumanDecisionProjectorV1::new_v4(actor.into());
    let prompt = projector.project_current(game, d).unwrap();
    assert!(!crate::flat_policy_v6::in_v9_scope_v1());
    assert_eq!(prompt.actions.len(), d.legal_action_count as usize);
    // Verify the binding separately. Only the displayed menu drives play.
    {
        let _scope = crate::flat_policy_v6::v9_scope_v1();
        let (_, rows, _) = game
            .human_current_decision_input_v4(d, actor.into())
            .unwrap();
        assert_eq!(rows, game.diagnostic_current_action_semantics().unwrap());
    }
    assert!(!crate::flat_policy_v6::in_v9_scope_v1());
    let action = prompt
        .actions
        .iter()
        .find(|a| matches(&prompt, &a.label))
        .unwrap_or_else(|| panic!("no matching label in {:?}", prompt.actions));
    let request = HumanActionRequestV1 {
        prompt_seq: prompt.prompt_seq,
        action_index: action.action_index,
    };
    let receipt = projector.submit(game, request).unwrap();
    assert_eq!(receipt.action_index, action.action_index);
    assert!(!crate::flat_policy_v6::in_v9_scope_v1());
    assert_eq!(decision(game).step, d.step + 1);
    prompt
}

fn enter(state: &mut GameState, actor: PlayerId, name: &str) -> ObjectId {
    let card = put(state, actor, name, Zone::Hand);
    propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Battlefield));
    card
}

#[test]
fn planeswalker_on_either_side_preserves_priority() {
    for actor in SEATS {
        for owner in SEATS {
            let mut state = cube_client_state_for(actor);
            // No artifacts to target with the loyalty ability.
            enter(&mut state, owner, SAHEELI);
            let mut game = client(actor, state);
            let prompt = choose(&mut game, actor, PASS);
            let walkers = prompt.state.public.engine_context.planeswalkers.unwrap();
            assert_eq!(walkers.len(), 1);
            assert_eq!(walkers[0].permanent.controller, owner.into());
            assert_eq!(walkers[0].loyalty, 5);
            choose(&mut game, actor.opponent(), PASS);
        }
    }
}

fn innocence(actor: PlayerId, copies: usize) -> GameState {
    let mut state = cube_client_state_for(actor);
    for _ in 0..copies {
        put(&mut state, actor, "Enduring Innocence", Zone::Battlefield);
    }
    enter(&mut state, actor, "Llanowar Elves");
    let triggers = crate::trigger::collect_and_process(&mut state);
    assert_eq!(triggers.len(), copies);
    state.engine.pending_triggers.extend(triggers);
    state
}

#[test]
fn once_per_turn_trigger_use_is_visible() {
    for actor in SEATS {
        let mut game = client(actor, innocence(actor, 1));
        let prompt = choose(&mut game, actor, PASS);
        let uses = prompt.state.public.engine_context.trigger_uses.unwrap();
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0].source.name, "Enduring Innocence");
        assert_eq!(uses[0].uses, 1);
    }
}

#[test]
fn delirious_channeler_must_attack() {
    for actor in SEATS {
        let mut state = cube_client_state_for(actor);
        put(
            &mut state,
            actor,
            "Dragon's Rage Channeler",
            Zone::Battlefield,
        );
        for name in ["Island", "Lightning Bolt", "Sol Ring", "Birds of Paradise"] {
            put(&mut state, actor, name, Zone::Graveyard);
        }
        assert!(crate::combat_static_rules_v1::requires_successor(&state));
        state.step = Step::DeclareAttackers;
        let mut game = client(actor, state);
        let prompt = choose(&mut game, actor, "Attack with Dragon's Rage Channeler");
        assert_eq!(prompt.actions.len(), 1);
        assert!(game.game_state().engine.combat.attackers_declared);
    }
}

#[test]
fn actor_cannot_target_the_creature_shrouded_by_greaves() {
    for actor in SEATS {
        let mut state = cube_client_state_for(actor);
        let owner = actor.opponent();
        let host = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
        let boots = put(&mut state, owner, "Lightning Greaves", Zone::Battlefield);
        state.objects.get_mut(boots).v4.attached_to = Some(ObjectLinkV4 {
            object: host,
            zone_change_count: state.objects.get(host).zone_change_count,
        });
        state.objects.get_mut(host).attachments.push(boots);
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        let mut game = client(actor, state);
        choose(&mut game, actor, "Begin casting Lightning Bolt");
        let targets = choose(&mut game, actor, "Target opponent with Lightning Bolt");
        assert!(!targets
            .actions
            .iter()
            .any(|a| a.label.contains("Llanowar Elves")));
        assert_eq!(game.game_state().stack.last().unwrap().source, bolt);
    }
}

#[test]
fn attacker_can_choose_the_opposing_planeswalker() {
    for actor in SEATS {
        let mut state = cube_client_state_for(actor);
        let attacker = put(&mut state, actor, "Monastery Swiftspear", Zone::Battlefield);
        let walker = enter(&mut state, actor.opponent(), SAHEELI);
        state.step = Step::DeclareAttackers;
        let mut game = client(actor, state);
        choose(&mut game, actor, "Attack with Monastery Swiftspear");
        let rows = game.diagnostic_current_action_semantics().unwrap();
        assert!(rows.iter().any(|row| matches!(row,
            Action::ChooseAttackTarget { target: TargetRefV1::Object { object }, .. }
            if object.arena_id == walker.0
        )));
        let targets = choose(&mut game, actor, "Attack Saheeli, Sublime Artificer [");
        assert_eq!(targets.actions.len(), 2);
        assert!(targets.actions.iter().any(|a| a
            .label
            .starts_with("Attack opponent with Monastery Swiftspear [")));
        assert_eq!(
            crate::attack_target_v1::attacked_planeswalker(game.game_state(), attacker)
                .unwrap()
                .object,
            walker
        );
        choose(&mut game, actor, PASS);
    }
}

// Start after blocks, before the priority passes that open combat damage.
// Use a non-default split even when both blockers would survive it.
fn play_damage_split(human: PlayerId, attacker: PlayerId, trample: bool) {
    use crate::event::CommittedEvent;
    use crate::state::Target;
    let defender = attacker.opponent();
    let mut state = cube_client_state_for(attacker);
    state.step = Step::DeclareBlockers;
    let (source_name, first_name, interval) = if trample {
        ("Avenging Hunter", "Llanowar Elves", "1 to 3")
    } else {
        ("Myr Enforcer", "Gurmag Angler", "3 to 4")
    };
    let source = put(&mut state, attacker, source_name, Zone::Battlefield);
    let first = put(&mut state, defender, first_name, Zone::Battlefield);
    let mut blockers = vec![first];
    let (other, amount) = if trample {
        (Target::Player(defender), 2)
    } else {
        let second = put(&mut state, defender, "Myr Enforcer", Zone::Battlefield);
        blockers.push(second);
        (Target::Object(second), 1)
    };
    let life = state.players[defender.index()].life;
    let combat = &mut state.engine.combat;
    combat.attackers_declared = true;
    combat.blockers_declared = true;
    combat.attackers.push(source);
    combat.blocked_by.push((source, blockers));
    let mut game = client(human, state);
    choose(&mut game, attacker, PASS);
    choose(&mut game, defender, PASS);
    if human == attacker {
        for damage in [interval, "3"] {
            let prompt = choose_matching(&mut game, human, |_, label| {
                label.starts_with(&format!("Assign {damage} damage from {source_name} ["))
                    && label.contains(&format!("] to {first_name} ["))
            });
            assert_eq!(prompt.actions.len(), 2);
        }
    } else {
        // The client steps the opponent's live indexes without a human
        // projector. Follow the same two halves to assign three damage.
        for index in if trample { [0, 1] } else { [1, 0] } {
            let d = decision(&game);
            assert_eq!(d.acting_player, attacker.into());
            assert_eq!(d.legal_action_count, 2);
            assert!(game
                .diagnostic_current_action_semantics()
                .unwrap()
                .iter()
                .all(|row| matches!(row, Action::ChooseCombatDamageRange { .. })));
            game.step(d.episode_id, d.step, index).unwrap();
        }
    }
    let state = game.game_state();
    let dealt: Vec<_> = state
        .engine
        .event_history
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::Damage {
                source: from,
                target,
                amount,
            } if *from == source => Some((*target, *amount)),
            _ => None,
        })
        .collect();
    assert_eq!(dealt, [(Target::Object(first), 3), (other, amount)]);
    assert_eq!(
        state.players[defender.index()].life,
        life - if trample { 2 } else { 0 }
    );
    // Both players get priority again, including a human defender.
    choose(&mut game, attacker, PASS);
    choose(&mut game, defender, PASS);
}

#[test]
fn double_block_assigns_three_and_one_for_each_seat() {
    for human in SEATS {
        for attacker in SEATS {
            play_damage_split(human, attacker, false);
        }
    }
}

#[test]
fn blocked_trampler_assigns_three_and_two_for_each_seat() {
    for human in SEATS {
        for attacker in SEATS {
            play_damage_split(human, attacker, true);
        }
    }
}

#[test]
fn time_walk_gives_the_caster_the_next_turn() {
    for actor in SEATS {
        let mut state = cube_client_state_for(actor);
        put(&mut state, actor, "Time Walk", Zone::Hand);
        put(&mut state, actor, "Island", Zone::Library);
        state.players[actor.index()].mana_pool[ManaColor::U.pool_index()] = 2;
        let turn = state.turn_key_v1();
        let mut game = client(actor, state);
        choose(&mut game, actor, "Begin casting Time Walk");
        choose(&mut game, actor, PASS);
        choose(&mut game, actor.opponent(), PASS);
        assert!(game.game_state().extra_turn_v1.is_some());
        for _ in 0..32 {
            if game.game_state().turn_key_v1() != turn {
                break;
            }
            let seat = game.game_state().priority_player;
            choose(&mut game, seat, PASS);
        }
        assert_ne!(game.game_state().turn_key_v1(), turn);
        assert_eq!(game.game_state().active_player, actor);
        choose(&mut game, actor, PASS);
    }
}

#[test]
fn eight_triggers_commit_once_in_the_chosen_order() {
    for actor in SEATS {
        let state = innocence(actor, 8);
        let mut expected: Vec<_> = state
            .engine
            .pending_triggers
            .iter()
            .map(|t| t.source)
            .collect();
        expected.reverse();
        let mut game = client(actor, state);
        for count in (1..=8).rev() {
            let rows = game.diagnostic_current_action_semantics().unwrap();
            assert_eq!(rows.len(), count);
            for (index, row) in rows.iter().enumerate() {
                assert!(matches!(row, Action::ChooseTriggerOrderNext {
                    trigger_index, ordered_prefix, ..
                } if *trigger_index == index && ordered_prefix.iter().copied().eq((count..8).rev())));
            }
            let prompt = choose_matching(&mut game, actor, |prompt, label| {
                let pending = &prompt.state.public.engine_context.pending_triggers;
                let source = pending[count - 1].source.as_ref().unwrap();
                label.starts_with(&format!(
                    "Place Enduring Innocence [{}] trigger {count} ",
                    source.handle
                ))
            });
            assert_eq!(prompt.actions.len(), count);
            let progress = format!("next ({} of 8)", 9 - count);
            assert!(prompt
                .actions
                .iter()
                .all(|row| row.label.ends_with(&progress)));
        }
        assert_eq!(game.physical_decision_count(), 1);
        let stack: Vec<_> = game
            .game_state()
            .stack
            .iter()
            .map(|item| item.source)
            .collect();
        assert_eq!(stack, expected);
        choose(&mut game, actor, PASS);
    }
}

#[test]
fn legend_keep_uses_public_battlefield_order() {
    for actor in SEATS {
        let mut state = cube_client_state_for(actor);
        let first = put(
            &mut state,
            actor,
            "Ragavan, Nimble Pilferer",
            Zone::Battlefield,
        );
        let second = put(
            &mut state,
            actor,
            "Ragavan, Nimble Pilferer",
            Zone::Battlefield,
        );
        state.players[actor.index()].battlefield.reverse();
        assert!(crate::legend_rule_v1::stage(&mut state, &[]));
        let mut game = client(actor, state);
        let rows = game.diagnostic_current_action_semantics().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            matches!(&rows[0], Action::ChooseLegendPermanent { keep, .. } if keep.arena_id == second.0)
        );
        // The two identical legends entered the checkpoint in creation
        // order. The second one is first in the reversed battlefield list.
        let prompt = choose_matching(&mut game, actor, |prompt, label| {
            let groups = prompt
                .state
                .public
                .engine_context
                .pending_legend_rule
                .as_ref()
                .unwrap();
            let keep = &groups[0].candidates[1];
            label == format!("Keep Ragavan, Nimble Pilferer [{}]", keep.handle)
        });
        assert_eq!(prompt.actions.len(), 2);
        assert_ne!(prompt.actions[0].label, prompt.actions[1].label);
        assert!(prompt
            .actions
            .iter()
            .all(|a| a.label.starts_with("Keep Ragavan, Nimble Pilferer [")));
        assert_eq!(
            game.game_state().objects.get(second).zone,
            Zone::Battlefield
        );
        assert_eq!(game.game_state().objects.get(first).zone, Zone::Graveyard);
        choose(&mut game, actor, PASS);
    }
}

#[test]
fn granted_swamp_tap_keeps_the_paid_tap_distinct() {
    for actor in SEATS {
        let mut state = cube_client_state_for(actor);
        put(&mut state, actor, "Mana Confluence", Zone::Battlefield);
        put(
            &mut state,
            actor.opponent(),
            "Urborg, Tomb of Yawgmoth",
            Zone::Battlefield,
        );
        let life = state.players[actor.index()].life;
        let mut game = client(actor, state);
        let prompt = choose_matching(&mut game, actor, |_, label| {
            label.starts_with("Tap Mana Confluence [")
                && label.ends_with("for {B} with its land type ability")
                && !label.contains("pay 1 life")
        });
        let handle = &prompt.state.public.battlefield[actor.index()][0]
            .stable
            .handle;
        let paid = format!("Tap Mana Confluence [{handle}] and pay 1 life: add 1 {{B}}");
        assert!(
            prompt.actions.iter().any(|a| a.label == paid),
            "expected {paid:?} among {:?}",
            prompt.actions
        );
        let player = &game.game_state().players[actor.index()];
        assert_eq!(player.life, life);
        assert_eq!(player.mana_pool[ManaColor::B.pool_index()], 1);
    }
}

fn bolt_the_witch(actor: PlayerId, mut state: GameState) -> FastActorSessionV1 {
    put(
        &mut state,
        actor.opponent(),
        "Sedgemoor Witch",
        Zone::Battlefield,
    );
    put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    let mut game = client(actor, state);
    choose(&mut game, actor, "Begin casting Lightning Bolt");
    choose(&mut game, actor, "Target Sedgemoor Witch");
    game
}

#[test]
fn fetchland_search_submits_the_displayed_card() {
    for actor in SEATS {
        let mut state = cube_client_state_for(actor);
        put(&mut state, actor, "Polluted Delta", Zone::Battlefield);
        let other = put(&mut state, actor, "Island", Zone::Library);
        let known = put(&mut state, actor, "Island", Zone::Library);
        put(&mut state, actor, "Ancient Tomb", Zone::Library);
        state.reveal_library_position(actor, actor, 1);
        // With life-payment Ward on the stack, V9 puts the known copy
        // first even though the frozen tie break would put it second.
        let mut game = bolt_the_witch(actor, state);
        choose(&mut game, actor, "Activate Polluted Delta");
        choose(&mut game, actor, PASS);
        choose(&mut game, actor.opponent(), PASS);
        let live = game.diagnostic_current_action_semantics().unwrap();
        assert!(matches!(&live[0], Action::ChooseEffectTarget {
            target: TargetRefV1::Object { object }, ..
        } if object.arena_id == known.0));
        let search = choose_matching(&mut game, actor, |prompt, label| {
            let handle = &prompt.state.known_library_cards[actor.index()][0]
                .card
                .stable
                .handle;
            label.starts_with(&format!("Find Island [{handle}]"))
        });
        assert_eq!(search.actions.len(), 3);
        assert!(!serde_json::to_string(&search)
            .unwrap()
            .contains("Ancient Tomb"));
        assert_eq!(game.game_state().objects.get(other).zone, Zone::Library);
        assert_eq!(game.game_state().objects.get(known).zone, Zone::Battlefield);
        let next = choose(&mut game, actor, "Tap Island");
        assert!(next.state.extensions.decision_local_library.is_none());
        assert_eq!(
            game.game_state().players[actor.index()].mana_pool[ManaColor::U.pool_index()],
            1
        );
    }
}

#[test]
fn queued_life_ward_allows_both_priority_passes() {
    for actor in SEATS {
        let mut game = bolt_the_witch(actor, cube_client_state_for(actor));
        let d = decision(&game);
        // The unscoped negative control must still refuse life Ward.
        assert!(!crate::flat_policy_v6::in_v9_scope_v1());
        assert!(game
            .human_current_decision_input_v4(d, actor.into())
            .is_err());
        choose(&mut game, actor, PASS);
        choose(&mut game, actor.opponent(), PASS);
        assert!(game.game_state().engine.pending_effect.is_some());
    }
}

#[test]
fn london_bottom_is_known_only_to_the_mulliganing_seat() {
    for human in SEATS {
        let mut opening = HumanOpeningV1::new_cube_limited(
            1,
            2,
            A2_GAME_CAPS,
            [vec![id("Island"); 40], vec![id("Mountain"); 40]],
            human,
        )
        .unwrap();
        opening.mulligan().unwrap();
        opening.keep().unwrap();
        let bottom = opening.view().hand[2].name.clone();
        opening.bottom(&[2]).unwrap();
        let mut game = opening.into_session().unwrap();
        assert!(game.game_state().engine.combat.foundations_v1.is_some());
        assert!(game.game_state().public_shroud_v1);
        // The Cube opener always puts P0 on the play. Both seats receive
        // and submit their first prompt without replacing the dealt state.
        for seat in SEATS {
            let prompt = choose(&mut game, seat, PASS);
            let known = &prompt.state.known_library_cards;
            assert!(known[human.opponent().index()].is_empty());
            let own = &known[human.index()];
            if seat == human {
                assert_eq!(prompt.state.own_hand.len(), 6);
                assert_eq!(own.len(), 1);
                assert_eq!(own[0].card.stable.name, bottom);
                assert_eq!(
                    own[0].position as usize + 1,
                    prompt.state.public.library_counts[human.index()]
                );
            } else {
                assert!(own.is_empty());
                assert!(!serde_json::to_string(&prompt).unwrap().contains(&bottom));
            }
        }
    }
}

#[test]
fn ordinary_opening_keeps_the_v3_binding() {
    for actor in SEATS {
        let mut opening = HumanOpeningV1::new(
            1,
            2,
            256,
            8192,
            ["A".into(), "B".into()],
            [vec![id("Island"); 60], vec![id("Mountain"); 60]],
            actor,
            actor,
        )
        .unwrap();
        opening.keep().unwrap();
        let mut game = opening.into_session().unwrap();
        let d = decision(&game);
        assert!(!game.is_cube_v1());
        assert!(game.game_state().engine.combat.foundations_v1.is_none());
        assert!(!game.game_state().public_shroud_v1);
        assert!(!game.game_state().hand_knowledge_by_name_v2);
        let reference = FastActorSessionV1::reset_with_explicit_decks_and_limits_flat_action_v3_environment_v2_with_starting_player_v1(
            1, 2, 256, 8192, ["A".into(), "B".into()],
            [vec![id("Island"); 60], vec![id("Mountain"); 60]], actor,
        ).unwrap();
        let mut expected = reference.game_state().clone();
        // Only the older reset counts the seven pregame draws.
        for player in &mut expected.players {
            assert_eq!(player.draws_this_turn, 7);
            player.draws_this_turn = 0;
        }
        assert_eq!(
            serde_json::to_vec(game.game_state()).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        let mut projector = HumanDecisionProjectorV1::new(actor.into());
        let prompt = projector.project_current(&game, d).unwrap();
        let request = HumanActionRequestV1 {
            prompt_seq: prompt.prompt_seq,
            action_index: 0,
        };
        projector.submit(&mut game, request).unwrap();
        assert_eq!(game.policy_step_count(), d.step + 1);
    }
}

const PRIVATE: &str = "Worldspine Wurm";

struct Commands(Rc<RefCell<VecDeque<u8>>>);

impl Read for Commands {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.borrow_mut().read(bytes)
    }
}

#[derive(Default)]
struct Player {
    line: Vec<u8>,
    commands: Rc<RefCell<VecDeque<u8>>>,
    saw_walker: bool,
    saw_walk: bool,
    at_upkeep: bool,
    upkeeps: Vec<Value>,
    natural: bool,
}

impl Player {
    fn action(&mut self, decision: &Value) -> Value {
        let state = &decision["state"];
        for cards in state["known_library_cards"].as_array().unwrap() {
            assert_eq!(cards, &json!([]));
        }
        assert_eq!(state["known_hand_cards"], json!([[], []]));
        assert!(state["extensions"]["decision_local_library"].is_null());
        let public = &state["public"];
        let upkeep = public["phase"] == "upkeep";
        if upkeep && !self.at_upkeep {
            self.upkeeps.push(public["active_player"].clone());
        }
        self.at_upkeep = upkeep;
        self.saw_walker |=
            public["engine_context"]["planeswalkers"][0]["permanent"]["name"] == SAHEELI;
        self.saw_walk |= public["graveyards"].as_array().unwrap().iter().any(|yard| {
            yard.as_array()
                .unwrap()
                .iter()
                .any(|card| card["stable"]["name"] == "Time Walk")
        });

        let actions = decision["actions"].as_array().unwrap();
        for prefix in [
            "Play Ancient Tomb [",
            "Begin casting Black Lotus [",
            "Tap and sacrifice Black Lotus [",
            "Begin casting Saheeli, Sublime Artificer [",
            "Begin casting Time Walk [",
            "Tap Ancient Tomb [",
            PASS,
        ] {
            if let Some(action) = actions.iter().find(|action| {
                let label = action["label"].as_str().unwrap();
                label.starts_with(prefix)
                    && (!prefix.starts_with("Tap and sacrifice") || label.contains("{U}"))
            }) {
                return action["action_index"].clone();
            }
        }
        panic!("unexpected labels: {actions:?}");
    }
}

impl Write for Player {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.line.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let line = std::str::from_utf8(&self.line).unwrap();
        assert!(!line.contains(PRIVATE));
        assert!(!line.contains("opponent-only text"));
        let frame: Value = serde_json::from_str(line)?;
        self.line.clear();
        let view = &frame["view"];
        let mut command = match frame["event"].as_str().unwrap() {
            "opening" => json!({"kind":"keep"}),
            "decision" => json!({"kind":"action", "action_index":self.action(&view["decision"])}),
            "game_result" => {
                self.natural = view["reason"] == "natural";
                return Ok(());
            }
            _ => panic!("unexpected client frame: {frame}"),
        };
        command["episode"] = view["episode"].clone();
        command["prompt_seq"] = view["prompt_seq"].clone();
        writeln!(self.commands.borrow_mut(), "{command}")
    }
}

/// The opening has Black Lotus and the spell. Sacrificing Lotus leaves
/// Saheeli no artifact to target. Ten Ancient Tomb taps end the game on
/// the player's fourth turn, independent of how the stand-in taps lands.
fn full_game(actor: PlayerId, spell: &str) -> Player {
    let seed = if actor == PlayerId::P0 { 21720 } else { 19425 };
    let mut cards = [id("Ancient Tomb"); 40];
    cards[0] = id("Black Lotus");
    cards[1] = id(spell);
    let mut other = [id("Mountain"); 40];
    other[0] = id(PRIVATE);
    let decks = [canonical_deck(&cards), canonical_deck(&other)];
    let seats = [&decks[actor.index()], &decks[actor.opponent().index()]];
    // Prove the private sentinel was actually dealt to the stand-in.
    let opponent = HumanOpeningV1::new_cube_limited(
        1,
        seed,
        A2_GAME_CAPS,
        seats.map(Deck::card_ids),
        actor.opponent(),
    )
    .unwrap();
    assert!(opponent.view().hand.iter().any(|card| card.name == PRIVATE));
    let text = LocalCardText(BTreeMap::from([(id(PRIVATE), "opponent-only text".into())]));
    let dir = test_directory();
    let journal = PodJournal(Mutex::new(File::create(dir.join("private.jsonl")).unwrap()));
    let mut player = Player::default();
    let result = serve_uniform_human_game(
        HumanGameConfig {
            episode: 1,
            environment_seed: seed,
            action_seed: 3,
            human_seat: actor.into(),
            caps: A2_GAME_CAPS,
        },
        seats,
        &text,
        &journal,
        BufReader::new(Commands(Rc::clone(&player.commands))),
        &mut player,
    );
    drop(journal);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        result.unwrap(),
        HumanGameResult::Win {
            winner: actor.opponent().into()
        }
    );
    assert!(player.natural);
    assert!(!crate::flat_policy_v6::in_v9_scope_v1());
    player
}

#[test]
fn saheeli_game_ends_naturally_with_private_hands() {
    for actor in SEATS {
        assert!(full_game(actor, SAHEELI).saw_walker);
    }
}

#[test]
fn time_walk_game_ends_naturally_with_private_hands() {
    for actor in SEATS {
        let player = full_game(actor, "Time Walk");
        assert!(player.saw_walk);
        let seat = json!(PlayerSeatV1::from(actor));
        assert!(player
            .upkeeps
            .windows(2)
            .any(|pair| pair[0] == seat && pair[1] == seat));
    }
}
