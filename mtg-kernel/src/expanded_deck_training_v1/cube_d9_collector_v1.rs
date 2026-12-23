//! D9 learned pilot on M2's native collector (M5 PR3; D11.3, M3.6 item 5,
//! M4-INTERFACES-v3-r3 sections 2, 4 and 5).
//!
//! [`M2FastSessionCollectorV1`] implements the D9 [`FastSessionCollector`]
//! seam with M2's own loader (`load_flat_v9_uncached_v1`, the FlatV9 branch of
//! the collection loader) and collector (`collect_episode_hooked_with_options_v1`),
//! so a D9 game is an M2 collection episode decision for decision:
//! - the episode is M3's Cube contract: FlatV9, `limited40-v1`, the T4
//!   flat-action union, London v1 with learned mulligans in both seats,
//!   `engine-windows-v1` in both seats, self-play and no keep offset;
//! - session player 0 plays `decks[0]` in pod seat `seats[0]` and starts, as in
//!   the pod runner's Limited session; the starter is read back from the
//!   initialized game state, never assumed;
//! - the attempt's `env_seed` is the game seed and its `action_seed` gives
//!   both physical seats' sampler streams (`paired_policy_seeds_v1`), so the
//!   pod runner's two seed streams stay independent. M2's own collector draws
//!   both from the game seed instead, so a D9-versus-native parity run (D11.9
//!   item 3) must give the native side the same split: the episode seed
//!   `env_seed` and sampler streams `paired_policy_seeds_v1(action_seed)`
//!   (lead ruling, 2026-12-06);
//! - the driver decision cap, the authoritative starter, the last submitted
//!   action and the sampled pilot path are kept by `PlayAccountV1` inside the
//!   collector loop (M4 sections 2 and 4);
//! - the [`ByNameFastSessionCollector`] entry plays the same episode with only
//!   `hand_knowledge_by_name_v2` on, and gives its caller the starter and hand
//!   rules that the attempt's own reset selected.
//!
//! The pin the collector reports is computed from what it loaded:
//! - `checkpoint_sha256`: the checkpoint file the loader read and verified;
//! - `after_state_sha256`: the loaded state hash (the update's A5 after-state);
//! - `card_database_sha256`: this binary's compiled `KERNEL_CARDDB_HASH`;
//! - `table_sha256`: Arm E's card-semantics table when the checkpoint carries
//!   that section, whose folded binding must equal the checkpoint's;
//!   otherwise the FlatV9 feature descriptor digest (ID-only);
//! - `training_math`: the checkpoint's math, which must be `portable-math-v1`;
//! - `decoding`: `m3-sample-temp1-wide-v1`, M2's ordinary wide sampler;
//! - `source_binary_sha256`: the producer binary named by the certified
//!   export ([`D9ExportV1`]), from M3 custody; no checkpoint records it.
//!
//! [`D9GamePilot::new`](crate::cube_pilot_adapter_v1::D9GamePilot::new) then
//! compares this pin with the certified `D9PilotConfig` field by field.

use super::{
    check_net8_learner_source_v1, collect_episode_hooked_with_options_v1, ensure,
    flat_v9_requested_v1, load_flat_v9_uncached_v1, read_pinned_shared_v1, seat, CacheRememberV1,
    CollectEpisodeErrorV1, CollectionEpisodeOptionsV1, CollectionPlayHookV1, ExpandedDeckListV1,
    ExpandedEpisodeV1, ExpandedModelSourceV1, ExpandedSeatBehaviorV1, ExpandedTrajectoryV1,
    PauperMulliganModeV1, PauperOpeningV1,
};
use crate::card_def::{CARD_DEFS, KERNEL_CARDDB_HASH};
use crate::cube_draft_v1::GameEnd;
use crate::cube_pilot_adapter_v1::{
    ByNameFastSessionCollector, D9DecodingMode, FastSessionCollector, FastSessionOutcome,
    FastSessionRefusal, FastSessionRequest, FastSessionResetProof, M3_SAMPLE_TEMP1_WIDE_V1,
};
use crate::cube_seat_v1::PilotSampleCounts;
use crate::cube_training_driver_v1::PilotPin;
use crate::native_policy_train_step_v1::card_projection_e1::CardSemanticsConfigV1;
use crate::priority_action_windows_v1::SeatPriorityWindowsV1;
use crate::rl_session::{FastActorDecisionV1, FastActorSessionV1};
use crate::sideboard::DeckFormatV1;
use crate::sideboard_play_policy_v1::FrozenPlayPolicyV1;
use crate::training_math_v1::{TrainingMathV1, PORTABLE_MATH_IDENTITY_V1};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

