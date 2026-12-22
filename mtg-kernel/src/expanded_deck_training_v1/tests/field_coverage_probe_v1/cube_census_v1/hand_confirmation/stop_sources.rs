//! A menu, a selection and a confirmed step are separate observations.

use super::*;
use crate::fast_sampler::WideCategoricalScratchV1;
use crate::flat_policy_v2::{
    flat_action_ref_projection_role_id_v2 as role, FlatDecisionErrorV2, FlatScorerActionKindV2,
};
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::rl::{card_ref, ActionSemanticV1 as Row, TargetRefV1};
use crate::rl_session::{
    action_source_card_db_id_v1, FlatActionDecisionSliceErrorV1 as ActionError, FlatActionRefRoleV1,
};
use crate::state::{Target, Zone};

mod frozen_triggers;
mod terminal_receipts;

fn decision(game: &FastActorSessionV1) -> FastActorDecisionV1 {
    let FastActorResponseV1::Decision(d) = game.current_response() else {
        panic!("expected a live prompt");
    };
    d
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Choice {
    prompt: FastActorDecisionV1,
    menu: Vec<Row>,
    sampled: u32,
    word: u64,
    ordinal: u32,
    source: Option<u16>,
}

impl Choice {
    fn selected(&self) -> &Row {
        &self.menu[self.ordinal as usize]
    }

    fn apply(
        &self,
        game: &mut FastActorSessionV1,
        step: u64,
        confirmed: &mut Vec<Self>,
    ) -> Result<(), RlSessionError> {
        let d = self.prompt;
        assert_eq!(decision(game), d);
        assert_eq!(game.actor_visible_semantics_v9().unwrap(), self.menu);
        assert_eq!(game.physical_decision_count(), d.physical_decision_id);
        game.step(d.episode_id, step, self.ordinal)?;
        assert_eq!(game.policy_step_count(), d.step + 1);
        assert_eq!(
            game.physical_decision_count(),
            d.physical_decision_id + u64::from(d.substep_index + 1 == d.substep_count)
        );
        confirmed.push(self.clone());
        Ok(())
    }
}

struct Draws {
    policy: FrozenPlayPolicyV1,
    actors: [SplitMix64; 2],
    uniform: SplitMix64,
}

impl Draws {
    fn new(base: &FrozenPlayPolicyV1, seed: u64) -> Self {
        let mut policy = base.fork_for_collection_v3().unwrap();
        let seeds = paired_policy_seeds_v1(seed);
        policy.reset_sampling_v1(seeds);
        assert!(policy.uniform_selection_counts_v1().is_none());
        Self {
            policy,
            actors: seeds.map(SplitMix64::seed),
            uniform: SplitMix64::seed(seed ^ UNIFORM_STREAM),
        }
    }

    fn select(&mut self, game: &FastActorSessionV1) -> Result<Choice, SelectionErrorV1> {
        let d = decision(game);
        let menu = game.actor_visible_semantics_v9().unwrap();
        assert_eq!(menu.len(), d.legal_action_count as usize);
        // These prompts have no hidden trigger sources.
        let (_, offers) = game.current_origin_and_candidates_v9().unwrap();
        assert!(offers.iter().map(|o| &o.semantic).eq(&menu));
        let (sampled, scores) = self.policy.select_training_offset_typed_v4(game, None)?;
        assert_eq!(decision(game), d);
        assert_eq!(scores.logits.len(), menu.len());
        let actor_word = self.actors[usize::from(seat(d.acting_player))].next_u64();
        let reference = WideCategoricalScratchV1::default()
            .sample(&scores.logits, actor_word)
            .unwrap();
        assert_eq!(sampled as usize, reference);
        assert_eq!(
            self.policy.sampling_stream_snapshot_for_test_v1(),
            serde_json::to_vec(&self.actors).unwrap()
        );
        let word = self.uniform.next_u64();
        let ordinal = (word % u64::from(d.legal_action_count)) as u32;
        let source = game.current_action_source_card_v1(ordinal);
        assert_eq!(source, action_source_card_db_id_v1(&menu[ordinal as usize]));
        Ok(Choice {
            prompt: d,
            menu,
            sampled,
            word,
            ordinal,
            source,
        })
    }
}

#[test]
fn issue1342_uniform_cast_target_and_pass() {
    let mut base = flat_v9_policy();
    let pool = fixture_pool();
    for (_, template) in prepare(&pool, &predeal(&pool), &base).unwrap() {
        let actor = template.game_state().starting_player;
        let mut state = ready_state_for(actor);
        state.enable_hand_knowledge_by_name_v2();
        let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        let land = put(&mut state, actor, "Island", Zone::Hand);
        let victim = put(
            &mut state,
            actor.opponent(),
            "Goblin Bushwhacker",
            Zone::Battlefield,
        );
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        crate::flat_v9_history_v1::enable_v1(&mut state);
        let mut game = template.rebuilt_with_state_v1(state, &Default::default());
        let spell = card_ref(game.game_state(), bolt).unwrap();
        let target = card_ref(game.game_state(), victim).unwrap();
        let seat = PlayerSeatV1::from(actor);
        assert_eq!(decision(&game).acting_player, seat);
        let menu = game.actor_visible_semantics_v9().unwrap();
        let cast = Row::CastSpell {
            actor: seat,
            source: spell.clone(),
        };
        let cast_index = menu.iter().position(|row| *row == cast).unwrap();
        assert!(menu.contains(&Row::PlayLand {
            actor: seat,
            source: card_ref(game.game_state(), land).unwrap(),
        }));

        // Choose stream inputs on a fixed menu, without stepping any game.
        // Bolt offers the two players followed by the sole creature.
        let scores = base.score_fast_session_v1(&game).unwrap();
        let mut sampler = WideCategoricalScratchV1::default();
        let seed = (0..512_u64)
            .find(|&seed| {
                let mut uniform = SplitMix64::seed(seed ^ UNIFORM_STREAM);
                let mut paired = SplitMix64::seed(paired_policy_seeds_v1(seed)[actor.index()]);
                uniform.next_u64() % menu.len() as u64 == cast_index as u64
                    && uniform.next_u64() % 3 == 2
                    && sampler.sample(&scores.logits, paired.next_u64()).unwrap() != cast_index
            })
            .unwrap();
        let mut draws = Draws::new(&base, seed);
        let mut confirmed = Vec::new();
        let play = draws.select(&game).unwrap();
        assert_eq!(play.menu, menu);
        assert_ne!(play.sampled, play.ordinal);
        assert_eq!(play.selected(), &cast);
        assert_eq!(play.source, Some(spell.card_db_id));
        let sampled = &play.menu[play.sampled as usize];
        assert_ne!(action_source_card_db_id_v1(sampled), play.source);
        play.apply(&mut game, play.prompt.step, &mut confirmed)
            .unwrap();

        let aim = draws.select(&game).unwrap();
        assert_eq!(aim.menu.len(), 3);
        let Row::ChooseTarget {
            actor,
            source,
            target: TargetRefV1::Object { object },
            ..
        } = aim.selected()
        else {
            panic!("expected the creature target");
        };
        assert_eq!((*actor, source.arena_id, object), (seat, bolt.0, &target));
        assert_eq!(aim.source, play.source);
        assert_ne!(aim.source, Some(target.card_db_id));
        let (rows, refs) = draws.policy.last_scored_actions_for_test_v1();
        assert_eq!(
            rows[aim.ordinal as usize].kind,
            FlatScorerActionKindV2::ChooseTarget
        );
        let selected_refs: Vec<_> = refs
            .iter()
            .filter(|r| r.action_index == aim.ordinal)
            .map(|r| (r.projection_role_id, r.card_token))
            .collect();
        let spell_token = u32::from(spell.card_db_id) + 1;
        let target_token = u32::from(target.card_db_id) + 1;
        assert_eq!(
            selected_refs,
            [
                (role(FlatActionRefRoleV1::Source), spell_token),
                (role(FlatActionRefRoleV1::TargetObject), target_token),
            ]
        );

        // Submit the same selection to a stale branch. Keep the prior prefix.
        let mut rejected = game.clone();
        let mut prior = confirmed.clone();
        let error = aim
            .apply(&mut rejected, play.prompt.step, &mut prior)
            .unwrap_err();
        assert_eq!(error.code, RlSessionErrorCode::ExpectedStepMismatch);
        assert_eq!(decision(&rejected), aim.prompt);
        assert_eq!(prior, confirmed);
        assert_eq!(prior.as_slice(), std::slice::from_ref(&play));
        aim.apply(&mut game, aim.prompt.step, &mut confirmed)
            .unwrap();
        let top = game.game_state().stack.last().unwrap();
        assert_eq!(top.source, bolt);
        assert_eq!(top.targets, [Target::Object(victim)]);

        let pass = draws.select(&game).unwrap();
        assert!(matches!(pass.menu.as_slice(), [Row::Pass { .. }]));
        let mut oracle = SplitMix64::seed(seed ^ UNIFORM_STREAM);
        for pick in [&play, &aim, &pass] {
            let word = oracle.next_u64();
            assert_eq!(pick.word, word);
            assert_eq!(u64::from(pick.ordinal), word % pick.menu.len() as u64);
        }
        assert_eq!(draws.uniform, oracle);
        pass.apply(&mut game, pass.prompt.step, &mut confirmed)
            .unwrap();
        assert_eq!(confirmed.len(), 3);
        assert_eq!(confirmed.last(), Some(&pass));
        assert_eq!(pass.source, None);
        let last_sourced = confirmed.iter().rev().find(|row| row.source.is_some());
        assert_eq!(last_sourced, Some(&aim));
    }
}

#[test]
fn issue1342_uniform_veto_preserves_prefix_and_draws() {
    let base = flat_v9_policy();
    let pool = fixture_pool();
    for (seed, mut game) in prepare(&pool, &predeal(&pool), &base).unwrap() {
        let mut draws = Draws::new(&base, seed);
        let mut confirmed = Vec::new();
        let first = draws.select(&game).unwrap();
        assert!(matches!(first.selected(), Row::ChooseLondonMulligan { .. }));
        first
            .apply(&mut game, first.prompt.step, &mut confirmed)
            .unwrap();
        let next = decision(&game);
        assert_eq!(next.legal_action_count, 2);
        assert_ne!(first.prompt.acting_player, next.acting_player);
        let before = draws.policy.sampling_stream_snapshot_for_test_v1();
        let uniform = draws.uniform;
        game.alter_current_v9(|_, rows| rows.swap(0, 1));
        assert!(matches!(
            draws.select(&game),
            Err(SelectionErrorV1::Encoding {
                error: FlatDecisionErrorV2::Action(ActionError::InvalidDecisionRelation),
                ..
            })
        ));
        assert_eq!(draws.policy.sampling_stream_snapshot_for_test_v1(), before);
        assert_eq!(draws.uniform, uniform);
        assert_eq!(decision(&game), next);
        assert_eq!(game.physical_decision_count(), next.physical_decision_id);
        assert_eq!(confirmed, [first]);
    }
}
