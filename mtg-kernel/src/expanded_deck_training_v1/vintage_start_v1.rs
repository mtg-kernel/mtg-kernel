//! The Vintage opening of a training episode (`"opening": "vintage-london-v1"`,
//! `docs/design/vintage_training_start_v1.md`): its own refusals, and each
//! seat's companion and cards outside the game, derived from the selected
//! lists. The episode alone therefore gives the same start in collection and
//! in every replay. The session side is `rl_session::pauper_london_v1::vintage_v1`.

use super::{
    ensure, err, london_keep_offset_v1, terminal_pregame_targets_of_values_v1, ExpandedEpisodeV1,
    ExpandedTrajectoryV1, GaeTargetsV1, NativePolicyForwardInputV1, NativePolicyPhysicalDecisionV1,
};
use crate::card_def::CARD_DEFS;
use crate::eternal_lurrus_v1::companion_condition_met;
use crate::ids::PlayerId;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1;
use crate::rl_session::pauper_london_v1::vintage_v1::VintageStartV1;
use crate::rl_session::pauper_london_v1::{PauperOpeningRecordV1, PauperOpeningV1};
use crate::rl_session::FastActorSessionV1;
use crate::sideboard::{DeckConfigurationV1, DeckFormatV1::Limited40V1};

impl ExpandedEpisodeV1 {
    fn is_vintage_v1(&self) -> bool {
        self.opening == Some(PauperOpeningV1::VintageLondonV1)
    }

    /// The companions and outside cards of a Vintage episode whose selected
    /// lists are `configs`; None for every other episode. Refuses an episode
    /// without the fields the opening needs, and a list with two companions.
    pub(super) fn vintage_start_v1(
        &self,
        configs: &[DeckConfigurationV1; 2],
    ) -> Result<Option<VintageStartV1>, String> {
        if !self.is_vintage_v1() {
            return Ok(None);
        }
        ensure(
            self.cube_flat_action_contract
                && self.flat_v9
                && self.deck_format == Some(Limited40V1)
                && self.priority_windows == Some([EngineWindowsV1; 2]),
            "vintage-london-v1 requires cube_flat_action_contract, flat_v9, limited40-v1 and engine-windows-v1 on both seats",
        )?;
        let mut start = VintageStartV1 {
            companions: [None; 2],
            outside_the_game: Default::default(),
        };
        for (seat, deck) in configs.iter().enumerate() {
            (start.companions[seat], start.outside_the_game[seat]) =
                seat_start_v1(deck.mainboard(), deck.sideboard())
                    .map_err(|error| format!("vintage-london-v1, seat {seat}: {error}"))?;
        }
        Ok(Some(start))
    }

    /// The session of a Vintage episode; None for every other episode. It
    /// makes the whole of `episode_session_v1`'s start: the reset, then the
    /// runtime rules, the stack cap and the FlatV9 history.
    pub(super) fn vintage_game_v1(
        &self,
        configs: &[DeckConfigurationV1; 2],
    ) -> Result<Option<FastActorSessionV1>, String> {
        let Some(start) = self.vintage_start_v1(configs)? else {
            return Ok(None);
        };
        self.validate_opening_v1()?;
        let modes = self
            .mulligan_modes
            .ok_or("mulligan modes are present exactly when an opening is")?;
        let mut session = FastActorSessionV1::reset_vintage_london_v1(
            1,
            self.seed,
            self.max_physical_decisions,
            self.max_policy_steps,
            self.selected.each_ref().map(|deck| deck.label.clone()),
            configs.each_ref().map(|deck| deck.mainboard().to_vec()),
            PlayerId(self.starting_player),
            modes,
            self.hand_knowledge_by_name_v2,
            start,
        )
        .map_err(err)?;
        if let Some(rules) = self.runtime_rules {
            session.set_runtime_rules_v1(rules.rules())?;
        }
        session.set_max_stack_objects(self.max_stack_objects);
        session.enable_vintage_history_v1()?;
        Ok(Some(session))
    }

    /// Every check of a scheduled Vintage episode, for the run file's
    /// validation: a bad list is refused before any game of the run.
    pub(crate) fn check_scheduled_vintage_v1(&self) -> Result<(), String> {
        if self.is_vintage_v1() {
            self.configurations()?;
        }
        Ok(())
    }

    /// Refuses this episode when it is Vintage and the batch, whose earlier
    /// episodes set `vintage`, is not, or the other way round. One forgotten
    /// line would otherwise train a list without its companion and without
    /// its outside cards, and nothing would say so.
    pub(super) fn check_unmixed_vintage_v1(
        &self,
        vintage: &mut Option<bool>,
    ) -> Result<(), String> {
        ensure(
            *vintage.get_or_insert(self.is_vintage_v1()) == self.is_vintage_v1(),
            "vintage-london-v1 is the opening of every episode of a run and of a batch, or of none",
        )
    }
}