/// Schema of a certified D9 export binding ([`D9ExportV1`]).
pub const D9_EXPORT_SCHEMA_V1: &str = "mtg-kernel-d9-export/v1";
/// `GameEnd::SessionError` code of a collector failure that is neither an
/// ordinary terminal nor an encoder refusal (for example a session step error).
pub const D9_COLLECTOR_ERROR_CODE: &str = "d9_collector_error";
/// `GameEnd::SessionError` code of a request the collector cannot honour.
pub const D9_REQUEST_REFUSED_CODE: &str = "d9_request_refused";
/// The collector loop's error text when the driver decision cap ends a game.
const DECISION_CAP_TEXT: &str = "D9 driver decision cap";
/// The pod runner's and attempt workers' engine stack.
const LOAD_STACK_BYTES: usize = 64 << 20;

/// A certified M3 export as the D9 collector loads it (M3.6 item 5): the M2
/// model source whose checkpoint is the certified file, Arm E's table when
/// the checkpoint carries a card-semantics section, and the producer binary
/// recorded in M3 custody. Paths are host-local locators: the loaded pin, not
/// this file's bytes, is what the manifest certifies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct D9ExportV1 {
    pub schema: String,
    pub source: ExpandedModelSourceV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_semantics: Option<CardSemanticsConfigV1>,
    pub source_binary_sha256: String,
}

fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// M2's native collector behind the D9 [`FastSessionCollector`] seam.
pub struct M2FastSessionCollectorV1 {
    pin: PilotPin,
    learner: ExpandedSeatBehaviorV1,
    /// The loaded policy, never sampled: each attempt plays a fresh duplicate,
    /// so an attempt depends only on the checkpoint and its own request.
    template: Mutex<FrozenPlayPolicyV1>,
}

