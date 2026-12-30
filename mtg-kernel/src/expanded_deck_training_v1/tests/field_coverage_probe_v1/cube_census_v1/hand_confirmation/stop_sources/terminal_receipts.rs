//! These receipts cover only the rebuilt Bolt positions. Deck metadata comes from the templates.

use super::*;
use crate::rl::{TerminalClassificationV1, TerminalOutcomeV1, TerminalSafeCodeV2};
use crate::rl_session::{FastActorDecisionKindV1, RlSessionTerminalV1, RL_SESSION_SCHEMA_VERSION};

#[derive(Clone)]
struct Receipt {
    reset_seed: u64,
    starter: PlayerId,
    draw_seed: u64,
    confirmed: Vec<Choice>,
    pending: Option<Choice>,
    terminal: Option<RlSessionTerminalV1>,
}

impl Receipt {
    // Observe the raw step separately. Only a delivered reply can confirm the last choice.
    fn finish(
        &mut self,
        game: &mut FastActorSessionV1,
        deliver: fn(RlSessionTerminalV1) -> Option<RlSessionTerminalV1>,
    ) -> RlSessionTerminalV1 {
        let pick = self.pending.as_ref().unwrap();
        let d = pick.prompt;
        assert_eq!(decision(game), d);
        assert_eq!(game.actor_visible_semantics_v9().unwrap(), pick.menu);
        assert_eq!(self.confirmed.len() as u64, d.step);
        assert!(self.terminal.is_none());
        let reply = game.step(d.episode_id, d.step, pick.ordinal).unwrap();
        assert_eq!(game.current_response(), reply);
        let FastActorResponseV1::Terminal(raw) = reply else {
            panic!("expected a terminal step");
        };
        assert_eq!(game.policy_step_count(), raw.policy_step_count);
        assert_eq!(game.physical_decision_count(), raw.physical_decision_count);
        if let Some(t) = deliver(raw.clone()) {
            self.confirmed.push(self.pending.take().unwrap());
            self.terminal = Some(t);
        }
        raw
    }
}

