//! Independent per-seat payment for ordinary Pauper hand casts.
//!
//! This mode covers an ordinary, untargeted hand spell with one colored
//! pip or one generic mana. Payment uses an unrestricted floating unit or
//! one simple, single-yield tap. A restricted pool or a source whose choices
//! disagree with automatic payment can make the entire cast unsupported.
//! Activations, triggered effects and other costs keep their normal rules.
//!
//! Native action indices stay fixed, including unsupported casts. Before
//! sampling, use [PauperPaymentSessionV1::payment_options] on the acting
//! seat's candidates and exclude rows that return an error. The same check
//! runs on submission. Unsupported casts never fall back to automatic
//! payment. This control does not support a gameplay trace or the FlatV9
//! rehearsal recorder.
//!
//! Save the exact build and serialized episode, profile digest and ordered
//! actor inputs. At a payment stop, record the [PaymentAnswerV1] made by
//! [PaymentMenuV1::answer]. Replay that answer with the newly issued menu.
//! A payment is one extra policy step, including a forced choice. Selecting
//! the cast and paying together advance one physical decision. Until both
//! succeed, the committed session and all its counters stay unchanged.

use super::*;
use crate::engine::manual_payment_v1::Choice;
use crate::mana::ManaColor;
use crate::rl::{CardStableRefV1, PlayerSeatV1};
use crate::rl_session::pauper_london_v1::hand_cast_v1::StagedHandCastV1;
use std::sync::Arc;

fn automatic(seats: &[bool; 2]) -> bool {
    *seats == [false; 2]
}

/// The default payment mask serializes exactly like the priority-only input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauperPaymentEpisodeV1 {
    pub episode: ExpandedEpisodeV1,
    pub full_priority: [bool; 2],
    #[serde(default, skip_serializing_if = "automatic")]
    pub manual_payment: [bool; 2],
}

impl PauperPriorityEpisodeV1 {
    pub fn with_manual_payment(self, manual_payment: [bool; 2]) -> PauperPaymentEpisodeV1 {
        PauperPaymentEpisodeV1 {
            episode: self.episode,
            full_priority: self.full_priority,
            manual_payment,
        }
    }
}

impl PauperPaymentEpisodeV1 {
    pub fn start(&self) -> Result<PauperPaymentSessionV1, String> {
        let mut game = PauperPriorityEpisodeV1 {
            episode: self.episode.clone(),
            full_priority: self.full_priority,
        }
        .start()?;
        if !automatic(&self.manual_payment) {
            game.profile_sha256 = Sha256::new()
                .chain_update(b"mtg-kernel-pauper-hand-payment/v1\0")
                .chain_update(serde_json::to_vec(self).map_err(|e| e.to_string())?)
                .finalize()
                .into();
        }
        Ok(PauperPaymentSessionV1 {
            game,
            manual_payment: self.manual_payment,
            submitted_payments: [0; 2],
            pending: None,
        })
    }
}

/// A source's battlefield incarnation or a unit already in the pool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum PaymentRowV1 {
    Tap {
        source: CardStableRefV1,
        color: ManaColor,
    },
    Floating {
        color: ManaColor,
    },
}

/// Only the caster receives this menu. The spell reference is from hand.
#[derive(Debug, PartialEq, Eq)]
pub struct PaymentMenuV1 {
    pub episode_id: u64,
    pub step: u64,
    pub caster: PlayerSeatV1,
    pub spell: CardStableRefV1,
    pub cast_index: u32,
    pub rows: Vec<PaymentRowV1>,
    profile_sha256: [u8; 32],
}

/// Bind the recorded index to the same cast and the same resource on replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaymentAnswerV1 {
    pub profile_sha256: [u8; 32],
    pub episode_id: u64,
    pub step: u64,
    pub caster: PlayerSeatV1,
    pub spell: CardStableRefV1,
    pub cast_index: u32,
    pub index: u32,
    pub payment: PaymentRowV1,
}