impl M2FastSessionCollectorV1 {
    /// Loads a certified export through M2's FlatV9 loader and computes the
    /// pin of what was loaded. Fails closed on any departure from M3's
    /// release recipe: a non-FlatV9 or uncheckpointed source, a transfer,
    /// math other than `portable-math-v1`, or a missing, extra or mismatched
    /// Arm E table. The loader widens the native model on the stack, beyond a
    /// default thread's (M2's FlatV9 conversion tool runs it on its own large
    /// stack), so it runs on a thread with the engine's stack.
    pub fn load_v1(export: &D9ExportV1) -> Result<Self, String> {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(LOAD_STACK_BYTES)
                .spawn_scoped(scope, || Self::load_on_this_stack_v1(export))
                .map_err(|error| error.to_string())?
                .join()
                .map_err(|_| "the D9 export loader panicked".to_owned())?
        })
    }

    fn load_on_this_stack_v1(export: &D9ExportV1) -> Result<Self, String> {
        ensure(
            export.schema == D9_EXPORT_SCHEMA_V1,
            "unsupported D9 export schema",
        )?;
        ensure(
            is_lower_hex(&export.source_binary_sha256, 64),
            "D9 export source_binary_sha256 must be a lowercase sha256",
        )?;
        let source = &export.source;
        ensure(
            source.s_learner.is_none() && source.w_learner.is_none(),
            "a D9 export is an ordinary FlatV9 learner",
        )?;
        check_net8_learner_source_v1(source)?;
        ensure(
            flat_v9_requested_v1(source)?,
            "a D9 export must declare the FlatV9 feature contract",
        )?;
        let checkpoint = source
            .checkpoint
            .as_ref()
            .ok_or("a D9 export pins its certified checkpoint")?;
        ensure(
            is_lower_hex(&checkpoint.sha256, 64),
            "D9 export checkpoint sha256 must be a lowercase sha256",
        )?;
        let import = read_pinned_shared_v1(&source.play_import)?;
        let remember = CacheRememberV1::PolicyOnly;
        let loaded = load_flat_v9_uncached_v1(source, checkpoint, &import, None, remember)?;
        ensure(
            loaded.transfer.is_none(),
            "a D9 export resumes only an ordinary source",
        )?;
        ensure(
            loaded.identity.checkpoint_sha256.as_deref() == Some(checkpoint.sha256.as_str()),
            "the loaded identity names another checkpoint",
        )?;
        let policy = loaded.policy;
        ensure(
            policy.training_math_v1() == TrainingMathV1::PortableV1,
            "a D9 checkpoint trains under portable-math-v1 (M3.5)",
        )?;
        ensure(
            policy.collection_sampler_identity_v1().is_none()
                && policy.input_contract_v1().is_none(),
            "a D9 checkpoint plays M2's ordinary wide sampler",
        )?;
        let table_sha256 = match (&loaded.state.loaded_card_semantics, &export.card_semantics) {
            (Some(section), Some(table)) => {
                ensure(
                    is_lower_hex(&table.table_sha256, 64),
                    "Arm E table sha256 must be a lowercase sha256",
                )?;
                let folded = table.load_v1()?;
                ensure(
                    folded.binding_v1() == section.binding,
                    "the Arm E table's binding differs from the checkpoint's card semantics",
                )?;
                table.table_sha256.clone()
            }
            (None, None) => loaded.identity.feature_descriptor_sha256.clone(),
            (Some(_), None) => {
                return Err("an Arm E checkpoint needs its certified card-semantics table".into())
            }
            (None, Some(_)) => {
                return Err("an ID-only checkpoint takes no card-semantics table".into())
            }
        };
        let pin = PilotPin {
            checkpoint_sha256: checkpoint.sha256.clone(),
            after_state_sha256: loaded.identity.state_sha256.clone(),
            card_database_sha256: format!("{KERNEL_CARDDB_HASH:016x}"),
            table_sha256,
            training_math: PORTABLE_MATH_IDENTITY_V1.to_owned(),
            source_binary_sha256: export.source_binary_sha256.clone(),
            decoding: M3_SAMPLE_TEMP1_WIDE_V1.to_owned(),
        };
        Ok(Self {
            pin,
            learner: ExpandedSeatBehaviorV1 {
                source: source.clone(),
                identity: loaded.identity,
            },
            template: Mutex::new(policy),
        })
    }

    /// The loaded model with its pin, for a player of its own
    /// (`cube_m3_panel_v1`).
    pub(super) fn into_parts_v1(
        self,
    ) -> Result<(PilotPin, ExpandedSeatBehaviorV1, FrozenPlayPolicyV1), String> {
        let policy = self
            .template
            .into_inner()
            .map_err(|_| "the D9 policy template is poisoned".to_owned())?;
        Ok((self.pin, self.learner, policy))
    }

    #[cfg(test)]
    pub(super) fn from_parts_for_test_v1(
        pin: PilotPin,
        learner: ExpandedSeatBehaviorV1,
        policy: FrozenPlayPolicyV1,
    ) -> Self {
        Self {
            pin,
            learner,
            template: Mutex::new(policy),
        }
    }

    fn duplicate_policy_v1(&self) -> Result<FrozenPlayPolicyV1, String> {
        self.template
            .lock()
            .map_err(|_| "the D9 policy template is poisoned".to_owned())?
            .duplicate_loaded_v1()
    }

    /// One attempt with session player `starting_player` on the play. The
    /// pod contract starts session player 0; tests also start player 1 to
    /// check the authoritative starter in pod coordinates.
    pub(super) fn play_v1(
        &self,
        request: &FastSessionRequest,
        starting_player: u8,
    ) -> FastSessionOutcome {
        self.play_hand_rule_v1(request, starting_player, false, &mut None)
    }

    /// [`Self::play_v1`] under either hand rule: `by_name` sets that one field
    /// of the episode. What the reset selected goes to the caller's `proof`
    /// before the first decision, so a later panic keeps it.
    pub(super) fn play_hand_rule_v1(
        &self,
        request: &FastSessionRequest,
        starting_player: u8,
        by_name: bool,
        proof: &mut Option<FastSessionResetProof>,
    ) -> FastSessionOutcome {
        if let Err(message) = check_request_v1(request) {
            return session_error_v1(D9_REQUEST_REFUSED_CODE, message);
        }
        let episode = ExpandedEpisodeV1 {
            hand_knowledge_by_name_v2: by_name,
            ..episode_v1(request, starting_player)
        };
        let mut policy = match self.duplicate_policy_v1() {
            Ok(policy) => policy,
            Err(message) => return session_error_v1(D9_COLLECTOR_ERROR_CODE, message),
        };
        let mut account = PlayAccountV1::new_v1(request, proof);
        let played = collect_episode_hooked_with_options_v1(
            &mut policy,
            &self.learner,
            None,
            &episode,
            None,
            CollectionEpisodeOptionsV1 {
                typed_refusals: true,
                progress: Some(&*request.decision_counter),
                play: Some(&mut account as &mut dyn CollectionPlayHookV1),
                ..Default::default()
            },
        );
        outcome_v1(request, played, account)
    }
}

