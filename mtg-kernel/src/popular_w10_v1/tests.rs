//! Start at the grant's resolution boundary. W01 exercises activation and
//! payment. These tests drive the actual declaration and trigger checkpoints.
use super::*;
use crate::engine::{self, Action, Decision};
use crate::policy_observation_v6::tests::put;
use crate::state::Zone;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn game(player: PlayerId) -> GameState {
    let deck = [card_id_by_name("Plains").unwrap(); 12];
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &deck,
        &deck,
        crate::rl::card_name,
        1178,
        player,
    );
    state.step = Step::Main1;
    state
}

fn source(state: &mut GameState, player: PlayerId) -> ExecCtx {
    let land = put(state, player, "Dalkovan Encampment", Zone::Battlefield);
    let mut ctx = ExecCtx::no_targets(land, player);
    ctx.ability_source_contract = Some(AbilitySourceContractV4::capture(state, land));
    ctx
}

fn arm(ctx: &ExecCtx, state: &mut GameState) {
    arm_attack_tokens(ctx, state, AttackTokensV1::TwoRedWarriors);
}

fn until(state: &mut GameState, stop: impl Fn(&GameState, &Decision) -> bool) -> Decision {
    for _ in 0..96 {
        let decision = engine::advance_until_decision(state);
        if stop(state, &decision) {
            return decision;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            other => panic!("unexpected decision at {:?}: {other:?}", state.step),
        };
        engine::step(state, action).unwrap();
    }
    panic!("did not reach decision, last step {:?}", state.step);
}

fn priority(state: &mut GameState, step: Step, stack: usize) {
    until(state, |s, d| {
        s.step == step && s.stack.len() == stack && matches!(d, Decision::CastSpellOrPass { .. })
    });
}

fn declare(state: &mut GameState, attackers: Vec<ObjectId>) {
    until(state, |_, d| matches!(d, Decision::DeclareAttackers { .. }));
    engine::step(state, Action::DeclareAttackers(attackers)).unwrap();
}

fn groups(state: &GameState) -> &[MobilizedV1] {
    &state.eternal_v1.as_ref().unwrap().e5b.mobilized
}

fn sacrifices(state: &GameState) -> Vec<ObjectId> {
    state
        .engine
        .event_history
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::Sacrificed { object, .. } => Some(*object),
            _ => None,
        })
        .collect()
}

#[test]
fn each_grant_triggers_once_per_attack_even_with_vigilance_and_a_departed_source() {
    for player in [P0, P1] {
        let mut state = game(player);
        let samurai = put(&mut state, player, "Samurai Token", Zone::Battlefield);
        state.objects.get_mut(samurai).v4.is_token = true;
        let second = put(&mut state, player, "Wild Mongrel", Zone::Battlefield);
        let ctx = source(&mut state, player);
        let opponent_grant = source(&mut state, player.opponent());
        arm(&ctx, &mut state);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(ctx.source, Zone::Graveyard),
        );
        // A second activation was still on the stack as the land left.
        arm(&ctx, &mut state);
        arm(&opponent_grant, &mut state);
        state.eternal_v1.as_mut().unwrap().c9a.extra_combat_phases = 1;
        for (index, declared) in [vec![samurai], vec![samurai, second]]
            .into_iter()
            .enumerate()
        {
            declare(&mut state, declared.clone());
            priority(&mut state, Step::DeclareAttackers, 2);
            assert!(state.stack.iter().all(|item| item.controller == player
                && item.v4.ability_source_contract == ctx.ability_source_contract));
            priority(&mut state, Step::DeclareAttackers, 0);
            assert!(!state.objects.get(samurai).tapped);
            assert_eq!(groups(&state).len(), 2 * (index + 1));
            assert_eq!(state.engine.combat.attackers.len(), declared.len() + 4);
            for group in &groups(&state)[2 * index..] {
                assert_eq!(group.tokens.len(), 2);
                for token in &group.tokens {
                    let live = state.objects.get(token.object);
                    assert!(live.tapped && live.summoning_sick && live.v4.is_token);
                    assert_eq!(live.controller, player);
                    assert!(state.engine.combat.attackers.contains(&token.object));
                }
            }
        }
        let declarations = state
            .engine
            .event_history
            .iter()
            .filter(|event| matches!(event, CommittedEvent::DeclaredAttacker { .. }))
            .count();
        assert_eq!(declarations, 3, "entrants were never declared");
        priority(&mut state, Step::End, 4);
        assert!(groups(&state).is_empty());
        assert!(sacrifices(&state).is_empty(), "sacrifices use the stack");
        priority(&mut state, Step::End, 0);
        assert_eq!(sacrifices(&state).len(), 8);
    }
}