/// `check_unmixed_vintage_v1` over a whole run file.
pub(crate) fn check_unmixed_v1<'a>(
    episodes: impl IntoIterator<Item = &'a ExpandedEpisodeV1>,
) -> Result<(), String> {
    let mut vintage = None;
    episodes
        .into_iter()
        .try_for_each(|episode| episode.check_unmixed_vintage_v1(&mut vintage))
}

/// One seat's companion and its cards outside the game. The companion is the
/// one sideboard card whose companion condition `mainboard` meets. Its other
/// copies, and a companion card whose condition is not met, stay ordinary
/// sideboard cards.
fn seat_start_v1(mainboard: &[u16], sideboard: &[u16]) -> Result<(Option<u16>, Vec<u16>), String> {
    let mut outside = sideboard.to_vec();
    outside.sort_unstable();
    let mut companions: Vec<u16> = outside
        .iter()
        .copied()
        .filter(|&card| companion_condition_met(card, mainboard) == Some(true))
        .collect();
    companions.dedup();
    if companions.len() > 1 {
        let names: Vec<&str> = companions
            .iter()
            .map(|&card| CARD_DEFS[usize::from(card)].name)
            .collect();
        return Err(format!(
            "the sideboard holds more than one companion the deck allows ({}), and a game uses one",
            names.join("; ")
        ));
    }
    let companion = companions.first().copied();
    if let Some(position) = companion.and_then(|card| outside.iter().position(|&c| c == card)) {
        outside.remove(position);
    }
    crate::card_def::preflight_outside_the_game(&outside).map_err(err)?;
    Ok((companion, outside))
}

/// A Vintage record, and no other, counts each seat's used Serum Powders:
/// none for a seat that never saw an offer, and fewer than the decisions its
/// policy made, because a mulligan choice follows the last offer.
pub(super) fn check_powder_record_v1(record: Option<&PauperOpeningRecordV1>) -> Result<(), String> {
    let Some(record) = record else {
        return Ok(());
    };
    let vintage = record.opening == PauperOpeningV1::VintageLondonV1;
    ensure(
        record.serum_powders_used.is_some() == vintage
            && record.serum_powders_used.iter().all(|used| {
                used.iter()
                    .zip(&record.seats)
                    .all(|(&used, seat)| used == 0 || used < seat.exposed_pregame_decisions)
            }),
        "opening record has a wrong count of used Serum Powders",
    )
}

/// Whether an update's episodes are Vintage games.
pub(super) fn vintage_update_v1(episodes: &[ExpandedTrajectoryV1]) -> bool {
    !episodes.is_empty() && episodes.iter().all(|t| t.episode.is_vintage_v1())
}

/// The terminal pregame advantage (`PregameAdvantageV1::TerminalV1`) of an
/// update of Vintage games: `compute_gae_targets_with_pregame_v1` with one
/// more pregame decision. The offer of a Serum Powder is an ordinary option
/// row without the pregame mark (state column 89), but its seat's mulligan
/// choice always follows it, and no marked row follows the end of the
/// London procedure. So a decision before a marked one of its episode is
/// itself pregame.
pub(super) fn terminal_pregame_targets_v1(
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    episode_ordinals: &[usize],
    gamma: f32,
    lambda: f32,
) -> Result<GaeTargetsV1, String> {
    ensure(
        groups.len() == episode_ordinals.len(),
        "gae group and episode-ordinal counts differ",
    )?;
    let mut values = Vec::with_capacity(groups.len());
    let mut pregame = Vec::with_capacity(groups.len());
    for (index, group) in groups.iter().enumerate() {
        let first = group
            .substeps
            .first()
            .ok_or_else(|| format!("gae group {index} has no substeps"))?;
        values.push(f32::from_bits(first.expected_value_bits));
        let NativePolicyForwardInputV1::Encoded(encoded) = &first.forward else {
            return Err("the terminal pregame advantage requires encoded decision input".into());
        };
        pregame.push(
            encoded
                .state
                .get(london_keep_offset_v1::PREGAME_STATE_COLUMN_V1)
                .copied()
                == Some(1.0),
        );
    }
    for index in (1..pregame.len()).rev() {
        if pregame[index] && episode_ordinals[index] == episode_ordinals[index - 1] {
            pregame[index - 1] = true;
        }
    }
    let terminal_returns: Vec<i8> = groups.iter().map(|group| group.terminal_return).collect();
    terminal_pregame_targets_of_values_v1(
        &values,
        &terminal_returns,
        &pregame,
        episode_ordinals,
        gamma,
        lambda,
    )
}