impl FastSessionCollector for M2FastSessionCollectorV1 {
    fn pin(&self) -> &PilotPin {
        &self.pin
    }

    fn play_attempt(&self, request: &FastSessionRequest) -> FastSessionOutcome {
        self.play_v1(request, 0)
    }
}

impl ByNameFastSessionCollector for M2FastSessionCollectorV1 {
    fn play_attempt_by_name(
        &self,
        request: &FastSessionRequest,
        proof: &mut Option<FastSessionResetProof>,
    ) -> FastSessionOutcome {
        self.play_hand_rule_v1(request, 0, true, proof)
    }
}

#[cfg(test)]
thread_local! {
    // One stock attempt on this test thread can hand off its validated rows
    // after accounting. Move the trajectory instead of cloning every tensor.
    pub(super) static NEXT_TRAJECTORY_FOR_TEST_V1:
        std::cell::Cell<Option<std::sync::mpsc::Sender<ExpandedTrajectoryV1>>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(super) fn episode_for_test_v1(
    request: &FastSessionRequest,
    starting_player: u8,
) -> ExpandedEpisodeV1 {
    episode_v1(request, starting_player)
}

/// What a by-name attempt proves when its reset returns `session`.
#[cfg(test)]
pub(super) fn reset_proof_for_test_v1(
    request: &FastSessionRequest,
    session: &FastActorSessionV1,
) -> Option<FastSessionResetProof> {
    let mut proof = None;
    PlayAccountV1::new_v1(request, &mut proof).started_v1(session);
    proof
}

/// M3.5: the release decoding and a positive-zero keep offset, which is the
/// episode's absent offset. Anything else cannot be honoured exactly.
fn check_request_v1(request: &FastSessionRequest) -> Result<(), String> {
    ensure(
        request.decoding_mode == D9DecodingMode::SampleTemp1Wide,
        "D9 plays only m3-sample-temp1-wide-v1",
    )?;
    ensure(
        request.london_keep_offset_bits == 0,
        "D9 plays only the M3-signed London keep offset +0.0 (bits 0x00000000)",
    )?;
    ensure(
        request.seats[0] != request.seats[1],
        "a D9 attempt needs two distinct seats",
    )
}

fn episode_v1(request: &FastSessionRequest, starting_player: u8) -> ExpandedEpisodeV1 {
    // Labels are configuration metadata only, never model input.
    let lists: [ExpandedDeckListV1; 2] = std::array::from_fn(|player| ExpandedDeckListV1 {
        label: format!("d9-p{player}"),
        mainboard: request.decks[player].clone(),
        sideboard: Vec::new(),
    });
    ExpandedEpisodeV1 {
        id: format!("d9-{}", request.episode),
        seed: request.env_seed,
        starting_player,
        learner_seat: 0,
        opponent: None,
        opponent_search: None,
        opponent_kind: None,
        registered: lists.clone(),
        selected: lists,
        postboard: false,
        max_physical_decisions: request.caps.max_physical_decisions,
        max_policy_steps: request.caps.max_policy_steps,
        runtime_rules: None,
        reset: None,
        opening: Some(PauperOpeningV1::LondonV1),
        mulligan_modes: Some([PauperMulliganModeV1::Learned; 2]),
        priority_windows: Some([SeatPriorityWindowsV1::EngineWindowsV1; 2]),
        london_keep_offset: None,
        deck_format: Some(DeckFormatV1::Limited40V1),
        max_stack_objects: request.caps.max_stack_objects,
        cube_flat_action_contract: true,
        hand_knowledge_by_name_v2: false,
        flat_v9: true,
    }
}

/// The pod runner's play accounting kept inside M2's collector loop: the
/// driver decision cap, the authoritative starter, the last submitted action
/// and its actor, and the sampled pilot path (M4 sections 2 and 4). Every
/// count is of submitted actions; a refused decision is never counted here.
struct PlayAccountV1<'a> {
    seats: [usize; 2],
    sampling_seeds: [u64; 2],
    max_decisions: u64,
    decisions: u64,
    /// The caller's slot, empty until the reset returns.
    proof: &'a mut Option<FastSessionResetProof>,
    last_acting_player: Option<u8>,
    last_action_source: Option<u16>,
    sample: Option<PilotSampleCounts>,
    capped: bool,
}