#[test]
fn issue1342_uniform_terminal_receipts() {
    let mut base = flat_v9_policy();
    let pool = fixture_pool();
    let templates = prepare(&pool, &predeal(&pool), &base).unwrap();
    assert_eq!(templates.len(), 2);
    let mut expected = Vec::new();
    let mut results = Vec::new();
    for (index, (reset_seed, template)) in templates.into_iter().enumerate() {
        let (seed, actor) = [(u64::MAX, PlayerId::P1), (0, PlayerId::P0)][index];
        assert_eq!(
            (reset_seed, template.game_state().starting_player),
            (seed, actor)
        );
        let other = actor.opponent();
        let caster = PlayerSeatV1::from(actor);
        let defender = PlayerSeatV1::from(other);
        let mut state = ready_state_for(actor);
        state.enable_hand_knowledge_by_name_v2();
        state.players[other.index()].life = 3;
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        let land = put(&mut state, actor, "Island", Zone::Hand);
        let goblin = put(&mut state, other, "Goblin Bushwhacker", Zone::Battlefield);
        crate::flat_v9_history_v1::enable_v1(&mut state);
        let mut game = template.rebuilt_with_state_v1(state, &Default::default());
        let spell = card_ref(game.game_state(), bolt).unwrap();
        let opening = [
            Row::CastSpell {
                actor: caster,
                source: spell.clone(),
            },
            Row::PlayLand {
                actor: caster,
                source: card_ref(game.game_state(), land).unwrap(),
            },
            Row::Pass { actor: caster },
        ];
        assert_eq!(game.actor_visible_semantics_v9().unwrap(), opening);

        // Fix both stream inputs on this menu before taking any step.
        let scores = base.score_fast_session_v1(&game).unwrap();
        let mut sampler = WideCategoricalScratchV1::default();
        let (draw_seed, sample) = (0..512_u64)
            .find_map(|s| {
                let mut words = SplitMix64::seed(s ^ UNIFORM_STREAM);
                let choices = [words.next_u64() % 3, words.next_u64() % 3];
                if choices != [0, other.index() as u64] {
                    return None;
                }
                let mut paired = SplitMix64::seed(paired_policy_seeds_v1(s)[actor.index()]);
                let i = sampler.sample(&scores.logits, paired.next_u64()).unwrap();
                (i != 0).then_some((s, i as u32))
            })
            .expect("cast Bolt uniformly while the scored policy chooses another row");
        let mut draws = Draws::new(&base, draw_seed);
        let mut words = SplitMix64::seed(draw_seed ^ 0x756e_6966_6f72_6d00);
        let mut pair = SplitMix64::seed(draw_seed ^ 0x5041_4952_504f_4c31);
        let mut actors = [pair.next_u64(), pair.next_u64()].map(SplitMix64::seed);
        let mut next = |draws: &mut Draws, game: &FastActorSessionV1, step, player: PlayerId| {
            let width = if step < 2 { 3 } else { 1 };
            let pick = draws.select(game).unwrap();
            assert_eq!(
                pick.prompt,
                FastActorDecisionV1 {
                    episode_id: 1,
                    step,
                    environment_revision: step,
                    physical_decision_id: step,
                    substep_index: 0,
                    substep_count: 1,
                    acting_player: player.into(),
                    decision_kind: FastActorDecisionKindV1::Surface,
                    legal_action_count: width,
                }
            );
            let word = words.next_u64();
            assert_eq!(pick.word, word);
            assert_eq!(u64::from(pick.ordinal), word % u64::from(width));
            assert_eq!(draws.uniform, words);
            actors[player.index()].next_u64();
            assert_eq!(draws.actors, actors);
            pick
        };
        let mut receipt = Receipt {
            reset_seed,
            starter: game.game_state().starting_player,
            draw_seed,
            confirmed: Vec::new(),
            pending: None,
            terminal: None,
        };
        let play = next(&mut draws, &game, 0, actor);
        assert_eq!(play.menu, opening);
        assert_eq!((play.sampled, play.ordinal), (sample, 0));
        assert_eq!(play.source, Some(spell.card_db_id));
        play.apply(&mut game, 0, &mut receipt.confirmed).unwrap();

        let aim = next(&mut draws, &game, 1, actor);
        let source = card_ref(game.game_state(), bolt).unwrap();
        let object = card_ref(game.game_state(), goblin).unwrap();
        assert_eq!(
            aim.menu,
            [
                TargetRefV1::Player {
                    player: PlayerSeatV1::P0,
                },
                TargetRefV1::Player {
                    player: PlayerSeatV1::P1,
                },
                TargetRefV1::Object { object },
            ]
            .map(|target| Row::ChooseTarget {
                actor: caster,
                source: source.clone(),
                remaining: 1,
                target,
            })
        );
        assert_eq!(aim.ordinal as usize, other.index());
        assert_eq!(aim.source, play.source);
        let (rows, refs) = draws.policy.last_scored_actions_for_test_v1();
        assert_eq!(
            rows[aim.ordinal as usize].kind,
            FlatScorerActionKindV2::ChooseTarget
        );
        let tokens: Vec<_> = refs
            .iter()
            .filter(|r| r.action_index == aim.ordinal)
            .map(|r| (r.projection_role_id, r.card_token))
            .collect();
        let spell_token = u32::from(spell.card_db_id) + 1;
        assert_eq!(tokens, [(role(FlatActionRefRoleV1::Source), spell_token)]);
        aim.apply(&mut game, 1, &mut receipt.confirmed).unwrap();
        let top = game.game_state().stack.last().unwrap();
        assert_eq!(top.source, bolt);
        assert_eq!(top.targets, [Target::Player(other)]);

        let pass = next(&mut draws, &game, 2, actor);
        assert_eq!(pass.menu, [Row::Pass { actor: caster }]);
        assert_eq!(pass.source, None);
        let mut cap_game = game.clone();
        // Two steps are confirmed. Admit the caster's pass and cap the next prompt.
        cap_game.fixture_policy_headroom_v4(1);
        let mut capped = receipt.clone();
        capped.pending = Some(pass.clone());
        let cut = capped.finish(&mut cap_game, Some);
        pass.apply(&mut game, 2, &mut receipt.confirmed).unwrap();
        assert_eq!(capped.confirmed, receipt.confirmed);
        assert!(capped.pending.is_none());
        assert_eq!(capped.terminal.as_ref(), Some(&cut));
        for branch in [&cap_game, &game] {
            assert_eq!(branch.game_state().players[other.index()].life, 3);
            assert_eq!(branch.game_state().stack.len(), 1);
        }

        let last = next(&mut draws, &game, 3, other);
        assert_eq!(last.menu, [Row::Pass { actor: defender }]);
        assert_eq!(last.source, None);
        receipt.pending = Some(last.clone());
        let mut lost = receipt.clone();
        let observed = lost.finish(&mut game.clone(), |_| None);
        assert_eq!(lost.confirmed, receipt.confirmed);
        assert_eq!(lost.pending.as_ref(), Some(&last));
        assert!(lost.terminal.is_none());
        let win = receipt.finish(&mut game, Some);
        assert_eq!(observed, win);
        assert!(game.game_state().stack.is_empty());
        assert!(game.game_state().players.iter().all(|p| !p.drew_from_empty));
        let loser = &game.game_state().players[other.index()];
        assert_eq!(loser.life, 0);
        assert!(loser.has_lost);
        assert!(!game.game_state().players[actor.index()].has_lost);

        let (outcome, reward) = match caster {
            PlayerSeatV1::P0 => (TerminalOutcomeV1::P0Win, [1, -1]),
            PlayerSeatV1::P1 => (TerminalOutcomeV1::P1Win, [-1, 1]),
        };
        let wanted = RlSessionTerminalV1 {
            schema_version: RL_SESSION_SCHEMA_VERSION,
            deck_ids: template.deck_ids_v1().clone(),
            deck_hashes: template.native_full_trajectory_deck_hashes_v1(),
            episode_id: 1,
            terminal_outcome: outcome,
            terminal_classification: TerminalClassificationV1::Natural,
            terminal_code: TerminalSafeCodeV2::NaturalGameOver,
            winner: Some(caster),
            terminal_reward: reward,
            terminal_reason: "game_over".into(),
            policy_step_count: 4,
            physical_decision_count: 4,
        };
        assert_eq!(win, wanted);
        assert_eq!(
            cut,
            RlSessionTerminalV1 {
                terminal_outcome: TerminalOutcomeV1::Truncated,
                terminal_classification: TerminalClassificationV1::Truncated,
                terminal_code: TerminalSafeCodeV2::DecisionCap,
                winner: None,
                terminal_reward: [0, 0],
                terminal_reason: "policy_step_cap_reached:3".into(),
                policy_step_count: 3,
                physical_decision_count: 3,
                ..wanted.clone()
            }
        );
        expected.push(((seed, actor, draw_seed), [play, aim, pass, last], wanted));
        results.push([receipt, capped, lost]);
    }

    // Both episodes are numbered 1. Require a complete response in each original slot.
    let complete = |rows: &[&Receipt]| {
        rows.len() == expected.len()
            && rows
                .iter()
                .zip(&expected)
                .all(|(r, (slot, picks, terminal))| {
                    (r.reset_seed, r.starter, r.draw_seed) == *slot
                        && r.confirmed.as_slice() == picks.as_slice()
                        && r.pending.is_none()
                        && r.terminal.as_ref() == Some(terminal)
                })
    };
    let [[a, cap_a, lost_a], [b, cap_b, lost_b]] = results.as_slice() else {
        panic!("expected both starters");
    };
    assert!(complete(&[a, b]));
    assert!(!complete(&[a]));
    assert!(!complete(&[a, a]));
    assert!(!complete(&[a, b, b]));
    assert!(!complete(&[b, a]));
    for pair in [[cap_a, b], [lost_a, b], [a, cap_b], [a, lost_b]] {
        assert!(!complete(&pair));
    }
    let mut changed = b.clone();
    changed.confirmed = a.confirmed.clone();
    assert!(!complete(&[a, &changed]));
    changed = b.clone();
    changed.terminal = None;
    assert!(!complete(&[a, &changed]));
    changed.terminal = cap_b.terminal.clone();
    assert!(!complete(&[a, &changed]));
    changed = lost_b.clone();
    changed.terminal = b.terminal.clone();
    assert!(!complete(&[a, &changed]));
    changed = b.clone();
    changed.reset_seed = a.reset_seed;
    assert!(!complete(&[a, &changed]));
    changed = b.clone();
    changed.starter = a.starter;
    assert!(!complete(&[a, &changed]));
    changed = b.clone();
    changed.draw_seed ^= 1;
    assert!(!complete(&[a, &changed]));
}