impl PaymentMenuV1 {
    pub fn answer(&self, index: u32) -> Result<PaymentAnswerV1, String> {
        let payment = self
            .rows
            .get(index as usize)
            .ok_or("invalid payment index")?;
        Ok(PaymentAnswerV1 {
            profile_sha256: self.profile_sha256,
            episode_id: self.episode_id,
            step: self.step,
            caster: self.caster,
            spell: self.spell.clone(),
            cast_index: self.cast_index,
            index,
            payment: payment.clone(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PauperResponseV1 {
    Actor(FastActorResponseV1),
    Payment(Arc<PaymentMenuV1>),
}

struct Pending {
    menu: Arc<PaymentMenuV1>,
    staged: StagedHandCastV1,
}

/// In-process only. A payment menu belongs to its live issuing session.
pub struct PauperPaymentSessionV1 {
    game: PauperPrioritySessionV1,
    manual_payment: [bool; 2],
    submitted_payments: [u64; 2],
    pending: Option<Pending>,
}

impl PauperPaymentSessionV1 {
    /// The last committed position. Use [Self::current_response] for the
    /// decision to answer, including any outstanding payment.
    pub fn session(&self) -> &FastActorSessionV1 {
        self.game.session()
    }

    pub fn profile_sha256(&self) -> [u8; 32] {
        self.game.profile_sha256()
    }

    pub fn submitted_extra_priority(&self) -> [u64; 2] {
        self.game.submitted_extra_priority()
    }

    pub fn submitted_payments(&self) -> [u64; 2] {
        self.submitted_payments
    }

    pub fn current_response(&self) -> PauperResponseV1 {
        match &self.pending {
            Some(pending) => PauperResponseV1::Payment(pending.menu.clone()),
            None => PauperResponseV1::Actor(self.session().current_response()),
        }
    }

    /// Check an index without submitting an answer or issuing a live menu.
    /// A manual cast yields its exact payment rows. Other native actions
    /// yield None. An error rules the index out for this decision.
    pub fn payment_options(
        &self,
        profile_sha256: [u8; 32],
        episode_id: u64,
        expected_step: u64,
        selected_index: u32,
    ) -> Result<Option<Vec<PaymentRowV1>>, String> {
        self.propose(profile_sha256, episode_id, expected_step, selected_index)
            .map(|proposal| proposal.map(|(menu, _)| menu.rows))
    }

    fn propose(
        &self,
        profile_sha256: [u8; 32],
        episode_id: u64,
        expected_step: u64,
        selected_index: u32,
    ) -> Result<Option<(PaymentMenuV1, StagedHandCastV1)>, String> {
        if self.pending.is_some() {
            return Err("answer the outstanding payment first".into());
        }
        if profile_sha256 != self.profile_sha256() {
            return Err("Pauper episode or seat settings differ".into());
        }
        let FastActorResponseV1::Decision(d) = self.session().current_response() else {
            return Err("episode is already terminal".into());
        };
        if (episode_id, expected_step) != (d.episode_id, d.step) {
            return Err("stale Pauper episode or step".into());
        }
        if selected_index >= d.legal_action_count {
            return Err("invalid action index".into());
        }
        if !self.manual_payment[seat(d.acting_player)] {
            return Ok(None);
        }
        let Some((spell, staged)) = self.session().stage_hand_cast_v1(selected_index)? else {
            return Ok(None);
        };
        let rows = staged
            .choices()
            .iter()
            .map(|choice| match *choice {
                Choice::Floating { color } => Ok(PaymentRowV1::Floating { color }),
                Choice::Tap {
                    source,
                    zone_change_count,
                    color,
                } => {
                    let source = crate::rl::card_ref(self.session().game_state(), source)
                        .map_err(|e| e.to_string())?;
                    if source.zone != crate::state::Zone::Battlefield
                        || source.zone_change_count != zone_change_count
                        || source.controller != d.acting_player
                    {
                        return Err(
                            "payment source is no longer controlled on the battlefield".to_string()
                        );
                    }
                    Ok(PaymentRowV1::Tap { source, color })
                }
            })
            .collect::<Result<Vec<_>, String>>()?;
        let menu = PaymentMenuV1 {
            profile_sha256,
            episode_id,
            step: d.step + 1,
            caster: d.acting_player,
            spell,
            cast_index: selected_index,
            rows,
        };
        Ok(Some((menu, staged)))
    }

    /// Submit the ordinary actor index. A manual cast returns its own menu
    /// before the automatic payer can run.
    pub fn step(
        &mut self,
        profile_sha256: [u8; 32],
        episode_id: u64,
        expected_step: u64,
        selected_index: u32,
    ) -> Result<PauperResponseV1, String> {
        if let Some((menu, staged)) =
            self.propose(profile_sha256, episode_id, expected_step, selected_index)?
        {
            let menu = Arc::new(menu);
            self.pending = Some(Pending {
                menu: menu.clone(),
                staged,
            });
            return Ok(PauperResponseV1::Payment(menu));
        }
        self.game
            .step(profile_sha256, episode_id, expected_step, selected_index)
            .map(PauperResponseV1::Actor)
            .map_err(|e| e.to_string())
    }

    /// A replay uses its *own* menu and the recorded answer. Both identity
    /// and contents must agree before the selected resource can be spent.
    pub fn pay(
        &mut self,
        menu: &Arc<PaymentMenuV1>,
        answer: &PaymentAnswerV1,
    ) -> Result<FastActorResponseV1, String> {
        let pending = self.pending.as_ref().ok_or("no outstanding payment")?;
        if !Arc::ptr_eq(menu, &pending.menu) || &menu.answer(answer.index)? != answer {
            return Err("foreign menu or stale payment answer".into());
        }
        self.session().check_hand_recording_v1()?;
        let added = self.session().added_pauper_priority_seat_v1();
        let actor = pending.staged.finish(answer.index as usize)?;
        self.game.session = *actor;
        self.pending = None;
        self.submitted_payments[seat(menu.caster)] += 1;
        if let Some(seat) = added {
            self.game.submitted_extra_priority[seat.index()] += 1;
        }
        Ok(self.session().current_response())
    }
}

fn seat(player: PlayerSeatV1) -> usize {
    match player {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    }
}

#[cfg(test)]
mod tests;
