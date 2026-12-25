//! The start of a Vintage training game (`PauperOpeningV1::VintageLondonV1`,
//! `docs/design/vintage_training_start_v1.md`).
//!
//! It is the engine-windows London start of a Cube flat session with two
//! additions, made right after London mulligans are enabled (which needs an
//! empty exile) and before the first decision: each seat's companion lies
//! face up in exile, and each seat's other sideboard cards are its cards
//! outside the game. The order of the calls is the match path's
//! (`eternal_bo3_v1`). The native Eternal opening is not enabled: today's
//! observations and action rows refuse such a game to its end.

use super::*;

/// What a Vintage game adds to the London start, by physical seat. The
/// trainer derives it from the selected lists
/// (`expanded_deck_training_v1::vintage_start_v1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VintageStartV1 {
    /// The companion in use, if any. It is not among `outside_the_game`.
    pub(crate) companions: [Option<u16>; 2],
    /// The rest of the sideboard, sorted by card id.
    pub(crate) outside_the_game: [Vec<u16>; 2],
}

impl VintageStartV1 {
    /// Adds the companions and the cards outside the game to a state whose
    /// London mulligans were just enabled. The outside-the-game profile is
    /// on in every Vintage game, also with two empty lists.
    pub(super) fn place_v1(&self, state: &mut crate::state::GameState) {
        crate::eternal_lurrus_v1::add_companions(state, self.companions);
        crate::eternal_outside_game_v1::set_outside_the_game(state, self.outside_the_game.clone());
    }
}

/// The Serum Powders each seat has used in a pending Vintage opening.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct PowderCountV1 {
    /// The seat of the offer that waits for its answer, and the size of the
    /// exile zone at that offer.
    offer: Option<(PlayerId, usize)>,
    used: [u32; 2],
}

impl PowderCountV1 {
    pub(super) fn offered_v1(&mut self, state: &crate::state::GameState, player: PlayerId) {
        self.offer = Some((player, state.exile.len()));
    }

    /// Counts the answer of the last offer. Before the first turn only a
    /// used Serum Powder, which exiles its owner's hand, adds to the exile.
    pub(super) fn answered_v1(&mut self, state: &crate::state::GameState) {
        if let Some((player, exiled)) = self.offer.take() {
            self.used[player.index()] += u32::from(state.exile.len() > exiled);
        }
    }

    /// What the record of `opening` says about them.
    pub(super) fn recorded_v1(&self, opening: PauperOpeningV1) -> Option<[u32; 2]> {
        (opening == PauperOpeningV1::VintageLondonV1).then_some(self.used)
    }
}

impl FastActorSessionV1 {
    /// `reset_cube_pauper_london_windows_deck_format_v1` with engine windows
    /// on both seats and `limited40-v1`, plus `start`. The deal is that
    /// reset's deal: the additions draw no random number.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reset_vintage_london_v1(
        episode_id: u64,
        pair_environment_seed: u64,
        max_physical_decisions: u64,
        max_policy_steps: u64,
        deck_ids: SessionDeckIdsV1,
        mainboards: [Vec<u16>; 2],
        starting_player: PlayerId,
        modes: [PauperMulliganModeV1; 2],
        hand_knowledge_by_name_v2: bool,
        start: VintageStartV1,
    ) -> Result<Self, RlSessionError> {
        for cards in &start.outside_the_game {
            crate::card_def::preflight_outside_the_game(cards).map_err(|error| {
                session_error(RlSessionErrorCode::UnsupportedDeck, &error.to_string())
            })?;
        }
        Self::reset_pauper_london_with_contract_v1(
            episode_id,
            pair_environment_seed,
            max_physical_decisions,
            max_policy_steps,
            deck_ids,
            mainboards,
            starting_player,
            modes,
            [crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1; 2],
            Some(crate::sideboard::DeckFormatV1::Limited40V1),
            FlatActionContractModeV1::CubeV1,
            hand_knowledge_by_name_v2,
            Some(start),
        )
    }

    /// Whether this session was started as a Vintage training game. Cloned
    /// with the session, so a restored snapshot answers the same.
    pub(crate) fn vintage_session_v1(&self) -> bool {
        self.pauper_london_v1
            .as_ref()
            .is_some_and(|london| london.opening == PauperOpeningV1::VintageLondonV1)
    }

    /// Whether the pending decision of this Vintage session is the offer of a
    /// Serum Powder: exile the hand and draw that many cards, or go on to the
    /// mulligan choice. False in every other session, where the driver stops
    /// at such an offer.
    pub(crate) fn powder_offer_pending_v1(&self) -> bool {
        self.vintage_session_v1()
            && self.pauper_london_pending_v1()
            && london_mulligan_v1::powder_source_at_staging_v1(&self.state).is_some()
    }

    /// What FlatV9 reads of this Vintage game's phased-out permanents: each
    /// goes to the end of the public exile list, in phase order, with its
    /// card record unchanged. Its reference keeps naming the battlefield
    /// incarnation, so no other row has its group and zone together, and
    /// every relation or stack entry that names it finds it. A waiting
    /// trigger of a phased-out source is read like one whose source is gone.
    /// Every other session keeps `phased_out`, which the scorers refuse.
    pub(crate) fn vintage_phased_out_rows_v1(
        &self,
        observation: &mut crate::policy_observation_v6::ObservationV6,
    ) {
        if !self.vintage_session_v1() {
            return;
        }
        let projection = &mut observation.projection;
        if let Some(phased_out) = projection.phased_out.take() {
            projection
                .surface
                .exile
                .extend(phased_out.into_iter().map(|permanent| permanent.card));
        }
        // The encoder gives the acting player's waiting trigger whose source
        // is in no zone list a source row of its own, and requires that the
        // observation doesn't name that source a second time.
        let waiting = &mut projection.surface.engine_context.pending_triggers;
        for (row, trigger) in waiting.iter_mut().zip(&self.state.engine.pending_triggers) {
            if observation.acting_player == trigger.controller.into()
                && trigger.source_contract.is_some()
                && crate::state::object_is_phased_out(&self.state, trigger.source)
            {
                row.source = None;
            }
        }
    }

    /// `enable_flat_v9_history_v1` for a Vintage game, whose record also
    /// keeps the entry stamps of phased-out permanents.
    pub(crate) fn enable_vintage_history_v1(&mut self) -> Result<(), String> {
        self.enable_flat_v9_history_v1()?;
        if let Some(history) = &mut self.state.flat_v9_history_v1 {
            history.phased_out = crate::flat_v9_history_v1::PhasedOutStampsV1::Kept;
        }
        Ok(())
    }
}

#[cfg(test)]
impl FastActorSessionV1 {
    /// Tests: this Vintage session with `state`, past its opening, as its
    /// game. `rebuilt_with_state_v1` alone drops the opening.
    pub(crate) fn vintage_with_state_for_test_v1(&self, state: crate::state::GameState) -> Self {
        assert!(self.vintage_session_v1());
        let mut session = self.rebuilt_with_state_v1(state, &Default::default());
        session.pauper_london_v1 = self.pauper_london_v1.clone();
        session
    }

    /// Tests: what `viewer` sees now, whoever decides, before any refusal
    /// check of the scoring route.
    pub(crate) fn observation_for_test_v1(
        &self,
        viewer: PlayerId,
    ) -> crate::policy_observation_v6::ObservationV6 {
        crate::rl::observe_policy_v6_unhashed_for_cube_flat_policy(
            &self.state,
            &self.surface,
            viewer,
            0,
            0,
            0,
            1,
        )
        .unwrap()
    }
}