/// A source card the registry knows, as the pod runner's tally counts it.
fn known_card_v1(source: Option<u16>) -> Option<u16> {
    source.filter(|&id| usize::from(id) < CARD_DEFS.len())
}

impl<'a> PlayAccountV1<'a> {
    fn new_v1(request: &FastSessionRequest, proof: &'a mut Option<FastSessionResetProof>) -> Self {
        Self {
            seats: request.seats,
            // The seed split of this module's header: native parity runs must
            // give M2's collector these streams, not ones from the game seed.
            sampling_seeds: crate::paired_bo1_harness_v1::paired_policy_seeds_v1(
                request.action_seed,
            ),
            max_decisions: request.caps.max_decisions,
            decisions: 0,
            proof,
            last_acting_player: None,
            last_action_source: None,
            sample: request.sample_pilot_path.then(PilotSampleCounts::default),
            capped: false,
        }
    }
}

impl CollectionPlayHookV1 for PlayAccountV1<'_> {
    /// Records the starter and the hand rules from the initialized game state
    /// after reset, and gives both physical seats' sampler streams from the
    /// action seed.
    fn started_v1(&mut self, session: &FastActorSessionV1) -> [u64; 2] {
        let state = session.game_state();
        *self.proof = Some(FastSessionResetProof {
            first_player_seat: self.seats[usize::from(state.starting_player.0 & 1)],
            hand_knowledge_by_name_v2: state.hand_knowledge_by_name_v2,
            hand_departures_by_name_v1: state.hand_departures_by_name_v1,
        });
        self.sampling_seeds
    }

    /// The driver decision cap, checked before a decision is selected, as
    /// the pod runner's driver checks it.
    fn before_decision_v1(&mut self) -> Result<(), String> {
        if self.decisions >= self.max_decisions {
            self.capped = true;
            return Err(DECISION_CAP_TEXT.to_owned());
        }
        Ok(())
    }

    /// Accounts one action about to be submitted at decision `d`.
    fn submitted_v1(
        &mut self,
        session: &FastActorSessionV1,
        d: &FastActorDecisionV1,
        selected: u32,
    ) {
        let chosen = known_card_v1(session.current_action_source_card_v1(selected));
        if let Some(sample) = self.sample.as_mut() {
            sample.decisions += 1;
            let mut offered_null = false;
            let mut offered = std::collections::BTreeSet::new();
            for index in 0..d.legal_action_count {
                match known_card_v1(session.current_action_source_card_v1(index)) {
                    Some(card) => {
                        *sample.offered_actions_by_card.entry(card).or_insert(0) += 1;
                        if offered.insert(card) {
                            *sample.offered_decisions_by_card.entry(card).or_insert(0) += 1;
                        }
                    }
                    None => {
                        sample.offered_actions_null += 1;
                        if !offered_null {
                            offered_null = true;
                            sample.offered_decisions_null += 1;
                        }
                    }
                }
            }
            match chosen {
                Some(card) => *sample.chosen_by_card.entry(card).or_insert(0) += 1,
                None => sample.chosen_null += 1,
            }
        }
        self.decisions += 1;
        self.last_acting_player = Some(seat(d.acting_player));
        self.last_action_source = chosen;
    }
}

fn session_error_v1(code: &str, message: impl Into<String>) -> FastSessionOutcome {
    FastSessionOutcome::Finished {
        decisions: 0,
        physical_decisions: None,
        policy_steps: None,
        end: GameEnd::SessionError {
            code: code.to_owned(),
            message: message.into(),
        },
        last_action_source: None,
        first_player_seat: None,
        last_acting_seat: None,
        pilot_sample: None,
    }
}

