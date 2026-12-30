//! Full priority for selected physical seats in an ordinary Pauper episode.
//!
//! Both seats submit native action indices. The caller owns policy loading,
//! feature compatibility, London logit offsets and action selection. An
//! ordinary opponent source is bound as metadata. FlatV9 requires its own
//! matched learner and is excluded here.
//!
//! For exact replay, save the serialized [PauperPriorityEpisodeV1] and the
//! live [PauperPrioritySessionV1::profile_sha256] with the ordinary sequence
//! of (episode id, expected step, selected index), including every extra Pass.
//! Start the saved episode again and supply the *recorded* digest to
//! [PauperPrioritySessionV1::step] for each answer. A changed episode or seat
//! mask fails even when the first menu and step happen to match.

pub mod payment_v1;

use crate::expanded_deck_training_v1::ExpandedEpisodeV1;
use crate::rl_session::{
    FastActorResponseV1, FastActorSessionV1, RlSessionError, RlSessionErrorCode,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The complete replay input. Both flags are required, in physical seat order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauperPriorityEpisodeV1 {
    pub episode: ExpandedEpisodeV1,
    pub full_priority: [bool; 2],
}

/// An ordinary live session with counts for the extra answers it accepted.
pub struct PauperPrioritySessionV1 {
    session: FastActorSessionV1,
    profile_sha256: [u8; 32],
    submitted_extra_priority: [u64; 2],
}

impl PauperPriorityEpisodeV1 {
    /// Validate and start through the expanded trainer's own session builder.
    /// Two false flags retain the ordinary episode's rules exactly.
    pub fn start(&self) -> Result<PauperPrioritySessionV1, String> {
        use super::SeatPriorityWindowsV1::{ActionWindowsEndStepV1, ActionWindowsV1, HarnessV2};

        if self.episode.deck_format.is_some() || self.episode.cube_flat_action_contract {
            return Err(
                "Pauper priority requires exact 60/15 decks without a format or Cube".into(),
            );
        }
        if self.episode.flat_v9 {
            return Err("Pauper priority does not admit FlatV9 episodes".into());
        }
        if self.episode.reset.is_some() {
            return Err("Pauper priority does not support a reset start".into());
        }

        // Only the builder's private copy may carry the native seat marker.
        let mut episode = self.episode.clone();
        let mut windows = episode.priority_windows_v1()?;
        for (seat, rule) in windows.iter_mut().enumerate() {
            match (self.full_priority[seat], *rule) {
                (true, HarnessV2) => {
                    *rule = super::SeatPriorityWindowsV1::PauperFullV1(super::PauperFullSeatV1(()));
                }
                (false, HarnessV2 | ActionWindowsV1 | ActionWindowsEndStepV1) => {}
                _ => return Err(format!("incompatible priority_windows for seat {seat}")),
            }
        }
        if self.full_priority != [false; 2] {
            episode.priority_windows = Some(windows);
        }
        let session = episode.validated_priority_session_v1()?;
        let profile_sha256 = Sha256::new()
            .chain_update(b"mtg-kernel-pauper-priority-episode/v1\0")
            .chain_update(serde_json::to_vec(self).map_err(|error| error.to_string())?)
            .finalize()
            .into();
        Ok(PauperPrioritySessionV1 {
            session,
            profile_sha256,
            submitted_extra_priority: [0; 2],
        })
    }
}

impl PauperPrioritySessionV1 {
    pub fn session(&self) -> &FastActorSessionV1 {
        &self.session
    }

    /// Domain-separated SHA-256 of the original configuration's compact JSON.
    pub fn profile_sha256(&self) -> [u8; 32] {
        self.profile_sha256
    }

    /// Per physical seat, answers to priority windows added by its full flag.
    pub fn submitted_extra_priority(&self) -> [u64; 2] {
        self.submitted_extra_priority
    }

    /// Submit a native answer. Only successful answers advance the counts.
    pub fn step(
        &mut self,
        profile_sha256: [u8; 32],
        episode_id: u64,
        expected_step: u64,
        selected_index: u32,
    ) -> Result<FastActorResponseV1, RlSessionError> {
        if profile_sha256 != self.profile_sha256 {
            return Err(RlSessionError {
                code: RlSessionErrorCode::StaleEnvironmentBinding,
                message: "Pauper priority episode or seat mask differs".into(),
            });
        }
        let added = self.session.added_pauper_priority_seat_v1();
        let response = self
            .session
            .step(episode_id, expected_step, selected_index)?;
        if let Some(seat) = added {
            self.submitted_extra_priority[seat.index()] += 1;
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests;
