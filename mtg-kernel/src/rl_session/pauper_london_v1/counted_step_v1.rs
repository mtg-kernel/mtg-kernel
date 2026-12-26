//! `FastActorSessionV1::step` for a game under a watchdog (issue #1342, M3).
//!
//! `step` returns once the game has found its next decision. The watchdog
//! measures from one completed physical decision to the next, and the way to
//! the next decision belongs to the interval that follows. So it has to hear
//! of the count before the game goes on. A game without a watchdog keeps
//! `step`.

use super::*;

#[cfg(test)]
thread_local! {
    /// A game on this thread has counted its action and hasn't gone on yet.
    /// It tells the test of a caller where a held game stands.
    pub(crate) static BEFORE_ADVANCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl FastActorSessionV1 {
    /// [`FastActorSessionV1::step`], which also calls `counted` with the
    /// number of completed physical decisions, right after the action is
    /// applied. A step of a staged decision that leaves it open passes the
    /// number from before. A refused action calls nothing.
    pub(crate) fn step_counted_v1(
        &mut self,
        episode_id: u64,
        expected_step: u64,
        selected_index: u32,
        counted: impl FnOnce(u64),
    ) -> Result<FastActorResponseV1, RlSessionError> {
        #[cfg(feature = "gameplay-decision-trace-v1")]
        let pending = self
            .trace_pending
            .0
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let result = self.apply_and_count_v1(episode_id, expected_step, selected_index, counted);
        if result.is_ok() {
            crate::flat_policy_v6::recorder_v1::observe_answer_v1(
                episode_id,
                expected_step,
                selected_index,
            );
        }
        #[cfg(feature = "gameplay-decision-trace-v1")]
        if let Some(pending) = pending {
            self.finish_gameplay_trace_v1(
                pending,
                episode_id,
                expected_step,
                selected_index,
                &result,
            );
        }
        result
    }

    /// The checks, the action and the advance of `step`, in its order.
    fn apply_and_count_v1(
        &mut self,
        episode_id: u64,
        expected_step: u64,
        selected_index: u32,
        counted: impl FnOnce(u64),
    ) -> Result<FastActorResponseV1, RlSessionError> {
        self.validate_step_contract_v1()?;
        self.apply_prechecked_action_v1(
            episode_id,
            expected_step,
            selected_index,
            FastActorApplyPathV1::InPlace,
        )?;
        #[cfg(test)]
        BEFORE_ADVANCE.set(true);
        counted(self.physical_decision_count);
        #[cfg(test)]
        BEFORE_ADVANCE.set(false);
        self.advance_to_decision_or_terminal();
        Ok(self.current_response())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_decks::runtime_deck_by_id;
    use crate::state::SplitMix64;

    fn session(seed: u64, max_physical: u64) -> FastActorSessionV1 {
        FastActorSessionV1::reset_pauper_london_v1(
            7,
            seed,
            max_physical,
            max_physical * 128,
            ["Burn".into(), "Elves".into()],
            ["Burn", "Elves"].map(|id| runtime_deck_by_id(id).unwrap().card_ids.to_vec()),
            PlayerId::P0,
            [PauperMulliganModeV1::Learned; 2],
        )
        .unwrap()
    }

    /// Both ways to step play the same games to the end, and `counted` hears
    /// of every action once.
    #[test]
    fn whole_games_are_the_same_with_both_steps() {
        let mut staged = 0;
        for seed in 0x5eed_1342..0x5eed_1348 {
            let [mut plain, mut watched] = [session(seed, 4_096), session(seed, 4_096)];
            let mut picks = SplitMix64::seed(seed);
            while let FastActorResponseV1::Decision(decision) = plain.current_response() {
                let before = plain.physical_decision_count();
                let pick = (picks.next_u64() % u64::from(decision.legal_action_count)) as u32;
                let mut heard = Vec::new();
                let answers = [
                    plain.step(decision.episode_id, decision.step, pick),
                    watched.step_counted_v1(decision.episode_id, decision.step, pick, |count| {
                        heard.push(count)
                    }),
                ]
                .map(Result::unwrap);
                let context = format!("seed {seed}, step {}", decision.step);
                assert_eq!(answers[0], answers[1], "{context}");
                assert_eq!(plain.game_state(), watched.game_state(), "{context}");
                let complete = decision.substep_index + 1 == decision.substep_count;
                staged += u64::from(!complete);
                assert_eq!(heard, [before + u64::from(complete)], "{context}");
                assert_eq!(plain.physical_decision_count(), heard[0], "{context}");
            }
            assert_eq!(plain.current_response(), watched.current_response());
        }
        // The games have decisions of several steps.
        assert!(staged > 0);
    }

    /// `counted` runs between the count and the search for the next decision.
    /// Everything that the game still does belongs to the next interval.
    #[test]
    fn the_count_is_told_before_the_game_goes_on() {
        let mut watched = session(0x5eed_1342, 256);
        let mut plain = watched.clone();
        for _ in 0..12 {
            let FastActorResponseV1::Decision(decision) = plain.current_response() else {
                panic!("the game is over");
            };
            let next = plain.step(decision.episode_id, decision.step, 0).unwrap();
            // Stops in the middle of the step, as a slow advance would.
            let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let step = decision.step;
                let _ = watched.step_counted_v1(decision.episode_id, step, 0, |count| {
                    panic!("counted {count}")
                });
            }));
            let told = stopped.unwrap_err();
            let count = plain.physical_decision_count();
            assert_eq!(
                told.downcast_ref::<String>().unwrap(),
                &format!("counted {count}")
            );
            assert_eq!(watched.physical_decision_count(), count);
            assert_eq!(watched.policy_step_count, decision.step + 1);
            assert!(watched.current.is_none());
            watched.advance_to_decision_or_terminal();
            assert_eq!(watched.current_response(), next);
        }
    }

    /// The refusals of `step`, with the same text. None of them counts.
    #[test]
    fn a_refused_action_is_not_counted() {
        let mut watched = session(0x5eed_1342, 256);
        let mut plain = watched.clone();
        let FastActorResponseV1::Decision(decision) = plain.current_response() else {
            panic!("the game is over");
        };
        let (episode, step) = (decision.episode_id, decision.step);
        for (episode, step, pick) in [
            (episode + 1, step, 0),
            (episode, step + 1, 0),
            (episode, step, decision.legal_action_count),
        ] {
            let refused = plain.step(episode, step, pick).unwrap_err();
            let error = watched
                .step_counted_v1(episode, step, pick, |count| panic!("counted {count}"))
                .unwrap_err();
            assert_eq!(error, refused);
            assert_eq!(watched.current_response(), plain.current_response());
        }
        assert_eq!(watched.physical_decision_count(), 0);
    }
}