/// The session's wire spelling of a terminal enum (snake case), as the pod
/// runner's Limited session reports it.
fn wire_text_v1<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn outcome_v1(
    request: &FastSessionRequest,
    played: Result<ExpandedTrajectoryV1, CollectEpisodeErrorV1>,
    account: PlayAccountV1<'_>,
) -> FastSessionOutcome {
    let seat_of = |player: u8| request.seats[usize::from(player & 1)];
    let PlayAccountV1 {
        decisions,
        proof,
        last_acting_player,
        last_action_source,
        sample,
        capped,
        ..
    } = account;
    let first_player_seat = proof.map(|proof| proof.first_player_seat);
    let last_acting_seat = last_acting_player.map(seat_of);
    let finished =
        |end: GameEnd, physical: Option<u64>, steps: Option<u64>| FastSessionOutcome::Finished {
            decisions,
            physical_decisions: physical,
            policy_steps: steps,
            end,
            last_action_source,
            first_player_seat,
            last_acting_seat,
            pilot_sample: sample.clone(),
        };
    if capped {
        return finished(GameEnd::DecisionCap, None, None);
    }
    match played {
        Ok(trajectory) => {
            let terminal = &trajectory.terminal;
            let end = GameEnd::Natural {
                winner_seat: terminal.winner.map(|winner| seat_of(seat(winner))),
                reason: terminal.terminal_reason.clone(),
            };
            let physical = terminal.physical_decision_count;
            let steps = terminal.policy_step_count;
            #[cfg(test)]
            if let Some(sender) = NEXT_TRAJECTORY_FOR_TEST_V1.take() {
                sender.send(trajectory).expect("D9 test receiver dropped");
            }
            finished(end, Some(physical), Some(steps))
        }
        Err(CollectEpisodeErrorV1::NonNatural(terminal)) => finished(
            GameEnd::Terminal {
                code: wire_text_v1(&terminal.terminal_code),
                classification: wire_text_v1(&terminal.terminal_classification),
                reason: terminal.terminal_reason.clone(),
            },
            Some(terminal.physical_decision_count),
            Some(terminal.policy_step_count),
        ),
        Err(CollectEpisodeErrorV1::EncoderRefusal(refusal)) => {
            let pilot_sample = sample.clone().map(|mut counts| {
                counts.refused_decisions = 1;
                counts
            });
            FastSessionOutcome::EncoderRefusal(FastSessionRefusal {
                kind: refusal.kind,
                reason: refusal.text,
                decisions,
                physical_decisions: None,
                policy_steps: None,
                last_action_source,
                first_player_seat,
                last_acting_seat,
                pilot_sample,
            })
        }
        Err(CollectEpisodeErrorV1::Other(message)) => finished(
            GameEnd::SessionError {
                code: D9_COLLECTOR_ERROR_CODE.to_owned(),
                message,
            },
            None,
            None,
        ),
    }
}

/// Eternal fixtures and tests: a real on-disk M2 FlatV9 genesis export. The
/// model is M2's deterministic synthetic fresh source widened by the M3.5
/// portable genesis, so it loads through the production path; it is not a
/// trained or certified pilot.
pub fn write_fixture_export_v1(
    directory: &std::path::Path,
    source_binary_sha256: &str,
) -> Result<D9ExportV1, String> {
    use super::flat_v9_conversion_v1::{
        write_flat_v9_portable_genesis_v1, FlatV9PortableGenesisRequestV1,
        V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1,
    };
    use super::fresh_initialization_source::try_write_synthetic_fresh_source_with_parameters_v1;
    use super::{err, publish_json, FrozenPlayObservationTransferV3, PinnedFileV1};
    use crate::native_flat_tensorizer_v4::{
        FEATURE_CONTRACT_DIGEST_V4, FEATURE_ENCODING_DIGEST_V4,
    };
    use crate::native_flat_tensorizer_v9::{
        FEATURE_CONTRACT_DIGEST_V9, FEATURE_ENCODING_DIGEST_V9,
    };
    std::fs::create_dir_all(directory).map_err(err)?;
    let directory = directory.canonicalize().map_err(err)?;
    let fresh = try_write_synthetic_fresh_source_with_parameters_v1(
        &directory.join("fresh"),
        crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4,
        |_| {},
    )?;
    let play_import = publish_json(&directory, "import.json", &fresh)?;
    let genesis_source = ExpandedModelSourceV1 {
        play_import: play_import.clone(),
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V4.into(),
            expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V4.into(),
        },
        checkpoint: None,
        s_learner: None,
        w_learner: None,
    };
    let output = directory.join("genesis-checkpoint.json");
    write_flat_v9_portable_genesis_v1(&FlatV9PortableGenesisRequestV1 {
        schema: V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1.into(),
        source: genesis_source,
        output_checkpoint: output.clone(),
    })?;
    let bytes = std::fs::read(&output).map_err(err)?;
    Ok(D9ExportV1 {
        schema: D9_EXPORT_SCHEMA_V1.into(),
        source: ExpandedModelSourceV1 {
            play_import,
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V9.into(),
                expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V9.into(),
            },
            checkpoint: Some(PinnedFileV1 {
                path: output,
                sha256: crate::cube_read_plan_v1::sha256_hex(&bytes),
            }),
            s_learner: None,
            w_learner: None,
        },
        card_semantics: None,
        source_binary_sha256: source_binary_sha256.to_owned(),
    })
}