#[test]
fn an_empty_declaration_does_not_fire_and_off_turn_grants_expire() {
    let mut state = game(P0);
    put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    let enemy = put(&mut state, P1, "Wild Mongrel", Zone::Battlefield);
    for player in [P0, P1] {
        let ctx = source(&mut state, player);
        arm(&ctx, &mut state);
    }
    declare(&mut state, Vec::new());
    priority(&mut state, Step::Main2, 0);
    assert!(groups(&state).is_empty());
    declare(&mut state, vec![enemy]);
    assert!(state.eternal_v1.as_ref().unwrap().popular_w10.is_empty());
    priority(&mut state, Step::Main2, 0);
    assert!(groups(&state).is_empty());
    assert_eq!(state.players[P0.index()].life, 18);
}

#[test]
fn doubled_batch_chooses_each_defender_and_sacrifices_only_survivors_still_controlled() {
    let mut state = game(P0);
    let ctx = source(&mut state, P0);
    arm(&ctx, &mut state);
    let other = put(&mut state, P0, "Warrior Token", Zone::Battlefield);
    state.objects.get_mut(other).v4.is_token = true;
    let attacker = put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    let elspeth = put(&mut state, P0, "Elspeth, Storm Slayer", Zone::Hand);
    let jace = put(&mut state, P1, "Jace, the Mind Sculptor", Zone::Hand);
    for walker in [elspeth, jace] {
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(walker, Zone::Battlefield),
        );
    }
    declare(&mut state, vec![attacker]);
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseAttackTarget { .. }
    ));
    engine::step(&mut state, Action::ChooseAttackTarget(Target::Player(P1))).unwrap();
    priority(&mut state, Step::DeclareAttackers, 1);
    let player = Target::Player(P1);
    let walker = Target::Object(jace);
    for defender in [walker, player, walker, player] {
        let decision = until(&mut state, |_, d| {
            matches!(d, Decision::ChooseEffectTargets { .. })
        });
        assert!(matches!(decision, Decision::ChooseEffectTargets {
            player: P0, min_targets: 1, max_targets: 1, legal_targets, ..
        } if legal_targets == [player, walker]));
        assert!(groups(&state).is_empty());
        assert_eq!(state.engine.combat.attackers, [attacker]);
        engine::step(&mut state, Action::ChooseEffectTarget(defender)).unwrap();
    }
    priority(&mut state, Step::DeclareAttackers, 0);
    assert_eq!(groups(&state).len(), 1);
    let tokens = groups(&state)[0].tokens.clone();
    assert_eq!(tokens.len(), 4);
    for (i, token) in tokens.iter().enumerate() {
        assert!(state.objects.get(token.object).tapped);
        assert!(state.engine.combat.attackers.contains(&token.object));
        assert_eq!(
            crate::attack_target_v1::attacked_planeswalker(&state, token.object)
                .map(|link| link.object),
            (i % 2 == 0).then_some(jace)
        );
    }
    priority(&mut state, Step::End, 1);
    assert_eq!(state.players[P1.index()].life, 16);
    assert_eq!(crate::planeswalker_v1::loyalty(&state, jace), Some(1));
    assert!(sacrifices(&state).is_empty());
    // Respond after the single sacrifice trigger is on the stack.
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(tokens[0].object, Zone::Exile),
    );
    crate::standard_cards_v1::gain_control(&mut state, tokens[1].object, P1);
    priority(&mut state, Step::End, 0);
    assert_eq!(sacrifices(&state), [tokens[2].object, tokens[3].object]);
    assert!(state.players[P1.index()]
        .battlefield
        .contains(&tokens[1].object));
    assert!(state.players[P0.index()].battlefield.contains(&other));
}

#[test]
fn a_group_created_after_the_end_step_began_waits_for_the_opponents_end_step() {
    let mut state = game(P0);
    let ctx = source(&mut state, P0);
    put(&mut state, P0, "Wild Mongrel", Zone::Battlefield);
    declare(&mut state, Vec::new());
    priority(&mut state, Step::End, 0);
    execute(
        &OpV1::CreateAttackTokens(AttackTokensV1::TwoRedWarriors),
        &ctx,
        &mut state,
    );
    assert_eq!(groups(&state).len(), 1);
    assert!(state.engine.combat.attackers.is_empty());
    priority(&mut state, Step::Main1, 0);
    assert_eq!(state.active_player, P1);
    assert_eq!(groups(&state).len(), 1);
    assert!(sacrifices(&state).is_empty());
    declare(&mut state, Vec::new());
    priority(&mut state, Step::End, 1);
    assert_eq!(state.stack[0].controller, P0);
    priority(&mut state, Step::End, 0);
    assert_eq!(sacrifices(&state).len(), 2);
}
