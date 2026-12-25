//! FlatV9 action coverage for the Cube Gate 1 candidate (design
//! `FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md`, families I, L, S, W and P).
//!
//! Every scenario plays real engine entries in a Cube engine-windows session
//! for both seats and records two outcomes of each decision it visits: the
//! FlatV9 tensors and pairing (or the exact refusal), and the predecessor
//! outcome, the shared FlatV4-generation encode outside the V9 scope that
//! FlatV4, V7 and V8 scoring of the same Cube session read (design v8 B3,
//! B7). The family tests assert that FlatV9 encodes every visited decision
//! and that the predecessor refuses exactly the decisions the base of this
//! change refused, with the base's errors. The zero-instance controls pin a
//! SHA-256 of every tensor and pairing they visit, so a change to their
//! bytes fails them.
//!
//! Every visited decision is written for the Python reference to
//! `MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT` when it is set: its observation,
//! menu and, when FlatV9 encodes it, every tensor. The Python half is
//! `python/tests/test_features_v12_action_coverage.py`.

use super::{assert_shared_observation_v1, decision_v1, OwnedV1};
use crate::engine::{self, Action, Decision};
use crate::event::{propose_and_commit, propose_and_commit_batch, ProposedEvent};
use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::flat_policy_v4::FlatDecisionEncoderV4;
use crate::flat_policy_v6::FlatScoringDecisionViewV9;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::native_flat_tensorizer_v2::{NativeFlatDecisionTensorV2, NativeFlatTensorErrorV2};
use crate::native_flat_tensorizer_v4::{NativeFlatDecisionTensorV4, NativeFlatTensorizerV4};
use crate::native_flat_tensorizer_v7::NativeFlatTensorizerV7;
use crate::native_flat_tensorizer_v8::NativeFlatTensorizerV8;
use crate::native_flat_tensorizer_v9::NativeFlatTensorizerV9;
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::rl::{ActionSemanticV1, PlayerSeatV1, TargetRefV1};
use crate::rl_session::FlatActionDecisionSliceErrorV1 as A;
use crate::rl_session::{FastActorSessionV1, FlatActionDecisionSliceErrorV1};
use crate::state::{GameState, Step, Zone};
use sha2::{Digest, Sha256};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

// ---- Outcomes and traces -----------------------------------------------------

/// The FlatV9 outcome of one live decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutcomeV1 {
    Encodes,
    Refuses(FlatDecisionErrorV2),
    TensorRefuses(NativeFlatTensorErrorV2),
}

const fn action_v1(error: FlatActionDecisionSliceErrorV1) -> OutcomeV1 {
    OutcomeV1::Refuses(FlatDecisionErrorV2::Action(error))
}

const OBSERVATION_V1: OutcomeV1 = OutcomeV1::Refuses(FlatDecisionErrorV2::ObservationContract);

/// The B21 negatives inject a leak or a refusal into the scorer's output.
type B21ProbeV1 = fn(&FastActorSessionV1, &mut NativeFlatDecisionTensorV2) -> Result<(), OutcomeV1>;

thread_local! {
    static B21_PROBE_V1: std::cell::Cell<Option<B21ProbeV1>> = const { std::cell::Cell::new(None) };
}

/// The live decision's FlatV9 tensors and pairing (as `v9_tensors_v1`), or
/// the encoder's or the tensorizer's refusal.
fn encode_v1(
    session: &FastActorSessionV1,
) -> Result<(NativeFlatDecisionTensorV2, Vec<i64>), OutcomeV1> {
    assert_shared_observation_v1(session);
    let mut owned = OwnedV1::default();
    let decision = session
        .encode_current_flat_scoring_decision_owned_v9(
            decision_v1(session),
            &mut FlatDecisionEncoderV4::default(),
            &mut owned.buffers(),
        )
        .map_err(OutcomeV1::Refuses)?;
    let (mut tensor, mut pairs) = (NativeFlatDecisionTensorV2::default(), Vec::new());
    NativeFlatTensorizerV9::default()
        .fill(
            FlatScoringDecisionViewV9 {
                v4: owned.view(&decision.v4),
                columns: &decision.columns,
            },
            &mut tensor,
            &mut pairs,
        )
        .map_err(OutcomeV1::TensorRefuses)?;
    if let Some(probe) = B21_PROBE_V1.with(std::cell::Cell::get) {
        probe(session, &mut tensor)?;
    }
    Ok((tensor, pairs))
}

fn hash_floats_v1(hasher: &mut Sha256, name: &str, values: &[f32]) {
    hasher.update(name.as_bytes());
    hasher.update((values.len() as u64).to_le_bytes());
    for value in values {
        hasher.update(value.to_bits().to_le_bytes());
    }
}

fn hash_ints_v1(hasher: &mut Sha256, name: &str, values: &[i64]) {
    hasher.update(name.as_bytes());
    hasher.update((values.len() as u64).to_le_bytes());
    for value in values {
        hasher.update(value.to_le_bytes());
    }
}

/// SHA-256 of every FlatV9 input tensor and the pairing, in a fixed order.
fn tensor_digest_v1(tensor: &NativeFlatDecisionTensorV2, pairs: &[i64]) -> String {
    let mut hasher = Sha256::new();
    hash_floats_v1(&mut hasher, "state", &tensor.state);
    hash_floats_v1(&mut hasher, "object_features", &tensor.object_features);
    hash_ints_v1(&mut hasher, "object_card_ids", &tensor.object_card_ids);
    hash_ints_v1(&mut hasher, "object_groups", &tensor.object_groups);
    hash_ints_v1(&mut hasher, "object_node_ids", &tensor.object_node_ids);
    hash_floats_v1(&mut hasher, "edge_features", &tensor.edge_features);
    hash_ints_v1(
        &mut hasher,
        "edge_source_indices",
        &tensor.edge_source_indices,
    );
    hash_ints_v1(
        &mut hasher,
        "edge_target_indices",
        &tensor.edge_target_indices,
    );
    hash_floats_v1(&mut hasher, "action_features", &tensor.action_features);
    hash_floats_v1(
        &mut hasher,
        "action_ref_features",
        &tensor.action_ref_features,
    );
    hash_ints_v1(
        &mut hasher,
        "action_ref_card_ids",
        &tensor.action_ref_card_ids,
    );
    hash_ints_v1(
        &mut hasher,
        "action_ref_action_indices",
        &tensor.action_ref_action_indices,
    );
    hash_ints_v1(
        &mut hasher,
        "action_ref_node_indices",
        &tensor.action_ref_node_indices,
    );
    hash_ints_v1(&mut hasher, "pairing_node_indices", pairs);
    format!("{:x}", hasher.finalize())
}

/// The distinct action kinds of a menu, in order, and its size.
fn menu_label_v1(menu: &[ActionSemanticV1]) -> String {
    let mut kinds: Vec<String> = Vec::new();
    for row in menu {
        let value = serde_json::to_value(row).unwrap();
        let kind = value["action_kind"].as_str().unwrap().to_owned();
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    format!("{} x{}", kinds.join("+"), menu.len())
}

/// The SHA-256 of a menu's rows in JSON: the exact decision a recorded visit
/// names (its targets and options included), where `menu_label_v1` names
/// only the row kinds and count. The rehearsal recorder writes the same.
fn menu_sha256_v1(menu: &[ActionSemanticV1]) -> String {
    crate::flat_policy_v6::recorder_v1::menu_sha256_v1(menu)
}

fn player_of_v1(seat: PlayerSeatV1) -> PlayerId {
    if seat == PlayerSeatV1::from(PlayerId::P0) {
        PlayerId::P0
    } else {
        PlayerId::P1
    }
}

/// Whether `session`'s live decision is one A4 admits for S: a stack entry
/// targets a stack entry, or the menu offers one (rule H's scope, design v8
/// A3 rule 2).
fn s_visit_v1(session: &FastActorSessionV1, menu: &[ActionSemanticV1]) -> bool {
    session.game_state().stack.iter().any(|item| {
        item.targets
            .iter()
            .any(|target| matches!(target, crate::state::Target::StackItem(_)))
    }) || menu.iter().any(|row| {
        matches!(
            row,
            ActionSemanticV1::ChooseTarget {
                target: TargetRefV1::StackItem { .. },
                ..
            }
        )
    })
}

/// One visited decision.
struct VisitV1 {
    step: u64,
    /// The answers given earlier within this physical decision (a partially
    /// selected trigger order, a combat inclusion prefix): replaying them on
    /// the decision's state reaches this exact decision.
    substeps: Vec<u32>,
    /// The decision's actor relative to the scenario's actor.
    seat: &'static str,
    menu: String,
    /// `menu_sha256_v1` of the visited menu.
    menu_sha256: String,
    /// The decision's physical decision id, substep index and count.
    physical_decision_id: u64,
    substep_index: u32,
    substep_count: u32,
    outcome: OutcomeV1,
    /// The predecessor outcome: the FlatV4-generation encode outside the V9
    /// scope (design v8 B3, B7).
    predecessor: OutcomeV1,
    /// A decision A4 admits for S: a stack entry targets a stack entry, or
    /// the menu offers one (rule H's scope, design v8 A3 rule 2).
    stack_targets: bool,
    /// For a refusal: the Cube extension guard text (stage 1) or the
    /// recording-only V4 input diagnosis (later stages).
    detail: String,
    digest: Option<String>,
    /// The label, outcome, observation (when it builds), menu and, when
    /// FlatV9 encodes, every tensor, for the Python reference.
    export: Option<serde_json::Value>,
    /// Design v8 B3: FlatV9, FlatV4, FlatV7, FlatV8 and FlatV3 on the live
    /// decision, at its own substep, as the base matrix records them (the
    /// base recorder replays the visit's substeps; final review, finding 3).
    live: ScorersV1,
    /// The visited state, kept only while the B3 corpus is being recorded.
    corpus_state: Option<GameState>,
    /// The row answered at this decision, if the run answered it.
    answer: Option<u32>,
}

/// A scenario's session and the decisions it visited.
struct RunV1 {
    label: String,
    actor: PlayerId,
    /// The session settings its record replays under
    /// (`recorded_template_v1`).
    session_kind: &'static str,
    session: FastActorSessionV1,
    visits: Vec<VisitV1>,
    /// B21 failures: (step, detail) of each admitted decision for which a
    /// rebuild, renumbering or hidden-card substitution changes the result.
    invariance: Vec<(u64, String)>,
    /// Parity exports of the renumbered admitted states (B21).
    extra_exports: Vec<serde_json::Value>,
    /// Every answer given, with its physical decision id.
    answers: Vec<(u64, u32)>,
}

impl RunV1 {
    fn new(label: String, actor: PlayerId, state: GameState) -> Self {
        Self::with_session(
            label,
            actor,
            FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state),
        )
    }

    fn with_session(label: String, actor: PlayerId, session: FastActorSessionV1) -> Self {
        Self::with_session_kind(label, actor, session, SESSION_FIXTURE_V1)
    }

    /// A run on a session from the production Cube reset carrying `state`,
    /// which `cube_ready_v1` derived from that reset (`cube_session_v1`;
    /// C/R addendum v3 Part B).
    fn cube(label: String, actor: PlayerId, state: GameState) -> Self {
        Self::with_session_kind(label, actor, cube_session_v1(state), SESSION_CUBE_RESET_V1)
    }

    fn with_session_kind(
        label: String,
        actor: PlayerId,
        session: FastActorSessionV1,
        session_kind: &'static str,
    ) -> Self {
        Self {
            label,
            actor,
            session_kind,
            session,
            visits: Vec::new(),
            invariance: Vec::new(),
            extra_exports: Vec::new(),
            answers: Vec::new(),
        }
    }

    fn state(&self) -> &GameState {
        self.session.game_state()
    }

    fn menu(&self) -> Vec<ActionSemanticV1> {
        self.session
            .diagnostic_current_action_semantics()
            .unwrap_or_else(|| panic!("{}: no live menu\n{}", self.label, self.text()))
    }

    /// Records the live decision's outcome (once per decision).
    fn visit(&mut self) -> OutcomeV1 {
        let d = decision_v1(&self.session);
        if let Some(last) = self.visits.last() {
            if last.step == d.step {
                return last.outcome;
            }
        }
        let menu = self.menu();
        let encoded = encode_v1(&self.session);
        let outcome = match &encoded {
            Ok(_) => OutcomeV1::Encodes,
            Err(outcome) => *outcome,
        };
        let digest = encoded
            .as_ref()
            .ok()
            .map(|(tensor, pairs)| tensor_digest_v1(tensor, pairs));
        let acting = player_of_v1(d.acting_player);
        let seat = if acting == self.actor {
            "actor"
        } else {
            "opponent"
        };
        let label = menu_label_v1(&menu);
        let menu_sha256 = menu_sha256_v1(&menu);
        let predecessor = predecessor_v1(&self.session);
        let stack_targets = s_visit_v1(&self.session, &menu);
        let substeps: Vec<u32> = self
            .answers
            .iter()
            .filter(|(physical, _)| *physical == d.physical_decision_id)
            .map(|(_, index)| *index)
            .collect();
        let case_label = format!("{}/{}/step-{}", self.label, seat, d.step);
        if let Some(live) = digest
            .as_deref()
            .filter(|_| predecessor != OutcomeV1::Encodes)
        {
            let export = std::env::var_os("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT")
                .map(|_| (case_label.as_str(), &mut self.extra_exports));
            if let Err(detail) =
                check_b21_v1(&self.session, Some(live), stack_targets, &substeps, export)
            {
                self.invariance.push((d.step, detail));
            }
        }
        let (detail, export) = if encoded.is_ok() {
            // `admitted`: a decision only FlatV9 admits, where the Python
            // reference must match; elsewhere it may keep the frozen
            // chain's own refusals of rows outside v8's family P.
            let admitted = predecessor != OutcomeV1::Encodes;
            let export = case_export_v1(&self.session, case_label).map(|mut value| {
                value["admitted"] = serde_json::Value::Bool(admitted);
                value
            });
            (String::new(), export)
        } else {
            let detail = if outcome == action_v1(A::CorruptCurrentBinding) {
                match crate::rl::policy_observation_extensions_cube_v1(self.state(), acting) {
                    Err(error) => format!("extensions: {}", error.0),
                    Ok(_) => "extensions build; another stage 1 check refused".into(),
                }
            } else {
                self.session.diagnose_current_decision_input_v4(d)
            };
            let (observation, legal_actions) = python_input_v1(&self.session);
            let export = serde_json::json!({
                "label": case_label,
                "rust": format!("{outcome:?}"),
                "menu": label,
                "observation": observation,
                "legal_actions": legal_actions,
            });
            (detail, Some(export))
        };
        let live = scorers_v1(&self.session);
        let corpus_state = b3_corpus_dir_v1().map(|_| self.state().clone());
        self.visits.push(VisitV1 {
            step: d.step,
            substeps,
            seat,
            menu: label,
            menu_sha256,
            physical_decision_id: d.physical_decision_id,
            substep_index: d.substep_index,
            substep_count: d.substep_count,
            outcome,
            predecessor,
            stack_targets,
            detail,
            digest,
            export,
            live,
            corpus_state,
            answer: None,
        });
        outcome
    }

    /// Visits the live decision and answers with row `index`.
    fn answer(&mut self, index: usize) {
        self.visit();
        let d = decision_v1(&self.session);
        if let Some(visit) = self.visits.last_mut().filter(|visit| visit.step == d.step) {
            visit.answer = Some(u32::try_from(index).unwrap());
        }
        self.answers
            .push((d.physical_decision_id, u32::try_from(index).unwrap()));
        if let Err(error) = self
            .session
            .step(d.episode_id, d.step, u32::try_from(index).unwrap())
        {
            panic!(
                "{}: answering row {index} failed: {error:?}\n{}",
                self.label,
                self.text()
            );
        }
    }

    /// Visits the live decision and answers with the first row `pick` accepts.
    fn take(&mut self, what: &str, pick: impl Fn(&ActionSemanticV1) -> bool) {
        let menu = self.menu();
        match menu.iter().position(pick) {
            Some(index) => self.answer(index),
            None => panic!(
                "{}: {what} is not in the live menu {menu:#?}\n{}",
                self.label,
                self.text()
            ),
        }
    }

    /// Passes priority until `ready` accepts the live menu.
    fn pass_until(&mut self, what: &str, ready: impl Fn(&[ActionSemanticV1]) -> bool) {
        for _ in 0..32 {
            let menu = self.menu();
            if ready(menu.as_slice()) {
                return;
            }
            match menu.iter().position(is_pass_v1) {
                Some(index) => self.answer(index),
                None => panic!(
                    "{}: waiting for {what}, reached a menu without Pass {menu:#?}\n{}",
                    self.label,
                    self.text()
                ),
            }
        }
        panic!("{}: {what} never came\n{}", self.label, self.text());
    }

    /// Asserts the live menu and visits it.
    fn expect(&mut self, what: &str, ready: impl Fn(&[ActionSemanticV1]) -> bool) -> OutcomeV1 {
        let menu = self.menu();
        assert!(
            ready(menu.as_slice()),
            "{}: expected {what}, live menu {menu:#?}\n{}",
            self.label,
            self.text()
        );
        self.visit()
    }

    /// Takes a menu made only of finish rows, if that is the live menu.
    fn finish_if_offered(&mut self) {
        let menu = self.menu();
        if !menu.is_empty() && menu.iter().all(is_finish_v1) {
            self.answer(0);
        }
    }

    /// Plays on until the stack is empty, nothing is pending and the live
    /// decision is a priority decision. Each decision is answered with
    /// `answer`'s row, else Pass, else the first row.
    fn settle(&mut self, answer: impl Fn(&GameState, &[ActionSemanticV1]) -> Option<usize>) {
        for _ in 0..64 {
            let menu = self.menu();
            let state = self.state();
            let idle = state.stack.is_empty()
                && state.engine.pending_effect.is_none()
                && state.engine.pending_triggers.is_empty();
            if idle && menu.iter().any(is_pass_v1) {
                self.visit();
                return;
            }
            let index = answer(state, menu.as_slice())
                .or_else(|| menu.iter().position(is_pass_v1))
                .unwrap_or(0);
            self.answer(index);
        }
        panic!("{}: did not settle\n{}", self.label, self.text());
    }

    fn text(&self) -> String {
        let mut out = format!("trace {}\n", self.label);
        for visit in &self.visits {
            let outcome = match visit.outcome {
                OutcomeV1::Encodes => "encodes".to_string(),
                other => format!("{other:?}"),
            };
            let predecessor = match visit.predecessor {
                OutcomeV1::Encodes => "encodes".to_string(),
                other => format!("{other:?}"),
            };
            out += &format!(
                "  step {:>3} {:<8} {:<52} {} | predecessor {}",
                visit.step, visit.seat, visit.menu, outcome, predecessor
            );
            if !visit.detail.is_empty() {
                out += &format!(" | {}", visit.detail);
            }
            out += "\n";
        }
        out
    }

    /// Every FlatV9 refusal visited, as (seat, menu, outcome).
    fn refusals(&self) -> Vec<(&'static str, String, OutcomeV1)> {
        self.visits
            .iter()
            .filter(|visit| visit.outcome != OutcomeV1::Encodes)
            .map(|visit| (visit.seat, visit.menu.clone(), visit.outcome))
            .collect()
    }

    /// Every predecessor refusal visited, as (seat, menu, outcome).
    fn predecessor_refusals(&self) -> Vec<(&'static str, String, OutcomeV1)> {
        self.visits
            .iter()
            .filter(|visit| visit.predecessor != OutcomeV1::Encodes)
            .map(|visit| (visit.seat, visit.menu.clone(), visit.predecessor))
            .collect()
    }

    /// SHA-256 over the menu and tensor digest of every visited decision.
    fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        for visit in &self.visits {
            hasher.update(visit.seat.as_bytes());
            hasher.update(visit.menu.as_bytes());
            hasher.update(format!("{:?}", visit.outcome).as_bytes());
            hasher.update(visit.digest.as_deref().unwrap_or("-").as_bytes());
        }
        format!("{:x}", hasher.finalize())
    }

    fn exports(&self) -> impl Iterator<Item = serde_json::Value> + '_ {
        self.visits
            .iter()
            .filter_map(|visit| visit.export.clone())
            .chain(self.extra_exports.iter().cloned())
    }
}

/// Prints every trace, then checks that FlatV9 encodes every visited
/// decision and that the predecessor still refuses each decision the base of
/// this change refused (`base`: seat, menu and the base FlatV9 error), with
/// that error (design v8 A4, B3, B7). The predecessor refuses more than that
/// where FlatV8 refuses fields only FlatV9 relaxes; those refusals are its
/// own and unchanged.
fn assert_admitted_v1(runs: &[RunV1], base: &[(&str, &str, OutcomeV1)]) {
    for run in runs {
        eprintln!("{}", run.text());
    }
    // First, so a corpus recording covers every run whatever else fails.
    assert_base_matrix_v1(runs, Some(base));
    assert_renumbering_invariant_v1(runs);
    for run in runs {
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    }
}

/// The observation (null when it does not build) and the menu as the Python
/// reference receives them: the menu in the actor-visible frozen-source
/// form, which names a hidden or ceased pending trigger source by its frozen
/// identity as the scorer does (`actor_visible_semantics_v9`), and a staged
/// trigger order through its own exporter, which binds each occurrence's
/// wire source (`flat_v9_staged_trigger_order_json_v1`).
fn python_input_v1(session: &FastActorSessionV1) -> (serde_json::Value, Vec<serde_json::Value>) {
    let d = decision_v1(session);
    let menu = session.actor_visible_semantics_v9().unwrap_or_default();
    if matches!(
        menu.first(),
        Some(ActionSemanticV1::ChooseTriggerOrderNext { .. })
    ) {
        if let Ok(text) = session.flat_v9_staged_trigger_order_json_v1(d) {
            let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
            let legal_actions = value["legal_actions"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            return (value["observation"].take(), legal_actions);
        }
    }
    let legal_actions = menu
        .into_iter()
        .enumerate()
        .filter_map(|(index, semantic)| {
            crate::rl::make_legal_action_v5(index as u32, semantic, None).ok()
        })
        .map(|action| serde_json::to_value(action).unwrap())
        .collect();
    (
        session
            .flat_v9_observation_json_v1(d)
            .unwrap_or(serde_json::Value::Null),
        legal_actions,
    )
}

/// `observation`, which a game that keeps hands `by_name` or card by card
/// exported, without the key that names the rule by name (issue 1400). The key
/// is there exactly in a game by name, so what is left can be compared with
/// the same decision under the other rule.
pub(crate) fn without_hand_rule_v1(
    observation: &serde_json::Value,
    by_name: bool,
) -> serde_json::Value {
    let mut observation = observation.clone();
    let extension = observation["extensions"]["flat_v9"]
        .as_object_mut()
        .unwrap();
    let rule = extension.remove("hand_rule");
    assert_eq!(
        rule,
        by_name.then(|| serde_json::json!("hand_knowledge_by_name_v2"))
    );
    observation
}

/// The parity export of `session`'s live decision when FlatV9 encodes it:
/// its observation, menu and every tensor.
pub(crate) fn case_export_v1(
    session: &FastActorSessionV1,
    label: String,
) -> Option<serde_json::Value> {
    let crate::rl_session::FastActorResponseV1::Decision(_) = session.current_response() else {
        return None;
    };
    let (t, pairs) = encode_v1(session).ok()?;
    let menu = session.diagnostic_current_action_semantics()?;
    let (observation, legal_actions) = python_input_v1(session);
    assert_eq!(
        legal_actions.len(),
        menu.len(),
        "{label}: every row exports"
    );
    Some(serde_json::json!({
        "label": label,
        "rust": "Encodes",
        "menu": menu_label_v1(&menu),
        "observation": observation,
        "legal_actions": legal_actions,
        "tensor": {"state": t.state, "object_features": t.object_features,
            "object_card_ids": t.object_card_ids, "object_groups": t.object_groups,
            "object_node_ids": t.object_node_ids, "edge_features": t.edge_features,
            "edge_source_indices": t.edge_source_indices,
            "edge_target_indices": t.edge_target_indices,
            "action_features": t.action_features,
            "action_ref_features": t.action_ref_features,
            "action_ref_card_ids": t.action_ref_card_ids,
            "action_ref_action_indices": t.action_ref_action_indices,
            "action_ref_node_indices": t.action_ref_node_indices,
            "pairing_node_indices": pairs},
    }))
}

// ---- B3: predecessor scorers and the base matrix --------------------------------

/// Design v8 B3's outcomes of one decision: FlatV9, then the predecessor
/// scorers FlatV4, FlatV7 and FlatV8, each with its own encoder and
/// tensorizer, then FlatV3's encode, which reads the V3 cache B5 keeps at
/// base's result.
type ScorersV1 = [OutcomeV1; 5];

/// The B3 outcomes of `session`'s live decision.
fn scorers_v1(session: &FastActorSessionV1) -> ScorersV1 {
    let v9 = match encode_v1(session) {
        Ok(_) => OutcomeV1::Encodes,
        Err(outcome) => outcome,
    };
    let predecessor = |scorer: usize| {
        let mut owned = OwnedV1::default();
        let decision = match session.encode_current_flat_scoring_decision_owned_v4(
            decision_v1(session),
            &mut FlatDecisionEncoderV4::default(),
            &mut owned.buffers(),
        ) {
            Ok(decision) => decision,
            Err(error) => return OutcomeV1::Refuses(error),
        };
        let view = owned.view(&decision);
        let filled = match scorer {
            4 => NativeFlatTensorizerV4::default()
                .fill(view, &mut NativeFlatDecisionTensorV4::default()),
            7 => NativeFlatTensorizerV7::default()
                .fill(view, &mut NativeFlatDecisionTensorV2::default()),
            _ => NativeFlatTensorizerV8::default().fill(
                view,
                &mut NativeFlatDecisionTensorV2::default(),
                &mut Vec::new(),
            ),
        };
        filled.map_or_else(OutcomeV1::TensorRefuses, |()| OutcomeV1::Encodes)
    };
    let v3 = {
        let mut owned = OwnedV1::default();
        match session.encode_current_flat_scoring_decision_owned_v3(
            decision_v1(session),
            &mut crate::flat_policy_v3::FlatDecisionEncoderV3::default(),
            &mut owned.buffers(),
        ) {
            Ok(_) => OutcomeV1::Encodes,
            Err(error) => OutcomeV1::Refuses(error),
        }
    };
    [v9, predecessor(4), predecessor(7), predecessor(8), v3]
}

/// `MTG_KERNEL_FLAT_V9_B3_CORPUS_DIR`: while set, every run checked against
/// the base matrix writes its visited states there, one file per run, for the
/// base recorder (`data/flat_policy_v9/b3_base_matrix_v1.md`).
fn b3_corpus_dir_v1() -> Option<std::path::PathBuf> {
    std::env::var_os("MTG_KERNEL_FLAT_V9_B3_CORPUS_DIR").map(std::path::PathBuf::from)
}

/// `run`'s visited states as one corpus record: the form the base recorder
/// and the recorded-state reader (`read_recorded_states_v1`) read.
fn run_record_v1(run: &RunV1) -> serde_json::Value {
    let visits: Vec<_> = run
        .visits
        .iter()
        .enumerate()
        .map(|(index, visit)| {
            serde_json::json!({
                "index": index,
                "step": visit.step,
                "physical_decision_id": visit.physical_decision_id,
                "substep_index": visit.substep_index,
                "substep_count": visit.substep_count,
                "seat": visit.seat,
                "menu": visit.menu,
                "menu_sha256": visit.menu_sha256,
                "substeps": visit.substeps,
                // Record the live results before any base-matrix update.
                // Replay and assertions still use the state and independent baseline.
                "live_outcomes": visit.live.map(|outcome| format!("{outcome:?}")),
                "live_v9_digest": visit.digest,
                "state": visit.corpus_state,
                "answer": visit.answer,
            })
        })
        .collect();
    // Every run plays a Cube session with engine windows: a fixture session
    // (`RunV1::new`) or one from the production Cube reset (`RunV1::cube`);
    // `recorded_template_v1` rebuilds each kind.
    serde_json::json!({
        "label": run.label,
        "session": run.session_kind,
        "visits": visits,
        "visit_count": run.visits.len(),
        "end": {"status": "fixture", "refusal": null, "error": null},
    })
}

/// The base matrix: for each run label, the B3 outcomes the base of this
/// change gave at each visited decision, rebuilt from its state with the
/// visit's substeps replayed, so at the live decision's own substep. Read
/// when the tests run, so a regenerated matrix needs no rebuild.
fn b3_base_matrix_v1() -> &'static serde_json::Value {
    static MATRIX: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    MATRIX.get_or_init(|| {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../data/flat_policy_v9/b3_base_matrix_v1.json"
        );
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    })
}

/// Design v8 B3 and the refusal-only claim, exactly, against the base
/// matrix, on the live decisions (final review, finding 3): at every visited
/// decision the FlatV4, FlatV7, FlatV8 and FlatV3 scorers return the base's
/// outcome, every base success keeps the base's FlatV9 tensors byte for byte
/// (the live digest), and the base FlatV9 refused exactly the decisions in
/// `base` (seat, menu and error, in order). While the corpus is recorded the
/// runs are written instead.
fn assert_base_matrix_v1(runs: &[RunV1], base: Option<&[(&str, &str, OutcomeV1)]>) {
    if let Some(dir) = b3_corpus_dir_v1() {
        std::fs::create_dir_all(&dir).unwrap();
        for run in runs {
            std::fs::write(
                dir.join(format!("{}.json", run.label)),
                serde_json::to_vec(&run_record_v1(run)).unwrap(),
            )
            .unwrap();
        }
        return;
    }
    for run in runs {
        let expected = b3_base_matrix_v1()["runs"]
            .get(&run.label)
            .and_then(serde_json::Value::as_array)
            .unwrap_or_else(|| panic!("{}: not in the B3 base matrix", run.label));
        assert_eq!(
            expected.len(),
            run.visits.len(),
            "{}: visits\n{}",
            run.label,
            run.text()
        );
        let mut base_refusals = Vec::new();
        for (visit, entry) in run.visits.iter().zip(expected) {
            let outcomes: Vec<String> = visit
                .live
                .iter()
                .map(|outcome| format!("{outcome:?}"))
                .collect();
            let wanted: Vec<String> = entry["outcomes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|outcome| outcome.as_str().unwrap().to_owned())
                .collect();
            assert_eq!(entry["step"].as_u64(), Some(visit.step), "{}", run.label);
            assert_eq!(
                outcomes.get(1..),
                wanted.get(1..),
                "{} step {}: B3 and B5, FlatV4, FlatV7, FlatV8 and FlatV3 must return the base's \
                 outcome\n{}",
                run.label,
                visit.step,
                run.text()
            );
            if wanted.first().is_some_and(|outcome| outcome == "Encodes") {
                // A base success keeps its FlatV9 tensors and pairing byte
                // for byte, at the live decision.
                assert_eq!(
                    visit.digest.as_deref(),
                    entry["v9_digest"].as_str(),
                    "{} step {}: a base success's FlatV9 tensors changed\n{}",
                    run.label,
                    visit.step,
                    run.text()
                );
                // Design v8 A4 and B24: the new transport fields appear only
                // where the base refuses.
                let extensions = visit
                    .export
                    .as_ref()
                    .and_then(|export| export["observation"].get("extensions"))
                    .unwrap_or_else(|| {
                        panic!(
                            "{} step {}: a base success exports no observation\n{}",
                            run.label,
                            visit.step,
                            run.text()
                        )
                    });
                for field in [
                    "interposed_effect_choice",
                    "ward_life_payments",
                    "departed_hideaway_links",
                    "copy_entry_choice",
                ] {
                    assert!(
                        extensions
                            .get("flat_v9")
                            .and_then(|v9| v9.get(field))
                            .is_none(),
                        "{} step {}: a base success carries {field}\n{}",
                        run.label,
                        visit.step,
                        run.text()
                    );
                }
            }
            if let Some(v9) = wanted.first().filter(|outcome| *outcome != "Encodes") {
                base_refusals.push((visit.seat, visit.menu.clone(), v9.clone()));
            }
        }
        if let Some(base) = base {
            let listed: Vec<_> = base
                .iter()
                .map(|(seat, menu, outcome)| (*seat, (*menu).to_owned(), format!("{outcome:?}")))
                .collect();
            assert_eq!(
                base_refusals,
                listed,
                "{}: the base FlatV9 refusals\n{}",
                run.label,
                run.text()
            );
        }
    }
}

/// The predecessor outcome of the live decision: the shared
/// FlatV4-generation encode outside the V9 scope, which FlatV4, V7 and V8
/// scoring of a Cube session read (design v8 B3).
fn predecessor_v1(session: &FastActorSessionV1) -> OutcomeV1 {
    let mut owned = OwnedV1::default();
    match session.encode_current_flat_scoring_decision_owned_v4(
        decision_v1(session),
        &mut FlatDecisionEncoderV4::default(),
        &mut owned.buffers(),
    ) {
        Ok(_) => OutcomeV1::Encodes,
        Err(error) => OutcomeV1::Refuses(error),
    }
}

/// The zero-instance controls' digests on the base of this change, by label.
const PINNED_ZERO_DIGESTS_V1: &[(&str, &str)] = &[
    (
        "zero-flash-plain-p0",
        "6b229d908255a0638672f2ed3017154169c947199084e89d996e2aa88e0601f9",
    ),
    (
        "zero-flash-plain-p1",
        "6b229d908255a0638672f2ed3017154169c947199084e89d996e2aa88e0601f9",
    ),
    (
        "zero-brainstorm-p0",
        "357d9bc07df9f513de51fdabe8c1cd27a02ad079d0401f084e21ea29074b9b0a",
    ),
    (
        "zero-brainstorm-p1",
        "357d9bc07df9f513de51fdabe8c1cd27a02ad079d0401f084e21ea29074b9b0a",
    ),
    (
        "zero-mox-diamond-land-p0",
        "aadea24212cc6a436b2ec76a2cb58929547c5eba6917820c9845653975670d11",
    ),
    (
        "zero-mox-diamond-land-p1",
        "aadea24212cc6a436b2ec76a2cb58929547c5eba6917820c9845653975670d11",
    ),
    (
        "zero-single-legend-p0",
        "8d96bdcec32fd48c32635619f43bf133635d27b4443bfc01759daa25c1985529",
    ),
    (
        "zero-single-legend-p1",
        "8d96bdcec32fd48c32635619f43bf133635d27b4443bfc01759daa25c1985529",
    ),
    (
        "zero-tidebinder-p0",
        "44852f23f628a50efe6277948d64c39eb69349237df96df85a05d21f1711ef10",
    ),
    (
        "zero-tidebinder-p1",
        "44852f23f628a50efe6277948d64c39eb69349237df96df85a05d21f1711ef10",
    ),
    // The Bolt's target menu lists the players in absolute seat order.
    (
        "zero-kappa-bolt-p0",
        "9dfc4a1b095cf6a7c872948d506f88eae6dd0870e1698e7428ca3326db5d3e1d",
    ),
    (
        "zero-kappa-bolt-p1",
        "6f01fa3bf73c4c020238001e3c04c4f5cfd6dea7671fba543213cebd02aeb783",
    ),
];

/// Prints every trace, requires every visited decision to encode, and pins
/// each run's digest.
fn assert_zero_controls_v1(runs: &[RunV1]) {
    for run in runs {
        eprintln!("{}digest {} {}\n", run.text(), run.label, run.digest());
    }
    for run in runs {
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
        let digest = run.digest();
        let pinned = PINNED_ZERO_DIGESTS_V1
            .iter()
            .find(|(label, _)| *label == run.label)
            .map(|(_, digest)| *digest);
        assert_eq!(
            pinned,
            Some(digest.as_str()),
            "zero control {} is not byte-identical\n{}",
            run.label,
            run.text()
        );
    }
}

// ---- Fixture helpers ---------------------------------------------------------

/// `actor`'s first main phase with eight Forests in each library and the
/// FlatV9 history on, as in `flat_v9_live_guard_tests.rs`.
fn ready_v1(actor: PlayerId) -> GameState {
    let mut state = ready_state_for(actor);
    for seat in SEATS {
        for _ in 0..8 {
            put(&mut state, seat, "Forest", Zone::Library);
        }
    }
    crate::flat_v9_history_v1::enable_v1(&mut state);
    state
}

/// The session kind of a fixture session with engine windows (`RunV1::new`).
const SESSION_FIXTURE_V1: &str = "cube-engine-windows-fixture";

/// The session kind of a session from the production Cube reset
/// (`RunV1::cube`, `cube_reset_v1`).
const SESSION_CUBE_RESET_V1: &str = "cube-production-reset";

/// The production Cube reset with engine windows, as the T13 panel's
/// episodes play it (`expanded_deck_training_v1.rs` `episode_session_v1`
/// with London mulligans; `recorder_v1::SESSION_T13_V1`):
/// `reset_cube_pauper_london_windows_deck_format_v1` with `active` starting,
/// two 40-card Forest decks dealt and shuffled with their opening hands and
/// hand knowledge by object, learned London mulligans, engine windows for
/// both seats, the Limited40 format (which sets the staged trigger order of
/// a large group) and a stack cap of 128. Both seats keep their opening
/// hands, so the session stands at its first in-game decision. The C/R
/// addendum's fixture setting (v3 Part B: "on a session from the production
/// Cube reset").
fn cube_reset_v1(active: PlayerId) -> FastActorSessionV1 {
    let forest = crate::card_def::card_id_by_name("Forest").unwrap();
    let mut session = FastActorSessionV1::reset_cube_pauper_london_windows_deck_format_v1(
        11,
        2029,
        16_384,
        32_768,
        ["cube-reset-p0".to_string(), "cube-reset-p1".to_string()],
        [vec![forest; 40], vec![forest; 40]],
        active,
        [crate::rl_session::pauper_london_v1::PauperMulliganModeV1::Learned; 2],
        [crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1; 2],
        Some(crate::sideboard::DeckFormatV1::Limited40V1),
        false,
    )
    .unwrap();
    session.set_max_stack_objects(Some(128));
    let london = |row: &ActionSemanticV1| {
        matches!(
            row,
            ActionSemanticV1::ChooseLondonMulligan { .. }
                | ActionSemanticV1::ChooseLondonBottom { .. }
        )
    };
    for _ in 0..2 {
        let menu = session.diagnostic_current_action_semantics().unwrap();
        let keep = menu
            .iter()
            .position(|row| {
                matches!(
                    row,
                    ActionSemanticV1::ChooseLondonMulligan {
                        mulligan: false,
                        ..
                    }
                )
            })
            .expect("each seat keeps its opening hand");
        let d = decision_v1(&session);
        session
            .step(d.episode_id, d.step, u32::try_from(keep).unwrap())
            .unwrap();
    }
    let menu = session.diagnostic_current_action_semantics().unwrap();
    assert!(!menu.iter().any(london), "the game has begun");
    session
}

/// `actor`'s first main phase on the production Cube reset's state
/// (`cube_reset_v1`): 33 Forests in each library and seven in each hand,
/// known by object, never by name, with the FlatV9 history on. A fixture
/// adds its cards to this state and plays it on `cube_session_v1`.
fn cube_ready_v1(actor: PlayerId) -> GameState {
    let session = cube_reset_v1(actor);
    let mut state = session.game_state().clone();
    assert!(!state.hand_knowledge_by_name_v2);
    for seat in SEATS {
        assert_eq!(state.players[seat.index()].hand.len(), 7);
        assert_eq!(state.players[seat.index()].library.len(), 33);
    }
    state.step = Step::Main1;
    state.active_player = actor;
    state.priority_player = actor;
    if state.flat_v9_history_v1.is_none() {
        crate::flat_v9_history_v1::enable_v1(&mut state);
    }
    state
}

/// `state`, derived from `cube_ready_v1`, presented as a session from the
/// production Cube reset: the reset's own session with its deck ids,
/// limits, engine windows, Limited40 trigger order and Cube contract,
/// carrying `state` (`rebuilt_with_state_v1`).
fn cube_session_v1(state: GameState) -> FastActorSessionV1 {
    cube_reset_v1(state.active_player)
        .rebuilt_with_state_v1(state, &std::collections::BTreeMap::new())
}

fn add_mana_v1(state: &mut GameState, seat: PlayerId, mana: &[(ManaColor, u8)]) {
    for &(color, amount) in mana {
        state.players[seat.index()].mana_pool[color.pool_index()] += amount;
    }
}

fn label_v1(name: &str, actor: PlayerId) -> String {
    format!("{name}-p{}", actor.index())
}

fn is_pass_v1(row: &ActionSemanticV1) -> bool {
    matches!(row, ActionSemanticV1::Pass { .. })
}

fn is_finish_v1(row: &ActionSemanticV1) -> bool {
    matches!(
        row,
        ActionSemanticV1::FinishTargetSelection { .. }
            | ActionSemanticV1::FinishEffectSelection { .. }
    )
}

fn cast_v1(card: ObjectId) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| matches!(row, ActionSemanticV1::CastSpell { source, .. } if source.arena_id == card.0)
}

fn activate_v1(card: ObjectId, ordinal: Option<u8>) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| {
        matches!(row, ActionSemanticV1::ActivateAbility { source, ability_index, .. }
            if source.arena_id == card.0 && ordinal.is_none_or(|ordinal| *ability_index == ordinal))
    }
}

/// A spell, ability or effect target row naming `card`.
fn object_target_v1(card: ObjectId) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| {
        matches!(row, ActionSemanticV1::ChooseTarget { target: TargetRefV1::Object { object }, .. }
            | ActionSemanticV1::ChooseEffectTarget { target: TargetRefV1::Object { object }, .. }
            if object.arena_id == card.0)
    }
}

fn player_target_v1(seat: PlayerId) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| {
        matches!(row, ActionSemanticV1::ChooseTarget { target: TargetRefV1::Player { player }, .. }
            if *player == PlayerSeatV1::from(seat))
    }
}

/// A target row naming a stack item whose source is `card`.
fn stack_target_v1(card: ObjectId) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| {
        matches!(row, ActionSemanticV1::ChooseTarget { target: TargetRefV1::StackItem { source, .. }, .. }
            if source.arena_id == card.0)
    }
}

/// Every row is one of `source`'s `count` effect options (generic options or
/// the color relabel).
fn options_of_v1(menu: &[ActionSemanticV1], source: ObjectId, count: u16) -> bool {
    menu.len() == usize::from(count)
        && menu.iter().all(|row| match row {
            ActionSemanticV1::ChooseEffectOption {
                source: own,
                option_count,
                ..
            } => own.arena_id == source.0 && *option_count == count,
            ActionSemanticV1::ChooseEffectColor { source: own, .. } => own.arena_id == source.0,
            _ => false,
        })
}

fn legend_menu_v1(menu: &[ActionSemanticV1], count: usize) -> bool {
    menu.len() == count
        && menu.iter().all(|row| {
            matches!(row, ActionSemanticV1::ChooseLegendPermanent { candidates, .. }
                if candidates.len() == count)
        })
}

fn keep_v1(card: ObjectId) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| matches!(row, ActionSemanticV1::ChooseLegendPermanent { keep, .. } if keep.arena_id == card.0)
}

fn boolean_v1(menu: &[ActionSemanticV1], value: bool) -> Option<usize> {
    menu.iter().position(
        |row| matches!(row, ActionSemanticV1::ChooseEffectBoolean { value: own, .. } if *own == value),
    )
}

/// The effect source the live menu's rows name, if they name one.
fn effect_source_v1(menu: &[ActionSemanticV1]) -> Option<ObjectId> {
    menu.iter().find_map(|row| match row {
        ActionSemanticV1::ChooseEffectOption { source, .. }
        | ActionSemanticV1::ChooseEffectTarget { source, .. }
        | ActionSemanticV1::FinishEffectSelection { source, .. } => Some(ObjectId(source.arena_id)),
        _ => None,
    })
}

/// Answers an entering clone's copy menu with `donor`: a copy entry under a
/// resolving effect offers the donors as effect targets
/// (`copy_entry_v1.rs`), an ordinary entry offers numbered options with the
/// donor as the only candidate (`eternal_cube_c8b_v1.rs`, option 0 declines).
fn choose_copy_v1(run: &mut RunV1, entering: ObjectId, donor: ObjectId) {
    let menu = run.menu();
    if let Some(index) = menu.iter().position(object_target_v1(donor)) {
        run.answer(index);
        run.finish_if_offered();
        return;
    }
    assert!(
        menu.iter().all(
            |row| matches!(row, ActionSemanticV1::ChooseEffectOption { source, .. }
            if source.arena_id == entering.0)
        ),
        "{}: expected the copy menu of {entering:?}, live menu {menu:#?}\n{}",
        run.label,
        run.text()
    );
    run.answer(1);
}

// ---- Family I: interposed effect authority -----------------------------------

/// Flash puts Painter's Servant onto the battlefield. Painter's color menu
/// is issued while Flash's pay-or-sacrifice continuation is suspended
/// (design 5.1); Flash's own choice then pays or sacrifices.
fn flash_painter_v1(actor: PlayerId, pay: bool) -> RunV1 {
    let mut state = ready_v1(actor);
    let flash = put(&mut state, actor, "Flash", Zone::Hand);
    let painter = put(&mut state, actor, "Painter's Servant", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 2)]);
    let name = if pay {
        "flash-painter-pay"
    } else {
        "flash-painter-sacrifice"
    };
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    run.take("cast Flash", cast_v1(flash));
    run.pass_until("Flash's creature choice", |menu| {
        menu.iter().any(object_target_v1(painter))
    });
    run.take("put Painter's Servant", object_target_v1(painter));
    run.finish_if_offered();
    run.expect("Painter's color menu", |menu| {
        options_of_v1(menu, painter, 5)
    });
    run.answer(0);
    run.expect("Flash's pay-or-sacrifice menu", |menu| {
        options_of_v1(menu, flash, 2)
    });
    run.answer(if pay { 0 } else { 1 });
    run.settle(|_, _| None);
    let zone = run.state().objects.get(painter).zone;
    let expected = if pay {
        Zone::Battlefield
    } else {
        Zone::Graveyard
    };
    assert_eq!(zone, expected, "{}", run.text());
    run
}

/// Several instances: Painter's Servant entered and chose its color, then
/// Flash puts Phantasmal Image, which copies Painter (the copy menu) and
/// chooses a color (the copied as-enters choice), both while Flash is
/// suspended; Flash then sacrifices the copy.
fn flash_image_painter_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let painter = put(&mut state, actor, "Painter's Servant", Zone::Hand);
    let flash = put(&mut state, actor, "Flash", Zone::Hand);
    let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 2), (ManaColor::C, 2)]);
    let mut run = RunV1::new(label_v1("flash-image-painter", actor), actor, state);
    run.take("cast Painter's Servant", cast_v1(painter));
    run.pass_until("Painter's own color menu", |menu| {
        options_of_v1(menu, painter, 5)
    });
    run.answer(0);
    run.settle(|_, _| None);
    run.take("cast Flash", cast_v1(flash));
    run.pass_until("Flash's creature choice", |menu| {
        menu.iter().any(object_target_v1(image))
    });
    run.take("put Phantasmal Image", object_target_v1(image));
    run.finish_if_offered();
    run.visit();
    choose_copy_v1(&mut run, image, painter);
    run.expect("the copy's color menu", |menu| {
        options_of_v1(menu, image, 5)
    });
    run.answer(1);
    run.expect("Flash's pay-or-sacrifice menu", |menu| {
        options_of_v1(menu, flash, 2)
    });
    run.answer(1);
    run.settle(|_, _| None);
    assert_eq!(
        run.state().objects.get(image).zone,
        Zone::Graveyard,
        "{}",
        run.text()
    );
    run
}

/// Brainstorm draws Metamorphosis Fanatic as its owner's first draw of the
/// turn: the miracle reveal is issued while Brainstorm is suspended. The
/// reveal is kept hidden or made (`reveal`), Brainstorm puts back two
/// Forests, and a revealed miracle's trigger resolves with first answers.
fn brainstorm_miracle_v1(actor: PlayerId, reveal: bool) -> RunV1 {
    let mut state = ready_v1(actor);
    let fanatic = put(&mut state, actor, "Metamorphosis Fanatic", Zone::Library);
    let library = &mut state.players[actor.index()].library;
    library.retain(|&card| card != fanatic);
    library.insert(0, fanatic);
    let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
    );
    assert_eq!(state.players[actor.index()].draws_this_turn, 0);
    let name = if reveal {
        "brainstorm-miracle-reveal"
    } else {
        "brainstorm-miracle-hidden"
    };
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    run.take("cast Brainstorm", cast_v1(brainstorm));
    run.pass_until("the miracle reveal", |menu| options_of_v1(menu, fanatic, 2));
    run.answer(usize::from(reveal));
    run.settle(put_back_forests_v1);
    run
}

fn put_back_forests_v1(state: &GameState, menu: &[ActionSemanticV1]) -> Option<usize> {
    menu.iter().position(|row| {
        matches!(row, ActionSemanticV1::ChooseEffectTarget { target: TargetRefV1::Object { object }, .. }
            if state.objects.get(ObjectId(object.arena_id)).name == "Forest")
    })
}

/// Zero instances: Flash puts a creature with no entry choice (its own
/// creature choice and pay-or-sacrifice menu).
fn flash_plain_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let flash = put(&mut state, actor, "Flash", Zone::Hand);
    let ragavan = put(&mut state, actor, "Ragavan, Nimble Pilferer", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 2), (ManaColor::R, 1)]);
    let mut run = RunV1::new(label_v1("zero-flash-plain", actor), actor, state);
    run.take("cast Flash", cast_v1(flash));
    run.pass_until("Flash's creature choice", |menu| {
        menu.iter().any(object_target_v1(ragavan))
    });
    run.take("put Ragavan", object_target_v1(ragavan));
    run.finish_if_offered();
    run.expect("Flash's pay-or-sacrifice menu", |menu| {
        options_of_v1(menu, flash, 2)
    });
    run.answer(0);
    run.settle(|_, _| None);
    run
}

/// Zero instances: Brainstorm with no miracle card (its own put-back).
fn brainstorm_plain_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    let mut run = RunV1::new(label_v1("zero-brainstorm", actor), actor, state);
    run.take("cast Brainstorm", cast_v1(brainstorm));
    run.settle(put_back_forests_v1);
    run
}

/// Zero instances: Mox Diamond's own entry, discarding a land.
fn mox_diamond_land_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let mox = put(&mut state, actor, "Mox Diamond", Zone::Hand);
    put(&mut state, actor, "Forest", Zone::Hand);
    let mut run = RunV1::new(label_v1("zero-mox-diamond-land", actor), actor, state);
    run.take("cast Mox Diamond", cast_v1(mox));
    run.pass_until("Mox Diamond's entry", |menu| {
        effect_source_v1(menu) == Some(mox)
    });
    run.settle(|_, _| None);
    run
}

/// Round-1 A4 control: Tinker puts Mox Diamond onto the battlefield while the
/// actor holds no land card. Tinker's effect has finished when Mox Diamond's
/// single-option entry is issued (no effect is suspended), so the menu is Mox
/// Diamond's own: a base success that carries no interposed marker. The base
/// matrix check requires both.
fn tinker_mox_diamond_without_lands_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let tinker = put(&mut state, actor, "Tinker", Zone::Hand);
    put(&mut state, actor, "Sol Ring", Zone::Battlefield);
    let mox = put(&mut state, actor, "Mox Diamond", Zone::Library);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let mut run = RunV1::new(
        label_v1("tinker-mox-diamond-without-lands", actor),
        actor,
        state,
    );
    run.take("cast Tinker", cast_v1(tinker));
    run.pass_until("Tinker's search", |menu| {
        menu.iter().any(object_target_v1(mox))
    });
    run.take("find Mox Diamond", object_target_v1(mox));
    run.finish_if_offered();
    run.expect("Mox Diamond's single-option entry", |menu| {
        options_of_v1(menu, mox, 1)
    });
    run.answer(0);
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_coverage_i_tinker_mox_diamond_without_lands_is_not_interposed() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(tinker_mox_diamond_without_lands_v1)
        .collect();
    assert_admitted_v1(&runs, &[]);
}

#[test]
fn flat_v9_coverage_i_flash_painter_admits_the_interposed_color_menu() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                flash_painter_v1(actor, true),
                flash_painter_v1(actor, false),
            ]
        })
        .collect();
    assert_admitted_v1(
        &runs,
        &[(
            "actor",
            "choose_effect_option x5",
            action_v1(A::InvalidActionReference),
        )],
    );
}

#[test]
fn flat_v9_coverage_i_flash_image_painter_admits_the_copy_and_color_menus() {
    let runs: Vec<_> = SEATS.into_iter().map(flash_image_painter_v1).collect();
    assert_admitted_v1(
        &runs,
        &[
            (
                "actor",
                "choose_effect_option x2",
                action_v1(A::InvalidActionReference),
            ),
            (
                "actor",
                "choose_effect_option x5",
                action_v1(A::InvalidActionReference),
            ),
        ],
    );
}

#[test]
fn flat_v9_coverage_i_miracle_reveal_under_brainstorm_admits() {
    let hidden: Vec<_> = SEATS
        .into_iter()
        .map(|actor| brainstorm_miracle_v1(actor, false))
        .collect();
    assert_admitted_v1(
        &hidden,
        &[(
            "actor",
            "choose_effect_option x2",
            action_v1(A::InvalidActionReference),
        )],
    );
    let revealed: Vec<_> = SEATS
        .into_iter()
        .map(|actor| brainstorm_miracle_v1(actor, true))
        .collect();
    assert_admitted_v1(
        &revealed,
        &[(
            "actor",
            "choose_effect_option x2",
            action_v1(A::InvalidActionReference),
        )],
    );
}

#[test]
fn flat_v9_coverage_i_zero_instances_encode_unchanged() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                flash_plain_v1(actor),
                brainstorm_plain_v1(actor),
                mox_diamond_land_v1(actor),
            ]
        })
        .collect();
    assert_zero_controls_v1(&runs);
}

// ---- Family L: legend keep-one -----------------------------------------------

/// Phantasmal Image, cast normally, copies the actor's Ragavan: the legend
/// rule offers the two (design 5.2). The actor keeps the copy or the
/// original.
fn image_legend_v1(actor: PlayerId, keep_copy: bool) -> RunV1 {
    let mut state = ready_v1(actor);
    let ragavan = put(
        &mut state,
        actor,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    let name = if keep_copy {
        "image-legend-keep-copy"
    } else {
        "image-legend-keep-original"
    };
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    run.take("cast Phantasmal Image", cast_v1(image));
    run.pass_until("Image's copy menu", |menu| {
        effect_source_v1(menu) == Some(image)
    });
    choose_copy_v1(&mut run, image, ragavan);
    run.expect("the legend rule", |menu| legend_menu_v1(menu, 2));
    let (kept, gone) = if keep_copy {
        (image, ragavan)
    } else {
        (ragavan, image)
    };
    run.take("keep one", keep_v1(kept));
    run.settle(|_, _| None);
    assert_eq!(
        run.state().objects.get(gone).zone,
        Zone::Graveyard,
        "{}",
        run.text()
    );
    run
}

/// Three candidates: two Phantasmal Images enter in one simultaneous batch
/// (the engine event a resolving put produces) and both copy the actor's
/// Ragavan. Show and Tell puts at most one card per player, so it cannot
/// give one controller a three-candidate group.
fn two_images_legend_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let ragavan = put(
        &mut state,
        actor,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    let images = [0, 1].map(|_| put(&mut state, actor, "Phantasmal Image", Zone::Hand));
    propose_and_commit_batch(
        &mut state,
        images
            .iter()
            .map(|&image| ProposedEvent::zone_change(image, Zone::Battlefield))
            .collect(),
    );
    let mut run = RunV1::new(label_v1("two-images-legend", actor), actor, state);
    for _ in 0..2 {
        let menu = run.menu();
        let entering = effect_source_v1(&menu)
            .filter(|source| images.contains(source))
            .unwrap_or_else(|| {
                panic!(
                    "{}: expected an Image's copy menu, live menu {menu:#?}\n{}",
                    run.label,
                    run.text()
                )
            });
        choose_copy_v1(&mut run, entering, ragavan);
    }
    run.expect("the legend rule", |menu| legend_menu_v1(menu, 3));
    run.take("keep Ragavan", keep_v1(ragavan));
    run.settle(|_, _| None);
    for image in images {
        assert_eq!(
            run.state().objects.get(image).zone,
            Zone::Graveyard,
            "{}",
            run.text()
        );
    }
    run
}

/// Both players' groups pending: each player controls a Ragavan and puts a
/// Phantasmal Image with the actor's Show and Tell; each Image copies a
/// Ragavan, and each player keeps their original.
fn show_and_tell_legends_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let ragavans = SEATS.map(|seat| {
        put(
            &mut state,
            seat,
            "Ragavan, Nimble Pilferer",
            Zone::Battlefield,
        )
    });
    let images = SEATS.map(|seat| put(&mut state, seat, "Phantasmal Image", Zone::Hand));
    let show = put(&mut state, actor, "Show and Tell", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let mut run = RunV1::new(label_v1("show-and-tell-legends", actor), actor, state);
    run.take("cast Show and Tell", cast_v1(show));
    run.settle(|state, menu| {
        menu.iter().position(|row| match row {
            // Show and Tell's choice: each player's Image.
            ActionSemanticV1::ChooseEffectTarget {
                target: TargetRefV1::Object { object },
                ..
            } if object.zone == Zone::Hand => images.iter().any(|image| image.0 == object.arena_id),
            // A copy menu: a Ragavan.
            ActionSemanticV1::ChooseEffectTarget {
                target: TargetRefV1::Object { object },
                ..
            } => ragavans.iter().any(|ragavan| ragavan.0 == object.arena_id),
            ActionSemanticV1::ChooseEffectOption {
                source,
                option_index,
                ..
            } => images.iter().any(|image| image.0 == source.arena_id) && *option_index == 1,
            ActionSemanticV1::ChooseLegendPermanent { keep, .. } => {
                ragavans.iter().any(|ragavan| ragavan.0 == keep.arena_id)
                    && state.objects.get(ObjectId(keep.arena_id)).zone == Zone::Battlefield
            }
            _ => false,
        })
    });
    for image in images {
        assert_eq!(
            run.state().objects.get(image).zone,
            Zone::Graveyard,
            "{}",
            run.text()
        );
    }
    run
}

/// Zero instances: a single legend entering.
fn single_legend_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let ragavan = put(&mut state, actor, "Ragavan, Nimble Pilferer", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    let mut run = RunV1::new(label_v1("zero-single-legend", actor), actor, state);
    run.take("cast Ragavan", cast_v1(ragavan));
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_coverage_l_image_copy_of_a_legend_admits_keep_one() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| [image_legend_v1(actor, true), image_legend_v1(actor, false)])
        .collect();
    assert_admitted_v1(
        &runs,
        &[(
            "actor",
            "choose_legend_permanent x2",
            action_v1(A::UnsupportedActionSemantic),
        )],
    );
}

#[test]
fn flat_v9_coverage_l_three_candidates_admit_keep_one() {
    let runs: Vec<_> = SEATS.into_iter().map(two_images_legend_v1).collect();
    assert_admitted_v1(
        &runs,
        &[(
            "actor",
            "choose_legend_permanent x3",
            action_v1(A::UnsupportedActionSemantic),
        )],
    );
}

#[test]
fn flat_v9_coverage_l_both_players_groups_admit_keep_one() {
    let runs: Vec<_> = SEATS.into_iter().map(show_and_tell_legends_v1).collect();
    assert_admitted_v1(
        &runs,
        &[
            (
                "actor",
                "choose_legend_permanent x2",
                action_v1(A::UnsupportedActionSemantic),
            ),
            (
                "opponent",
                "choose_legend_permanent x2",
                action_v1(A::UnsupportedActionSemantic),
            ),
        ],
    );
}

#[test]
fn flat_v9_coverage_l_zero_instances_encode_unchanged() {
    let runs: Vec<_> = SEATS.into_iter().map(single_legend_v1).collect();
    assert_zero_controls_v1(&runs);
}

// ---- Family S: stack-item targets --------------------------------------------

/// The opponent (the active player) controls Manifold Key and a tapped Sol
/// Ring with mana for one activation; `actor` holds `tidebinders` Tishana's
/// Tidebinders with mana for them.
fn key_state_v1(
    actor: PlayerId,
    tidebinders: usize,
) -> (GameState, ObjectId, ObjectId, Vec<ObjectId>) {
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
    let key = put(&mut state, opponent, "Manifold Key", Zone::Battlefield);
    let ring = put(&mut state, opponent, "Sol Ring", Zone::Battlefield);
    state.objects.get_mut(ring).tapped = true;
    add_mana_v1(&mut state, opponent, &[(ManaColor::C, 1)]);
    let held = (0..tidebinders)
        .map(|_| put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand))
        .collect();
    let count = u8::try_from(tidebinders).unwrap();
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, count), (ManaColor::C, 2 * count)],
    );
    (state, key, ring, held)
}

/// The opponent activates Manifold Key's untap ability on Sol Ring.
fn activate_key_v1(run: &mut RunV1, key: ObjectId, ring: ObjectId) {
    run.take("activate Manifold Key", activate_v1(key, Some(0)));
    run.take("untap Sol Ring", object_target_v1(ring));
}

/// `actor` casts a Tidebinder and targets the stack item `source` produced.
fn tidebinder_targets_v1(run: &mut RunV1, tidebinder: ObjectId, source: ObjectId) {
    run.pass_until("the Tidebinder's cast", |menu| {
        menu.iter().any(cast_v1(tidebinder))
    });
    run.take("cast Tishana's Tidebinder", cast_v1(tidebinder));
    run.pass_until("Tidebinder's target menu", |menu| {
        menu.iter().any(stack_target_v1(source))
    });
    run.take("target the ability", stack_target_v1(source));
    run.finish_if_offered();
}

/// One ability: Tidebinder targets Manifold Key's untap ability, the placed
/// trigger is on the stack for both players' priority, and it resolves.
fn tidebinder_key_v1(actor: PlayerId) -> RunV1 {
    let (state, key, ring, held) = key_state_v1(actor, 1);
    let mut run = RunV1::new(label_v1("tidebinder-key", actor), actor, state);
    activate_key_v1(&mut run, key, ring);
    tidebinder_targets_v1(&mut run, held[0], key);
    run.settle(|_, _| None);
    run
}

/// Two items from one source: the opponent activates Basalt Monolith's
/// untap ability twice; Tidebinder's menu offers both, and the actor
/// targets the later one.
fn tidebinder_monolith_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
    let monolith = put(&mut state, opponent, "Basalt Monolith", Zone::Battlefield);
    state.objects.get_mut(monolith).tapped = true;
    add_mana_v1(&mut state, opponent, &[(ManaColor::C, 6)]);
    let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let mut run = RunV1::new(label_v1("tidebinder-monolith", actor), actor, state);
    run.take("activate the untap", activate_v1(monolith, None));
    run.take("activate the untap again", activate_v1(monolith, None));
    run.pass_until("the Tidebinder's cast", |menu| {
        menu.iter().any(cast_v1(tidebinder))
    });
    run.take("cast Tishana's Tidebinder", cast_v1(tidebinder));
    run.pass_until("Tidebinder's target menu", |menu| {
        menu.iter().any(stack_target_v1(monolith))
    });
    let menu = run.menu();
    let items: Vec<_> = menu
        .iter()
        .filter_map(|row| match row {
            ActionSemanticV1::ChooseTarget {
                target:
                    TargetRefV1::StackItem {
                        stack_item_id,
                        stack_index,
                        source,
                        ..
                    },
                ..
            } => Some((*stack_item_id, *stack_index, source.arena_id)),
            _ => None,
        })
        .collect();
    assert_eq!(items.len(), 2, "{menu:#?}");
    assert!(items.iter().all(|(_, _, source)| *source == monolith.0));
    assert_ne!(items[0].0, items[1].0, "two distinct stack items");
    assert_ne!(items[0].1, items[1].1, "two distinct stack rows");
    let later = items
        .iter()
        .position(|item| item.1 == items.iter().filter_map(|item| item.1).max())
        .unwrap();
    let index = menu
        .iter()
        .position(|row| {
            matches!(row, ActionSemanticV1::ChooseTarget { target: TargetRefV1::StackItem { stack_item_id, .. }, .. }
                if *stack_item_id == items[later].0)
        })
        .unwrap();
    run.answer(index);
    run.finish_if_offered();
    run.settle(|_, _| None);
    run
}

/// A departed target: two Tidebinders' triggers target the same Manifold Key
/// ability; the later one counters it, so the earlier one's target departs
/// before it resolves. (A copy of one Tidebinder at instant speed needs
/// Flash, which would add a family I menu.)
fn tidebinder_departed_v1(actor: PlayerId) -> RunV1 {
    let (state, key, ring, held) = key_state_v1(actor, 2);
    let mut run = RunV1::new(label_v1("tidebinder-departed", actor), actor, state);
    activate_key_v1(&mut run, key, ring);
    tidebinder_targets_v1(&mut run, held[0], key);
    tidebinder_targets_v1(&mut run, held[1], key);
    run.settle(|_, _| None);
    run
}

/// Zero instances: Tidebinder enters with no ability on the stack, so the
/// engine skips its prompt.
fn tidebinder_alone_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let mut run = RunV1::new(label_v1("zero-tidebinder", actor), actor, state);
    run.take("cast Tishana's Tidebinder", cast_v1(tidebinder));
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_coverage_s_tidebinder_on_key_admits_target_and_placed_trigger() {
    let runs: Vec<_> = SEATS.into_iter().map(tidebinder_key_v1).collect();
    assert_admitted_v1(
        &runs,
        &[
            (
                "actor",
                "choose_target+finish_target_selection x2",
                action_v1(A::InvalidDecisionRelation),
            ),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
        ],
    );
}

#[test]
fn flat_v9_coverage_s_two_monolith_activations_admit() {
    let runs: Vec<_> = SEATS.into_iter().map(tidebinder_monolith_v1).collect();
    assert_admitted_v1(
        &runs,
        &[
            (
                "actor",
                "choose_target+finish_target_selection x3",
                action_v1(A::InvalidDecisionRelation),
            ),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
        ],
    );
}

/// Design v8 B20's fixture setting: a state from the production Cube reset
/// (`reset_cube_flat_action_v1`, which `expanded_deck_training_v1.rs`
/// `episode_session_v1` uses for Cube episodes), with two 40-card Forest
/// decks and their opening hands, moved to `active`'s first main phase with
/// the FlatV9 history on. Its hand knowledge is by object, never by name.
fn production_state_v1(active: PlayerId) -> GameState {
    let forest = crate::card_def::card_id_by_name("Forest").unwrap();
    let session = FastActorSessionV1::reset_cube_flat_action_v1(
        7,
        123,
        8192,
        8192,
        ["production-p0".to_string(), "production-p1".to_string()],
        [vec![forest; 40], vec![forest; 40]],
        active,
        [crate::priority_action_windows_v1::SeatPriorityWindowsV1::HarnessV2; 2],
        Some(crate::sideboard::DeckFormatV1::Limited40V1),
        false,
    )
    .unwrap();
    let mut state = session.game_state().clone();
    assert!(!state.hand_knowledge_by_name_v2);
    state.step = Step::Main1;
    state.active_player = active;
    state.priority_player = active;
    if state.flat_v9_history_v1.is_none() {
        crate::flat_v9_history_v1::enable_v1(&mut state);
    }
    state
}

/// B20 on the production reset: the departed-target scenario
/// (`tidebinder_departed_v1`) on `production_state_v1`.
fn production_tidebinder_departed_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = production_state_v1(opponent);
    let key = put(&mut state, opponent, "Manifold Key", Zone::Battlefield);
    let ring = put(&mut state, opponent, "Sol Ring", Zone::Battlefield);
    state.objects.get_mut(ring).tapped = true;
    add_mana_v1(&mut state, opponent, &[(ManaColor::C, 1)]);
    let held: Vec<_> = (0..2)
        .map(|_| put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand))
        .collect();
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 2), (ManaColor::C, 4)]);
    let mut run = RunV1::new(
        label_v1("production-tidebinder-departed", actor),
        actor,
        state,
    );
    activate_key_v1(&mut run, key, ring);
    tidebinder_targets_v1(&mut run, held[0], key);
    tidebinder_targets_v1(&mut run, held[1], key);
    run.settle(|_, _| None);
    assert!(!run.state().hand_knowledge_by_name_v2);
    run
}

#[test]
fn flat_v9_coverage_s_departed_target_on_the_production_reset_admits() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(production_tidebinder_departed_v1)
        .collect();
    assert_admitted_v1(
        &runs,
        &[
            (
                "actor",
                "choose_target+finish_target_selection x2",
                action_v1(A::InvalidDecisionRelation),
            ),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "cast_spell+pass x2", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
            ("opponent", "pass x1", OBSERVATION_V1),
            (
                "actor",
                "choose_target+finish_target_selection x3",
                action_v1(A::InvalidDecisionRelation),
            ),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
        ],
    );
}

#[test]
fn flat_v9_coverage_s_departed_target_admits() {
    let runs: Vec<_> = SEATS.into_iter().map(tidebinder_departed_v1).collect();
    assert_admitted_v1(
        &runs,
        &[
            (
                "actor",
                "choose_target+finish_target_selection x2",
                action_v1(A::InvalidDecisionRelation),
            ),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "cast_spell+pass x2", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
            ("opponent", "pass x1", OBSERVATION_V1),
            (
                "actor",
                "choose_target+finish_target_selection x3",
                action_v1(A::InvalidDecisionRelation),
            ),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
        ],
    );
}

#[test]
fn flat_v9_coverage_s_zero_instances_encode_unchanged() {
    let runs: Vec<_> = SEATS.into_iter().map(tidebinder_alone_v1).collect();
    assert_zero_controls_v1(&runs);
}

/// Answers the decision a fixture's world stands at. An answer needs an
/// issued decision (#1070's admission rule): a world built or changed in
/// place is issued its standing decision first, which fails if the driver
/// would still change the world.
fn answer_standing_v1(state: &mut GameState, action: Action) {
    engine::issue_standing_decision_v1(state).expect("the fixture stands at a decision");
    engine::step(state, action).unwrap();
}

/// Design v8 B16 (precedent `tests/eternal/eternal_ward_public_v1.rs`,
/// `ward_of_a_copy_that_left_the_battlefield_still_resolves`): the
/// opponent's Phyrexian Metamorph copies their Kappa Cannoneer; `actor`'s
/// Lightning Bolt targets it and queues the Ward trigger; the Metamorph
/// returns to hand and reverts; `actor`'s Tidebinder targets that Ward
/// trigger. The captured source is Kappa Cannoneer while the public stack
/// row shows Phyrexian Metamorph.
fn tidebinder_reverted_copy_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
    let kappa = put(&mut state, opponent, "Kappa Cannoneer", Zone::Battlefield);
    let metamorph = put(&mut state, opponent, "Phyrexian Metamorph", Zone::Hand);
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::U, 1), (ManaColor::C, 3)],
    );
    answer_standing_v1(&mut state, Action::CastSpell(metamorph));
    for _ in 0..40 {
        match engine::advance_until_decision(&mut state) {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&crate::state::Target::Object(kappa)) =>
            {
                engine::step(
                    &mut state,
                    Action::ChooseEffectTarget(crate::state::Target::Object(kappa)),
                )
                .unwrap();
            }
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => engine::step(&mut state, Action::FinishEffectSelection).unwrap(),
            Decision::ChooseCastMode { options, .. } => {
                engine::step(&mut state, Action::ChooseCastMode(options[0])).unwrap();
            }
            Decision::OrderTriggers { pending, .. } => {
                engine::step(
                    &mut state,
                    Action::OrderTriggers((0..pending.len()).collect()),
                )
                .unwrap();
            }
            Decision::CastSpellOrPass { player, .. }
                if player == actor
                    && state.stack.is_empty()
                    && state.objects.get(metamorph).zone == Zone::Battlefield =>
            {
                break;
            }
            Decision::CastSpellOrPass { .. } => engine::step(&mut state, Action::Pass).unwrap(),
            other => panic!("Metamorph's entry: {other:?}"),
        }
    }
    assert_eq!(engine::effective_name(&state, metamorph), "Kappa Cannoneer");
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    answer_standing_v1(&mut state, Action::CastSpell(bolt));
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseTargets { .. }
    ));
    engine::step(
        &mut state,
        Action::ChooseTarget(crate::state::Target::Object(metamorph)),
    )
    .unwrap();
    engine::advance_until_decision(&mut state);
    assert_eq!(state.stack.len(), 2, "Bolt and the queued Ward trigger");
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(metamorph, Zone::Hand),
    );
    assert_eq!(
        engine::effective_name(&state, metamorph),
        "Phyrexian Metamorph"
    );
    let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let mut run = RunV1::new(label_v1("tidebinder-reverted-copy", actor), actor, state);
    run.pass_until("the Tidebinder's cast", |menu| {
        menu.iter().any(cast_v1(tidebinder))
    });
    run.take("cast Tishana's Tidebinder", cast_v1(tidebinder));
    run.pass_until("Tidebinder's target menu", |menu| {
        menu.iter().any(stack_target_v1(metamorph))
    });
    let kappa_card = crate::card_def::card_id_by_name("Kappa Cannoneer").unwrap();
    let captured = run.menu().into_iter().find_map(|row| match row {
        ActionSemanticV1::ChooseTarget {
            target: TargetRefV1::StackItem { source, .. },
            ..
        } if source.arena_id == metamorph.0 => Some(source.card_db_id),
        _ => None,
    });
    assert_eq!(
        captured,
        Some(kappa_card),
        "the captured source is the copy"
    );
    run.take("target the Ward trigger", stack_target_v1(metamorph));
    run.finish_if_offered();
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_coverage_s_reverted_copy_keeps_its_captured_identity() {
    let runs: Vec<_> = SEATS.into_iter().map(tidebinder_reverted_copy_v1).collect();
    assert_admitted_v1(
        &runs,
        &[
            (
                "actor",
                "choose_target+finish_target_selection x2",
                action_v1(A::InvalidDecisionRelation),
            ),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
        ],
    );
}

// ---- Family W: life-payment Ward ---------------------------------------------

/// `actor`'s Lightning Bolt targets the opponent's Sedgemoor Witch: the
/// queued life Ward is on the stack for both players' priority, then the
/// payer's choice pays (`pay`) or declines.
fn witch_bolt_v1(actor: PlayerId, pay: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let witch = put(&mut state, opponent, "Sedgemoor Witch", Zone::Battlefield);
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    let name = if pay {
        "witch-bolt-pay"
    } else {
        "witch-bolt-decline"
    };
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    run.take("cast Lightning Bolt", cast_v1(bolt));
    run.take("target Sedgemoor Witch", object_target_v1(witch));
    run.settle(|_, menu| boolean_v1(menu, pay));
    let expected = if pay {
        Zone::Graveyard
    } else {
        Zone::Battlefield
    };
    assert_eq!(
        run.state().objects.get(witch).zone,
        expected,
        "{}",
        run.text()
    );
    run
}

/// The opponent's Phantasmal Image entered as a copy of their Sedgemoor
/// Witch (a real entry and copy choice).
fn witch_and_copy_state_v1(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let witch = put(&mut state, opponent, "Sedgemoor Witch", Zone::Battlefield);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Hand);
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(image, Zone::Battlefield),
    );
    let decision = engine::advance_until_decision(&mut state);
    assert!(
        matches!(decision, Decision::ChooseEffectOption { source, option_count: 2, .. } if source == image),
        "{decision:?}"
    );
    engine::step(&mut state, Action::ChooseEffectOption(1)).unwrap();
    assert_eq!(engine::effective_name(&state, image), "Sedgemoor Witch");
    (state, witch, image)
}

/// `actor` casts Fire Covenant with one damage on each of `targets` (two
/// Wards from one spell); every Ward payment is made.
fn covenant_v1(
    label: String,
    actor: PlayerId,
    mut state: GameState,
    targets: [ObjectId; 2],
) -> RunV1 {
    let covenant = put(&mut state, actor, "Fire Covenant", Zone::Hand);
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::B, 1), (ManaColor::R, 1), (ManaColor::C, 1)],
    );
    let mut run = RunV1::new(label, actor, state);
    run.take("cast Fire Covenant", cast_v1(covenant));
    for target in targets {
        run.take("one damage", object_target_v1(target));
    }
    run.take("finish the targets", is_finish_v1);
    run.settle(|_, menu| boolean_v1(menu, true));
    run
}

/// Two life Wards: Fire Covenant targets the Witch and an Image copy of it.
fn witch_image_covenant_v1(actor: PlayerId) -> RunV1 {
    let (state, witch, image) = witch_and_copy_state_v1(actor);
    covenant_v1(
        label_v1("witch-image-covenant", actor),
        actor,
        state,
        [witch, image],
    )
}

/// Mixed generic and life Ward: Fire Covenant targets Kappa Cannoneer and
/// Sedgemoor Witch.
fn witch_kappa_covenant_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let kappa = put(&mut state, opponent, "Kappa Cannoneer", Zone::Battlefield);
    let witch = put(&mut state, opponent, "Sedgemoor Witch", Zone::Battlefield);
    covenant_v1(
        label_v1("witch-kappa-covenant", actor),
        actor,
        state,
        [kappa, witch],
    )
}

/// Zero instances: Lightning Bolt targets Kappa Cannoneer (a generic Ward).
fn kappa_bolt_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let kappa = put(&mut state, opponent, "Kappa Cannoneer", Zone::Battlefield);
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    let mut run = RunV1::new(label_v1("zero-kappa-bolt", actor), actor, state);
    run.take("cast Lightning Bolt", cast_v1(bolt));
    run.take("target Kappa Cannoneer", object_target_v1(kappa));
    run.settle(|_, menu| boolean_v1(menu, false));
    run
}

#[test]
fn flat_v9_coverage_w_witch_queued_and_pending_ward_admit_both_views() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| [witch_bolt_v1(actor, true), witch_bolt_v1(actor, false)])
        .collect();
    let corrupt = action_v1(A::CorruptCurrentBinding);
    assert_admitted_v1(
        &runs,
        &[
            ("actor", "pass x1", corrupt),
            ("opponent", "pass x1", corrupt),
            ("actor", "choose_effect_boolean x2", corrupt),
        ],
    );
}

#[test]
fn flat_v9_coverage_w_witch_and_image_copy_admit() {
    let runs: Vec<_> = SEATS.into_iter().map(witch_image_covenant_v1).collect();
    let corrupt = action_v1(A::CorruptCurrentBinding);
    let ward = [
        ("actor", "pass x1", corrupt),
        ("opponent", "pass x1", corrupt),
        ("actor", "choose_effect_boolean x2", corrupt),
    ];
    assert_admitted_v1(&runs, &[ward, ward].concat());
}

#[test]
fn flat_v9_coverage_w_witch_and_kappa_admit() {
    let runs: Vec<_> = SEATS.into_iter().map(witch_kappa_covenant_v1).collect();
    let corrupt = action_v1(A::CorruptCurrentBinding);
    assert_admitted_v1(
        &runs,
        &[
            ("actor", "pass x1", corrupt),
            ("opponent", "pass x1", corrupt),
            ("actor", "choose_effect_boolean x2", corrupt),
        ],
    );
}

#[test]
fn flat_v9_coverage_w_zero_instances_encode_unchanged() {
    let runs: Vec<_> = SEATS.into_iter().map(kappa_bolt_v1).collect();
    assert_zero_controls_v1(&runs);
}

// ---- Family P: Cube rows the Python reference cannot encode ------------------

/// #1094: `actor` attacks with two Myr Enforcers into the opponent's Jace,
/// the Mind Sculptor, at the 508.1b attack-target prompt.
fn attack_target_v1(actor: PlayerId) -> FastActorSessionV1 {
    let mut state = ready_state_for(actor);
    let attackers = [0, 1].map(|_| put(&mut state, actor, "Myr Enforcer", Zone::Battlefield));
    let walker = put(
        &mut state,
        actor.opponent(),
        "Jace, the Mind Sculptor",
        Zone::Hand,
    );
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(walker, Zone::Battlefield),
    );
    crate::flat_v9_history_v1::enable_v1(&mut state);
    let mut session = FastActorSessionV1::from_cube_v1_fixture_state(state);
    for _ in 0..64 {
        let menu = session.diagnostic_current_action_semantics().unwrap();
        if menu
            .iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseAttackTarget { .. }))
        {
            return session;
        }
        let index = menu
            .iter()
            .position(|row| match row {
                ActionSemanticV1::ChooseAttackerInclusion {
                    attacker, include, ..
                } => *include == attackers.iter().any(|id| id.0 == attacker.arena_id),
                ActionSemanticV1::Pass { .. } => true,
                _ => false,
            })
            .unwrap_or_else(|| panic!("attack fixture menu {menu:#?}"));
        let d = decision_v1(&session);
        session.step(d.episode_id, d.step, index as u32).unwrap();
    }
    panic!("the attack fixture never reached its attack-target prompt");
}

/// #1094: `actor`'s blocked Myr Enforcer assigns combat damage between two
/// blockers (the damage-range prompt).
fn damage_range_v1(actor: PlayerId) -> FastActorSessionV1 {
    let mut state = ready_state_for(actor);
    state.step = Step::DeclareBlockers;
    crate::combat_damage_v1::enable_foundations_combat_v1(&mut state).unwrap();
    let source = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    let blockers = [0, 1].map(|_| {
        put(
            &mut state,
            actor.opponent(),
            "Myr Enforcer",
            Zone::Battlefield,
        )
    });
    let combat = &mut state.engine.combat;
    combat.attackers_declared = true;
    combat.blockers_declared = true;
    combat.attackers.push(source);
    combat.blocked_by.push((source, blockers.to_vec()));
    for _ in 0..2 {
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        engine::step(&mut state, Action::Pass).unwrap();
    }
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::ChooseCombatDamageRange { .. }
    ));
    crate::flat_v9_history_v1::enable_v1(&mut state);
    FastActorSessionV1::from_cube_v1_fixture_state(state)
}

/// The production Cube reset enables Foundations combat. An attacking Myr
/// Enforcer blocked by two creatures chooses how to divide its four damage.
fn damage_range_multi_blocker_v1(actor: PlayerId) -> RunV1 {
    let mut state = cube_ready_v1(actor);
    let attacker = put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    for _ in 0..2 {
        put(
            &mut state,
            actor.opponent(),
            "Myr Enforcer",
            Zone::Battlefield,
        );
    }
    let mut run = RunV1::cube(
        label_v1("cr-damage-range-multi-blocker", actor),
        actor,
        state,
    );
    run.pass_until("declare the attacker", |menu| {
        matches!(
            menu.first(),
            Some(ActionSemanticV1::ChooseAttackerInclusion { .. })
        )
    });
    run.take("include the attacker", |row| {
        matches!(
            row,
            ActionSemanticV1::ChooseAttackerInclusion { include: true, .. }
        )
    });
    run.pass_until("declare the blockers", |menu| {
        matches!(
            menu.first(),
            Some(ActionSemanticV1::ChooseBlockerInclusion { .. })
        )
    });
    for _ in 0..2 {
        run.take("include a blocker", |row| {
            matches!(
                row,
                ActionSemanticV1::ChooseBlockerInclusion { include: true, .. }
            )
        });
    }
    run.pass_until("assign combat damage", |menu| {
        matches!(
            menu.first(),
            Some(ActionSemanticV1::ChooseCombatDamageRange {
                actor: chooser,
                source,
                recipient: TargetRefV1::Object { .. },
                minimum: 0,
                maximum: 4,
                split_at: 2,
                ..
            }) if *chooser == PlayerSeatV1::from(actor) && source.arena_id == attacker.0
        )
    });
    assert!(
        matches!(
            run.state().engine.combat.blocked_by.as_slice(),
            [(source, blockers)] if *source == attacker && blockers.len() == 2
        ),
        "{}",
        run.text()
    );
    run.take("choose the upper half", |row| {
        matches!(
            row,
            ActionSemanticV1::ChooseCombatDamageRange {
                upper_half: true,
                ..
            }
        )
    });
    run.expect("the narrowed damage range", |menu| {
        matches!(
            menu.first(),
            Some(ActionSemanticV1::ChooseCombatDamageRange {
                minimum: 3,
                maximum: 4,
                split_at: 3,
                ..
            })
        )
    });
    run
}

/// `actor` casts Force of Will for its alternative cost over their own
/// Lightning Bolt: the exile-from-hand cost menu.
fn force_of_will_v1(actor: PlayerId) -> FastActorSessionV1 {
    let mut state = ready_v1(actor);
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    let force = put(&mut state, actor, "Force of Will", Zone::Hand);
    put(&mut state, actor, "Brainstorm", Zone::Hand);
    put(&mut state, actor, "Counterspell", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    let mut run = RunV1::new(label_v1("force-of-will", actor), actor, state);
    run.take("cast Lightning Bolt", cast_v1(bolt));
    run.take("target the opponent", player_target_v1(actor.opponent()));
    run.take("cast Force of Will", cast_v1(force));
    for _ in 0..8 {
        let menu = run.menu();
        if menu
            .iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseCostTarget { .. }))
        {
            return run.session;
        }
        let index = menu
            .iter()
            .position(|row| match row {
                ActionSemanticV1::ChooseCastMode { mode, .. } => {
                    *mode == crate::engine::CastMode::Alternative
                }
                ActionSemanticV1::ChooseTarget {
                    target: TargetRefV1::Object { object },
                    ..
                } => object.arena_id == bolt.0,
                _ => false,
            })
            .unwrap_or_else(|| panic!("Force of Will menu {menu:#?}\n{}", run.text()));
        run.answer(index);
    }
    panic!("Force of Will never reached its pitch cost\n{}", run.text());
}

/// #1309: Abundant Growth on `actor`'s Mana Confluence. The land has its paid
/// tap and a free one for each of the five colors: ten rows of one source.
fn land_type_mana_v1(actor: PlayerId) -> FastActorSessionV1 {
    let mut state = ready_v1(actor);
    let land = put(&mut state, actor, "Mana Confluence", Zone::Battlefield);
    let growth = put(&mut state, actor, "Abundant Growth", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1)]);
    let mut run = RunV1::new(label_v1("land-type-mana", actor), actor, state);
    run.take("cast Abundant Growth", cast_v1(growth));
    run.take("enchant Mana Confluence", object_target_v1(land));
    run.pass_until("a paid and a free tap for each color", |menu| {
        let (mut paid, mut free) = (Vec::new(), Vec::new());
        for row in menu {
            match row {
                ActionSemanticV1::ActivateManaAbility {
                    source,
                    mana_choice: Some(color),
                    ..
                } if source.arena_id == land.0 => paid.push(*color),
                ActionSemanticV1::ActivateLandTypeManaV1 {
                    source,
                    mana_choice,
                    ..
                } if source.arena_id == land.0 => free.push(*mana_choice),
                _ => {}
            }
        }
        [paid, free] == [&ManaColor::ALL[..5]; 2]
    });
    run.session
}

/// Mox Diamond enters with no land card in hand: the single-option entry.
fn lone_mox_diamond_v1(actor: PlayerId) -> FastActorSessionV1 {
    let mut state = ready_v1(actor);
    let mox = put(&mut state, actor, "Mox Diamond", Zone::Hand);
    let mut run = RunV1::new(label_v1("lone-mox", actor), actor, state);
    run.take("cast Mox Diamond", cast_v1(mox));
    run.pass_until("Mox Diamond's entry", |menu| options_of_v1(menu, mox, 1));
    run.session
}

/// Doomsday's pile over a four-card library and two graveyard cards: the
/// first menu, then the menu after one library and one graveyard pick.
fn doomsday_v1(actor: PlayerId) -> [FastActorSessionV1; 2] {
    let mut state = ready_state_for(actor);
    for name in ["Island", "Sol Ring", "Brainstorm", "Island"] {
        put(&mut state, actor, name, Zone::Library);
    }
    for name in ["Lightning Bolt", "Dark Ritual"] {
        put(&mut state, actor, name, Zone::Graveyard);
    }
    let doomsday = put(&mut state, actor, "Doomsday", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 3)]);
    crate::flat_v9_history_v1::enable_v1(&mut state);
    let session = FastActorSessionV1::from_cube_v1_fixture_state(state);
    let mut run = RunV1::with_session(label_v1("doomsday", actor), actor, session);
    run.take("cast Doomsday", cast_v1(doomsday));
    run.pass_until("the pile", |menu| effect_source_v1(menu) == Some(doomsday));
    let first = run.session.clone();
    for zone in [Zone::Library, Zone::Graveyard] {
        run.take("a pick", |row| {
            matches!(row, ActionSemanticV1::ChooseEffectTarget { target: TargetRefV1::Object { object }, .. }
                if object.zone == zone)
        });
    }
    [first, run.session]
}

/// Nine Elvish Mystics enter in one batch under `actor`'s Guide of Souls: a
/// group of nine triggers, above the seven-trigger cap, which a Cube
/// (`limited40-v1`) session orders one occurrence at a time (#1036).
fn staged_trigger_order_v1(actor: PlayerId) -> FastActorSessionV1 {
    let mut state = ready_v1(actor);
    put(&mut state, actor, "Guide of Souls", Zone::Battlefield);
    let mystics: Vec<_> = (0..9)
        .map(|_| put(&mut state, actor, "Elvish Mystic", Zone::Hand))
        .collect();
    state.engine.event_log.clear();
    propose_and_commit_batch(
        &mut state,
        mystics
            .iter()
            .map(|&mystic| ProposedEvent::zone_change(mystic, Zone::Battlefield))
            .collect(),
    );
    let triggers = crate::trigger::collect_and_process(&mut state);
    assert_eq!(triggers.len(), 9);
    state.engine.pending_triggers.extend(triggers);
    let session = FastActorSessionV1::from_cube_v1_limited40_fixture_state(state);
    let menu = session.diagnostic_current_action_semantics().unwrap();
    assert!(
        menu.len() == 9
            && menu
                .iter()
                .all(|row| matches!(row, ActionSemanticV1::ChooseTriggerOrderNext { .. })),
        "{menu:#?}"
    );
    session
}

/// Round-1 A1: a staged trigger order above an S stack. The opponent cracks
/// Polluted Delta and the actor's Tidebinder trigger targets the ability,
/// whose sacrificed source has a captured-identity row (B20). Nine Elvish
/// Mystics then enter under the actor's two Guides of Souls, and both Guides
/// leave for their owner's library before the eighteen triggers are
/// ordered, so each names its frozen source through a `PendingTrigger{p}`
/// record (B6), and B21 can re-point each to the other Guide. The staged
/// rows, the records' rows and edges and the B20 row must all keep Rust's
/// canonical places.
fn staged_hidden_sources_above_a_stack_target_v1(actor: PlayerId) -> FastActorSessionV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
    let delta = put(&mut state, opponent, "Polluted Delta", Zone::Battlefield);
    put(&mut state, opponent, "Island", Zone::Library);
    let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let mut run = RunV1::new(
        label_v1("p-staged-hidden-stack-target-setup", actor),
        actor,
        state,
    );
    run.take("crack Polluted Delta", activate_v1(delta, None));
    tidebinder_targets_entry_v1(&mut run, tidebinder, delta);
    let mut state = run.state().clone();
    assert!(
        state.stack.iter().any(|item| item
            .targets
            .iter()
            .any(|target| matches!(target, crate::state::Target::StackItem(_)))),
        "{}",
        run.text()
    );
    let guides = [0, 1].map(|_| put(&mut state, actor, "Guide of Souls", Zone::Battlefield));
    let mystics: Vec<_> = (0..9)
        .map(|_| put(&mut state, actor, "Elvish Mystic", Zone::Hand))
        .collect();
    state.engine.event_log.clear();
    propose_and_commit_batch(
        &mut state,
        mystics
            .iter()
            .map(|&mystic| ProposedEvent::zone_change(mystic, Zone::Battlefield))
            .collect(),
    );
    let triggers = crate::trigger::collect_and_process(&mut state);
    assert_eq!(triggers.len(), 18);
    state.engine.pending_triggers.extend(triggers);
    for guide in guides {
        propose_and_commit(&mut state, ProposedEvent::zone_change(guide, Zone::Library));
    }
    state.engine.event_log.clear();
    let session = FastActorSessionV1::from_cube_v1_limited40_fixture_state(state);
    let menu = session.diagnostic_current_action_semantics().unwrap();
    assert!(
        menu.len() == 18
            && menu
                .iter()
                .all(|row| matches!(row, ActionSemanticV1::ChooseTriggerOrderNext { .. })),
        "{menu:#?}"
    );
    session
}

/// Ruling B-A1: a selection's `selected_targets` keep the actual pick order
/// (Doomsday's library pick, then its graveyard pick), while the projected
/// `legal_targets` follow the decision-local library's order, library part
/// first.
#[test]
fn flat_v9_b_a1_selected_targets_keep_pick_order() {
    for actor in SEATS {
        let [_, mixed] = doomsday_v1(actor);
        let observation = mixed
            .flat_v9_observation_json_v1(decision_v1(&mixed))
            .unwrap();
        let choice = &observation["projection"]["engine_context"]["pending_effect"]["choice"];
        let zones = |key: &str| -> Vec<String> {
            choice[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|target| target["object"]["zone"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(zones("selected_targets"), ["Library", "Graveyard"]);
        let legal = zones("legal_targets");
        let first_graveyard = legal.iter().position(|zone| zone == "Graveyard");
        assert!(
            first_graveyard.is_none_or(|at| legal[at..].iter().all(|zone| zone == "Graveyard")),
            "{legal:?}"
        );
        let library: Vec<u64> = observation["extensions"]["decision_local_library"]["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|card| card["stable"]["arena_id"].as_u64().unwrap())
            .collect();
        let legal_library: Vec<u64> = choice["legal_targets"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|target| target["object"]["zone"] == "Library")
            .map(|target| target["object"]["arena_id"].as_u64().unwrap())
            .collect();
        let unselected: Vec<u64> = library
            .into_iter()
            .filter(|id| legal_library.contains(id))
            .collect();
        assert_eq!(legal_library, unselected);
    }
}

#[test]
fn flat_v9_coverage_p_staged_hidden_sources_above_a_stack_target_encode() {
    for actor in SEATS {
        assert_encodes_v1(
            &label_v1("p-staged-hidden-stack-target", actor),
            &staged_hidden_sources_above_a_stack_target_v1(actor),
        );
    }
}

/// Round 1's finding 3 example: an ordinary non-S decision whose stack entry
/// at index 1 targets a departed object. The actor bolts the opponent's
/// Elvish Mystic, the opponent bolts the actor's, and the actor's second
/// Bolt kills its own Mystic first, so the opponent's Bolt (index 1) targets
/// a creature now in the graveyard. V12 keeps the frozen chain's rows there
/// (the native difference predates this change), which the Python reference
/// checks against the frozen chain directly.
fn departed_target_below_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let theirs = put(&mut state, opponent, "Elvish Mystic", Zone::Battlefield);
    let mine = put(&mut state, actor, "Elvish Mystic", Zone::Battlefield);
    let bolts = [0, 1].map(|_| put(&mut state, actor, "Lightning Bolt", Zone::Hand));
    let response = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 2)]);
    add_mana_v1(&mut state, opponent, &[(ManaColor::R, 1)]);
    let mut run = RunV1::new(label_v1("departed-target-below", actor), actor, state);
    run.take("bolt the opponent's Mystic", cast_v1(bolts[0]));
    run.take("target it", object_target_v1(theirs));
    run.pass_until("the opponent's Bolt", |menu| {
        menu.iter().any(cast_v1(response))
    });
    run.take("bolt the actor's Mystic", cast_v1(response));
    run.take("target it", object_target_v1(mine));
    run.pass_until("the actor's second Bolt", |menu| {
        menu.iter().any(cast_v1(bolts[1]))
    });
    run.take("bolt the actor's own Mystic", cast_v1(bolts[1]));
    run.take("target it", object_target_v1(mine));
    for _ in 0..16 {
        if run.state().stack.len() == 2 && run.state().objects.get(mine).zone == Zone::Graveyard {
            break;
        }
        let menu = run.menu();
        let index = menu.iter().position(is_pass_v1).unwrap();
        run.answer(index);
    }
    assert_eq!(run.state().stack.len(), 2, "{}", run.text());
    run.visit();
    run.settle(|_, _| None);
    run
}

/// B21's departed hidden-source target (design v8 A3 rule 2): the opponent
/// holds two Boseiju, Who Endures, both known to the actor, and channels one
/// at the actor's Polluted Delta (rule H variant C's setting). The actor's
/// two Tidebinders both target the channel ability; the later trigger
/// resolves first and counters it, so at the actor's next priority the
/// earlier trigger targets a departed entry whose captured source, the
/// channeled card's hand incarnation, is hidden from the actor. B21 can
/// re-point that target to the other Boseiju.
fn departed_hidden_target_v1(actor: PlayerId) -> FastActorSessionV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
    let delta = put(&mut state, actor, "Polluted Delta", Zone::Battlefield);
    put(&mut state, actor, "Island", Zone::Library);
    let copies = [0, 1].map(|_| put(&mut state, opponent, "Boseiju, Who Endures", Zone::Hand));
    for copy in copies {
        state
            .reveal_distinct_hand_card(actor, opponent, copy)
            .unwrap();
    }
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::G, 1), (ManaColor::C, 1)],
    );
    let tidebinders = [0, 1].map(|_| put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand));
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 2), (ManaColor::C, 4)]);
    let mut run = RunV1::new(
        label_v1("s-departed-hidden-target-setup", actor),
        actor,
        state,
    );
    run.take("channel Boseiju", activate_v1(copies[0], None));
    run.take("destroy the Delta", object_target_v1(delta));
    for tidebinder in tidebinders {
        tidebinder_targets_entry_v1(&mut run, tidebinder, copies[0]);
    }
    let departed = |run: &RunV1| {
        let state = run.state();
        state.stack.len() == 1
            && state.stack[0]
                .targets
                .iter()
                .any(|target| matches!(target, crate::state::Target::StackItem(_)))
            && player_of_v1(decision_v1(&run.session).acting_player) == actor
    };
    for _ in 0..16 {
        if departed(&run) {
            break;
        }
        let index = run
            .menu()
            .iter()
            .position(is_pass_v1)
            .unwrap_or_else(|| panic!("waiting for the departed target\n{}", run.text()));
        run.answer(index);
    }
    assert!(departed(&run), "{}", run.text());
    run.session
}

/// The sessions that exercise B21's departed-target occurrence, by label;
/// they join the Python export with their transformations.
fn b21_sessions_v1(actor: PlayerId) -> Vec<(String, FastActorSessionV1)> {
    vec![(
        label_v1("s-departed-hidden-target", actor),
        departed_hidden_target_v1(actor),
    )]
}

/// Design v8 B21's two occurrence kinds round 3 added are exercised, not
/// only listed: the staged fixture's triggers (two Guides of Souls supplied
/// them) and the departed hidden-source target each yield substitutions,
/// both decisions are ones only FlatV9 admits, and B21 holds on each.
#[test]
fn flat_v9_b21_substitutes_staged_triggers_and_departed_targets() {
    for actor in SEATS {
        for (session, kind) in [
            (
                staged_hidden_sources_above_a_stack_target_v1(actor),
                "/engine/pending_triggers/",
            ),
            (departed_hidden_target_v1(actor), "/target/"),
        ] {
            let labels: Vec<String> = substitutions_v1(&session)
                .into_iter()
                .map(|(label, _)| label)
                .collect();
            assert!(
                labels.iter().any(|label| label.contains(kind)),
                "{kind}: {labels:?}"
            );
            if kind == "/engine/pending_triggers/" {
                let state = session.game_state();
                let captured = state.engine.pending_triggers[0].source_contract.unwrap();
                let hidden = hidden_cards_v1(&session).unwrap();
                assert!(hidden.definition_bound.contains(&captured.source));
                let mut wrong = state.clone();
                let forest = crate::card_def::card_id_by_name("Forest").unwrap();
                replace_hidden_card_v1(wrong.objects.get_mut(captured.source), forest);
                assert!(
                    engine::validate_historical_ability_source_contract(&wrong, captured).is_err()
                );
            }
            assert_ne!(predecessor_v1(&session), OutcomeV1::Encodes, "{kind}");
            let (tensor, pairs) = encode_v1(&session).unwrap();
            let digest = tensor_digest_v1(&tensor, &pairs);
            assert_eq!(
                invariance_breaks_v1(&session, Some(&digest), parity_s_v1(&session), &[]),
                None,
                "{kind}"
            );
        }
    }
}

/// Every family P case by label, the former refusals of issue 1606 last.
fn parity_sessions_v1(actor: PlayerId) -> Vec<(String, FastActorSessionV1)> {
    let [pile, mixed] = doomsday_v1(actor);
    let mut sessions = vec![
        (label_v1("p-attack-target", actor), attack_target_v1(actor)),
        (label_v1("p-damage-range", actor), damage_range_v1(actor)),
        (
            label_v1("p-force-of-will-pitch", actor),
            force_of_will_v1(actor),
        ),
        (
            label_v1("p-lone-mox-diamond", actor),
            lone_mox_diamond_v1(actor),
        ),
        (
            label_v1("p-land-type-mana", actor),
            land_type_mana_v1(actor),
        ),
        (label_v1("p-doomsday-pile", actor), pile),
        (label_v1("p-doomsday-mixed-picks", actor), mixed),
        (
            label_v1("p-staged-trigger-order", actor),
            staged_trigger_order_v1(actor),
        ),
        (
            label_v1("p-staged-hidden-stack-target", actor),
            staged_hidden_sources_above_a_stack_target_v1(actor),
        ),
        (
            label_v1("p-staged-granted-manifest-source", actor),
            cr::staged_granted_manifest_source_v1(actor),
        ),
    ];
    sessions.extend(
        former_refusals::former_refusal_runs_v1(actor)
            .into_iter()
            .map(|(name, run)| (label_v1(name, actor), run.session)),
    );
    sessions
}

/// Whether a family P case is an S decision: a stack entry targets a
/// stack entry.
fn parity_s_v1(session: &FastActorSessionV1) -> bool {
    session.game_state().stack.iter().any(|item| {
        item.targets
            .iter()
            .any(|target| matches!(target, crate::state::Target::StackItem(_)))
    })
}

fn assert_encodes_v1(label: &str, session: &FastActorSessionV1) {
    assert_encodes_with_b21_export_v1(label, session, None);
}

fn assert_encodes_with_b21_export_v1(
    label: &str,
    session: &FastActorSessionV1,
    export: Option<(&str, &mut Vec<serde_json::Value>)>,
) {
    let menu = session.diagnostic_current_action_semantics().unwrap();
    match encode_v1(session) {
        Ok((tensor, pairs)) if predecessor_v1(session) == OutcomeV1::Encodes => {
            // A row Rust already encodes at base (family P parity): not a
            // decision A4 admits, so outside B21.
            let _ = (tensor, pairs);
            eprintln!("{label}: {} encodes", menu_label_v1(&menu));
        }
        Ok((tensor, pairs)) => {
            eprintln!("{label}: {} encodes", menu_label_v1(&menu));
            // B21 holds at every admitted state, the family P cases included.
            let stack_targets = parity_s_v1(session);
            let digest = tensor_digest_v1(&tensor, &pairs);
            if let Err(failure) = check_b21_v1(session, Some(&digest), stack_targets, &[], export) {
                panic!("{label}: B21: {failure}");
            }
        }
        Err(outcome) => panic!(
            "{label}: {} {outcome:?}\n{}",
            menu_label_v1(&menu),
            session.diagnose_current_decision_input_v4(decision_v1(session))
        ),
    }
}

#[test]
fn flat_v9_coverage_p_attack_target_encodes() {
    for actor in SEATS {
        assert_encodes_v1(
            &label_v1("p-attack-target", actor),
            &attack_target_v1(actor),
        );
    }
}

#[test]
fn flat_v9_coverage_p_damage_range_encodes() {
    for actor in SEATS {
        assert_encodes_v1(&label_v1("p-damage-range", actor), &damage_range_v1(actor));
    }
}

#[test]
fn flat_v9_coverage_p_damage_range_on_the_production_reset_encodes() {
    let runs = SEATS.map(damage_range_multi_blocker_v1);
    assert_admitted_v1(&runs, &[]);
}

#[test]
fn flat_v9_coverage_p_force_of_will_pitch_encodes() {
    for actor in SEATS {
        assert_encodes_v1(
            &label_v1("p-force-of-will-pitch", actor),
            &force_of_will_v1(actor),
        );
    }
}

#[test]
fn flat_v9_coverage_p_lone_mox_diamond_encodes() {
    for actor in SEATS {
        assert_encodes_v1(
            &label_v1("p-lone-mox-diamond", actor),
            &lone_mox_diamond_v1(actor),
        );
    }
}

#[test]
fn flat_v9_coverage_p_land_type_mana_encodes() {
    for actor in SEATS {
        assert_encodes_v1(
            &label_v1("p-land-type-mana", actor),
            &land_type_mana_v1(actor),
        );
    }
}

#[test]
fn flat_v9_coverage_p_doomsday_mixed_picks_encode() {
    for actor in SEATS {
        let [pile, mixed] = doomsday_v1(actor);
        assert_encodes_v1(&label_v1("p-doomsday-pile", actor), &pile);
        assert_encodes_v1(&label_v1("p-doomsday-mixed-picks", actor), &mixed);
    }
}

#[test]
fn flat_v9_coverage_p_staged_trigger_order_encodes() {
    for actor in SEATS {
        assert_encodes_v1(
            &label_v1("p-staged-trigger-order", actor),
            &staged_trigger_order_v1(actor),
        );
    }
}

/// Writes the family P cases (encoded in Rust) and the observation and menu
/// of every refusal above to `MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT` when it is
/// set.
///
/// Every fixture run of both seats plays in this one test, which needs more
/// than a default test thread's 2 MiB stack (CI's eternal group, which sets
/// no `RUST_MIN_STACK`, aborted on a stack overflow here). The cases are
/// built on a thread of their own with 64 MiB, the stack the local runs set.
#[test]
fn flat_v9_coverage_cases_for_python() {
    let cases = std::thread::Builder::new()
        .name("flat-v9-coverage-cases".into())
        .stack_size(64 << 20)
        .spawn(coverage_cases_v1)
        .unwrap();
    if let Err(payload) = cases.join() {
        std::panic::resume_unwind(payload);
    }
}

fn coverage_cases_v1() {
    let output = std::env::var("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT").ok();
    let mut encoded = Vec::new();
    let mut refused = Vec::new();
    let mut checked = Vec::new();
    let mut frozen_reference = Vec::new();
    for actor in SEATS {
        // Round 1's non-S ordinal example: the Python reference checks V12
        // against the frozen chain there, not against Rust.
        let below = departed_target_below_v1(actor);
        frozen_reference.extend(below.visits.iter().filter_map(|visit| {
            visit
                .export
                .clone()
                .filter(|_| !visit.stack_targets && visit.outcome == OutcomeV1::Encodes)
        }));
        let mut sessions = parity_sessions_v1(actor);
        sessions.extend(b21_sessions_v1(actor));
        sessions.extend(hand_rule::hand_rule_sessions_v1(actor, &sessions));
        for (label, session) in sessions {
            let mut transformations = Vec::new();
            let export = output
                .as_ref()
                .map(|_| (label.as_str(), &mut transformations));
            assert_encodes_with_b21_export_v1(&label, &session, export);
            // Not `cube_parity_case_v1`: it asks FlatV4 for the menu, which refuses
            // every menu with targets on the stack, under both hand rules.
            let mut case = case_export_v1(&session, label).unwrap();
            for key in ["rust", "menu"] {
                case.as_object_mut().unwrap().remove(key).unwrap();
            }
            encoded.push(case);
            encoded.extend(transformations);
        }
        let mut search_tie = rule_h_search_tie_state_v1(actor);
        search_tie.settle(|_, _| None);
        let runs = [
            flash_painter_v1(actor, true),
            flash_image_painter_v1(actor),
            brainstorm_miracle_v1(actor, false),
            image_legend_v1(actor, true),
            two_images_legend_v1(actor),
            show_and_tell_legends_v1(actor),
            tidebinder_key_v1(actor),
            tidebinder_monolith_v1(actor),
            tidebinder_departed_v1(actor),
            production_tidebinder_departed_v1(actor),
            tidebinder_reverted_copy_v1(actor),
            brainstorm_miracle_answer_v1(actor, true),
            brainstorm_miracle_answer_v1(actor, false),
            flash_image_both_battlefields_v1(actor),
            flash_spider_man_both_graveyards_v1(actor),
            seven_legends_v1(actor),
            two_groups_one_controller_v1(actor),
            legend_with_waiting_trigger_v1(actor),
            witch_bolt_v1(actor, true),
            witch_bolt_v1(actor, false),
            witch_image_covenant_v1(actor),
            witch_kappa_covenant_v1(actor),
            rule_h_miracle_v1(actor, true),
            rule_h_miracle_v1(actor, false),
            rule_h_channel_v1(actor, true, false),
            rule_h_channel_v1(actor, true, true),
            witch_tutor_v1(actor),
            witch_brainstorm_v1(actor),
            search_tie,
            rule_h_known_basic_v1(actor),
            rule_h_frog_v1(actor, true),
            rule_h_frog_v1(actor, false),
            tidebinder_with_hidden_trigger_v1(actor, true),
            tidebinder_with_hidden_trigger_v1(actor, false),
            menace_blocks_v1(actor, true),
            menace_blocks_v1(actor, false),
            damage_range_multi_blocker_v1(actor),
            tidebinder_fetchland_v1(actor),
            tinker_mox_diamond_without_lands_v1(actor),
            tidebinder_hidden_source_menu_v1(actor),
            echo_miracle_v1(actor, true),
            echo_miracle_v1(actor, false),
            interleaved_legend_v1(actor),
            rule_h_miracle_in_v1(actor, true, true),
            rule_h_miracle_in_v1(actor, false, true),
            rule_h_channel_in_v1(actor, true, false, true),
            rule_h_channel_in_v1(actor, false, false, true),
            rule_h_channel_in_v1(actor, true, true, true),
            rule_h_channel_in_v1(actor, false, true, true),
            rule_h_frog_in_v1(actor, true, true),
            rule_h_frog_in_v1(actor, false, true),
        ];
        let runs: Vec<_> = runs
            .into_iter()
            .chain(draw_step_miracle_runs_v1(actor))
            .collect();
        // The C/R addendum's runs, then those the base matrix does not hold.
        let cr_runs = cr::cr_runs_v1(actor);
        let later_runs = cr::cr_later_runs_v1(actor);
        for run in runs.iter().chain(&cr_runs).chain(&later_runs) {
            for export in run.exports() {
                if export.get("tensor").is_some() {
                    encoded.push(export);
                } else {
                    refused.push(export);
                }
            }
        }
        checked.extend(runs);
        checked.extend(cr_runs);
        refused.extend(former_refusals::refused_neighbor_exports_v1(actor));
    }
    // The export is written first, so a failure below still leaves the
    // Python reference its cases.
    if let Some(path) = output {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema": "flat-policy-v9-cube-coverage-cases-2",
                "feature_contract_digest": crate::native_flat_tensorizer_v9::FEATURE_CONTRACT_DIGEST_V9,
                "encoded": encoded,
                "refused": refused,
                "frozen_reference": frozen_reference,
            }))
            .unwrap(),
        )
        .unwrap();
    }
    assert_renumbering_invariant_v1(&checked);
}

// ---- B21: no identifiers, the invariance property test ------------------------

/// A seeded Fisher-Yates shuffle of `0..count` (xorshift64).
fn shuffled_v1(count: usize, seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..count).collect();
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for i in (1..count).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        order.swap(i, usize::try_from(x % (i as u64 + 1)).unwrap());
    }
    order
}

/// `state` serialized with every arena id and every stack-item id tagged,
/// so a relabel finds each reference by value, map keys included.
fn tagged_state_v1(state: &GameState) -> serde_json::Value {
    use serde::Serialize;
    let _arena_ids = crate::ids::ObjectIdTaggingV1::begin();
    state
        .serialize(StackTagV1(serde_json::value::Serializer))
        .expect("engine state serializes")
}

/// The tag of a stack-item id in a [`tagged_state_v1`] value.
const STACK_ITEM_ID_TAG_PREFIX_V1: &str = "\u{1}stack:";

fn stack_tag_v1(text: &str) -> Option<u64> {
    text.strip_prefix(STACK_ITEM_ID_TAG_PREFIX_V1)?.parse().ok()
}

/// A serializer adapter that writes every `StackItemId` (the newtype struct
/// of that name) as the string `"\u{1}stack:<id>"`, in values and map keys
/// alike, and passes everything else to the wrapped serializer unchanged, so
/// `ids.rs` keeps its own serialization untouched.
struct StackTagV1<S>(S);

/// A value serialized through [`StackTagV1`].
struct StackTaggedV1<'a, T: ?Sized>(&'a T);

impl<T: serde::Serialize + ?Sized> serde::Serialize for StackTaggedV1<'_, T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(StackTagV1(serializer))
    }
}

macro_rules! stack_tag_forward_v1 {
    ($($method:ident($ty:ty)),* $(,)?) => {
        $(fn $method(self, value: $ty) -> Result<S::Ok, S::Error> {
            self.0.$method(value)
        })*
    };
}

impl<S: serde::Serializer> serde::Serializer for StackTagV1<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = StackTagV1<S::SerializeSeq>;
    type SerializeTuple = StackTagV1<S::SerializeTuple>;
    type SerializeTupleStruct = StackTagV1<S::SerializeTupleStruct>;
    type SerializeTupleVariant = StackTagV1<S::SerializeTupleVariant>;
    type SerializeMap = StackTagV1<S::SerializeMap>;
    type SerializeStruct = StackTagV1<S::SerializeStruct>;
    type SerializeStructVariant = StackTagV1<S::SerializeStructVariant>;

    stack_tag_forward_v1!(
        serialize_bool(bool),
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_i128(i128),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_u128(u128),
        serialize_f32(f32),
        serialize_f64(f64),
        serialize_char(char),
        serialize_str(&str),
        serialize_bytes(&[u8]),
        serialize_unit_struct(&'static str),
    );

    fn serialize_none(self) -> Result<S::Ok, S::Error> {
        self.0.serialize_none()
    }

    fn serialize_some<T: serde::Serialize + ?Sized>(self, value: &T) -> Result<S::Ok, S::Error> {
        self.0.serialize_some(&StackTaggedV1(value))
    }

    fn serialize_unit(self) -> Result<S::Ok, S::Error> {
        self.0.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
    ) -> Result<S::Ok, S::Error> {
        self.0.serialize_unit_variant(name, index, variant)
    }

    fn serialize_newtype_struct<T: serde::Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<S::Ok, S::Error> {
        if name == "StackItemId" {
            let id = serde_json::to_value(value)
                .ok()
                .and_then(|value| value.as_u64())
                .ok_or_else(|| {
                    <S::Error as serde::ser::Error>::custom("a StackItemId holds a u64")
                })?;
            return self
                .0
                .serialize_str(&format!("{STACK_ITEM_ID_TAG_PREFIX_V1}{id}"));
        }
        self.0.serialize_newtype_struct(name, &StackTaggedV1(value))
    }

    fn serialize_newtype_variant<T: serde::Serialize + ?Sized>(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<S::Ok, S::Error> {
        self.0
            .serialize_newtype_variant(name, index, variant, &StackTaggedV1(value))
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, S::Error> {
        self.0.serialize_seq(len).map(StackTagV1)
    }

    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, S::Error> {
        self.0.serialize_tuple(len).map(StackTagV1)
    }

    fn serialize_tuple_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, S::Error> {
        self.0.serialize_tuple_struct(name, len).map(StackTagV1)
    }

    fn serialize_tuple_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, S::Error> {
        self.0
            .serialize_tuple_variant(name, index, variant, len)
            .map(StackTagV1)
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, S::Error> {
        self.0.serialize_map(len).map(StackTagV1)
    }

    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, S::Error> {
        self.0.serialize_struct(name, len).map(StackTagV1)
    }

    fn serialize_struct_variant(
        self,
        name: &'static str,
        index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, S::Error> {
        self.0
            .serialize_struct_variant(name, index, variant, len)
            .map(StackTagV1)
    }

    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }
}

impl<S: serde::ser::SerializeSeq> serde::ser::SerializeSeq for StackTagV1<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_element<T: serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), S::Error> {
        self.0.serialize_element(&StackTaggedV1(value))
    }

    fn end(self) -> Result<S::Ok, S::Error> {
        self.0.end()
    }
}

impl<S: serde::ser::SerializeTuple> serde::ser::SerializeTuple for StackTagV1<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_element<T: serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), S::Error> {
        self.0.serialize_element(&StackTaggedV1(value))
    }

    fn end(self) -> Result<S::Ok, S::Error> {
        self.0.end()
    }
}

impl<S: serde::ser::SerializeTupleStruct> serde::ser::SerializeTupleStruct for StackTagV1<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: serde::Serialize + ?Sized>(&mut self, value: &T) -> Result<(), S::Error> {
        self.0.serialize_field(&StackTaggedV1(value))
    }

    fn end(self) -> Result<S::Ok, S::Error> {
        self.0.end()
    }
}

impl<S: serde::ser::SerializeTupleVariant> serde::ser::SerializeTupleVariant for StackTagV1<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: serde::Serialize + ?Sized>(&mut self, value: &T) -> Result<(), S::Error> {
        self.0.serialize_field(&StackTaggedV1(value))
    }

    fn end(self) -> Result<S::Ok, S::Error> {
        self.0.end()
    }
}

impl<S: serde::ser::SerializeMap> serde::ser::SerializeMap for StackTagV1<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_key<T: serde::Serialize + ?Sized>(&mut self, key: &T) -> Result<(), S::Error> {
        self.0.serialize_key(&StackTaggedV1(key))
    }

    fn serialize_value<T: serde::Serialize + ?Sized>(&mut self, value: &T) -> Result<(), S::Error> {
        self.0.serialize_value(&StackTaggedV1(value))
    }

    fn end(self) -> Result<S::Ok, S::Error> {
        self.0.end()
    }
}

impl<S: serde::ser::SerializeStruct> serde::ser::SerializeStruct for StackTagV1<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: serde::Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), S::Error> {
        self.0.serialize_field(key, &StackTaggedV1(value))
    }

    fn skip_field(&mut self, key: &'static str) -> Result<(), S::Error> {
        self.0.skip_field(key)
    }

    fn end(self) -> Result<S::Ok, S::Error> {
        self.0.end()
    }
}

impl<S: serde::ser::SerializeStructVariant> serde::ser::SerializeStructVariant for StackTagV1<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: serde::Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), S::Error> {
        self.0.serialize_field(key, &StackTaggedV1(value))
    }

    fn skip_field(&mut self, key: &'static str) -> Result<(), S::Error> {
        self.0.skip_field(key)
    }

    fn end(self) -> Result<S::Ok, S::Error> {
        self.0.end()
    }
}

/// Every nonzero stack-item id a tagged state names.
fn stack_item_ids_v1(value: &serde_json::Value, out: &mut std::collections::BTreeSet<u64>) {
    match value {
        serde_json::Value::String(text) => out.extend(stack_tag_v1(text).filter(|id| *id != 0)),
        serde_json::Value::Array(items) => {
            items.iter().for_each(|item| stack_item_ids_v1(item, out))
        }
        serde_json::Value::Object(map) => {
            for (key, child) in map {
                out.extend(stack_tag_v1(key).filter(|id| *id != 0));
                stack_item_ids_v1(child, out);
            }
        }
        _ => {}
    }
}

/// Live stack items, including the item suspended in a resolving effect.
fn live_stack_items_v1(state: &GameState) -> impl Iterator<Item = &crate::state::StackItem> {
    state.stack.iter().chain(
        state
            .engine
            .pending_effect
            .iter()
            .map(|pending| &pending.resolving_item),
    )
}

/// The allocated live stack ids in numeric order. Zero is the unassigned
/// sentinel, so it is left alone in both the live stack and the tagged state.
fn live_stack_ids_v1(state: &GameState) -> Vec<u64> {
    let mut ids: Vec<_> = live_stack_items_v1(state)
        .map(|item| item.v4.stack_item_id.0)
        .filter(|&id| id != 0)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Check the relabel on the ids the decision can distinguish by stack
/// position. A singleton has no relative order, but must still change id.
fn stack_order_changes_v1(ids: &[u64], permutation: &std::collections::BTreeMap<u64, u64>) -> bool {
    let mapped = |id: u64| permutation.get(&id).copied().unwrap_or(id);
    match ids {
        [] => true,
        [only] => mapped(*only) != *only,
        _ => ids.windows(2).any(|pair| mapped(pair[0]) > mapped(pair[1])),
    }
}

/// Design v8 B21's renumbering of seed `seed`: a shuffle of the arena ids
/// and an order-changing shuffle of the stack-item ids in use. Seed 0 is
/// the identity.
pub(crate) fn renumbering_v1(
    state: &GameState,
    seed: u64,
) -> (Vec<u32>, std::collections::BTreeMap<u64, u64>) {
    let mut ids = std::collections::BTreeSet::new();
    if seed != 0 {
        stack_item_ids_v1(&tagged_state_v1(state), &mut ids);
    }
    renumbering_from_ids_v1(state, &ids.into_iter().collect::<Vec<_>>(), seed)
}

fn renumbering_from_ids_v1(
    state: &GameState,
    ids: &[u64],
    seed: u64,
) -> (Vec<u32>, std::collections::BTreeMap<u64, u64>) {
    let count = state.objects.len();
    if seed == 0 {
        return (
            (0..u32::try_from(count).unwrap()).collect(),
            std::collections::BTreeMap::new(),
        );
    }
    let objects = shuffled_v1(count, seed)
        .into_iter()
        .map(|new| u32::try_from(new).unwrap())
        .collect();
    if let [only] = ids {
        let new = state
            .engine
            .next_stack_item_id
            .max(*only)
            .checked_add(seed)
            .unwrap();
        return (objects, std::collections::BTreeMap::from([(*only, new)]));
    }
    let mut order = shuffled_v1(ids.len(), seed ^ 0x5A17_C0DE);
    if order.windows(2).all(|pair| pair[0] < pair[1]) {
        order.reverse();
    }
    // Historical references are shuffled too, but they must not be the
    // only ids whose relative order changes. Force an inversion among live
    // items if this seed only reordered other ids.
    let live: Vec<_> = live_stack_ids_v1(state)
        .into_iter()
        .map(|id| ids.binary_search(&id).expect("the live stack id is tagged"))
        .collect();
    match live.as_slice() {
        [only] if order[*only] == *only => order.swap(*only, (*only + 1) % ids.len()),
        [first, .., last] if live.windows(2).all(|pair| order[pair[0]] < order[pair[1]]) => {
            order.swap(*first, *last);
        }
        _ => {}
    }
    let stack_items = ids
        .iter()
        .zip(order)
        .map(|(&old, new)| (old, ids[new]))
        .collect();
    (objects, stack_items)
}

/// `state` with arena ids renumbered through `objects` (old to new) and
/// stack-item ids through `stack_items`, everywhere they occur, map keys
/// included, and the arena reordered to match, as the infoset relabel does
/// (`infoset_v1/recovery.rs`). Lists the engine builds in arena-id order are
/// rebuilt as it would have built them, and binding fingerprints that hash
/// ids are recomputed. The result is encoded, never played on.
pub(crate) fn relabeled_state_v1(
    state: &GameState,
    objects: &[u32],
    stack_items: &std::collections::BTreeMap<u64, u64>,
) -> GameState {
    relabeled_tagged_state_v1(tagged_state_v1(state), objects, stack_items)
}

/// `relabeled_state_v1` on a state already serialized by `tagged_state_v1`
/// (and possibly edited): every tag becomes its renumbered id.
fn relabeled_tagged_state_v1(
    mut value: serde_json::Value,
    objects: &[u32],
    stack_items: &std::collections::BTreeMap<u64, u64>,
) -> GameState {
    use serde_json::Value;
    let relabel_text = |text: &str| -> Option<Value> {
        if let Some(id) = crate::infoset_v1::rewrite::parse_tag(&Value::String(text.to_owned())) {
            return Some(objects[id.0 as usize].into());
        }
        stack_tag_v1(text).map(|id| stack_items.get(&id).copied().unwrap_or(id).into())
    };
    fn walk(value: &mut Value, relabel: &dyn Fn(&str) -> Option<Value>) {
        match value {
            Value::String(text) => {
                if let Some(new) = relabel(text) {
                    *value = new;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| walk(item, relabel)),
            Value::Object(map) => {
                let entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
                for (key, mut child) in entries {
                    walk(&mut child, relabel);
                    let key = match relabel(&key) {
                        Some(Value::Number(new)) => new.to_string(),
                        _ => key,
                    };
                    map.insert(key, child);
                }
            }
            _ => {}
        }
    }
    walk(&mut value, &relabel_text);
    relabel_history_stamps_v1(&mut value, objects);
    relabel_checkpoint_world_v1(&mut value, objects);
    let count = objects.len();
    let items = value["objects"]["items"].as_array_mut().unwrap();
    let old = std::mem::take(items);
    let mut new = vec![Value::Null; count];
    for (index, item) in old.into_iter().enumerate() {
        new[objects[index] as usize] = item;
    }
    *items = new;
    fn by_object(items: &mut Value) {
        if let Some(items) = items.as_array_mut() {
            items.sort_by_key(|item| item["object"].as_u64());
        }
    }
    if let Some(pass) = value
        .get_mut("pending_legend_rule_v1")
        .and_then(|pending| pending.get_mut("pass"))
    {
        if let Some(groups) = pass["groups"].as_array_mut() {
            for group in groups {
                by_object(&mut group["objects"]);
            }
        }
        by_object(&mut pass["graveyard"]);
        by_object(&mut pass["ceasing"]);
    }
    if let Some(knowledge) = value
        .get_mut("hand_knowledge")
        .and_then(Value::as_array_mut)
    {
        for observer in knowledge {
            for owner in observer.as_array_mut().into_iter().flatten() {
                by_object(owner);
            }
        }
    }
    let mut out: GameState = serde_json::from_value(value).unwrap();
    if stack_items.len() == 1 {
        let (&old, &new) = stack_items.first_key_value().unwrap();
        // A singleton can move to a fresh id. Reserve it in the saved
        // allocator too if the checkpoint already owned that stack id.
        out.engine.next_stack_item_id = out.engine.next_stack_item_id.max(new);
        if let Some(checkpoint) = out
            .engine
            .linked_aura_operation_v1
            .pending_meddling_mage_v1
            .as_mut()
        {
            let next = &mut checkpoint.original.engine.next_stack_item_id;
            if *next >= old {
                *next = (*next).max(new);
            }
        }
    }
    crate::effect::refresh_binding_fingerprints_v1(&mut out);
    redigest_checkpoint_v1(&mut out);
    out
}

/// The FlatV9 history's turn stamps (`flat_v9_history_v1::TurnStampV1`:
/// entries and plots) name objects by arena id as plain numbers, which the
/// tag walk does not see; a renumbering moves them with their objects.
fn relabel_history_stamps_v1(state: &mut serde_json::Value, objects: &[u32]) {
    for list in ["entries", "plots"] {
        let Some(stamps) = state
            .pointer_mut(&format!("/flat_v9_history_v1/{list}"))
            .and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        for stamp in stamps {
            if let Some(old) = stamp["object"].as_u64() {
                stamp["object"] = objects[old as usize].into();
            }
        }
    }
}

/// A renumbering of an entry checkpoint's saved world
/// (`pending_meddling_mage_v1.original`, a whole state): its arena is
/// reordered as the live one is and its hand knowledge re-sorted, when it
/// holds as many objects as the live arena.
fn relabel_checkpoint_world_v1(value: &mut serde_json::Value, objects: &[u32]) {
    use serde_json::Value;
    let Some(original) =
        value.pointer_mut("/engine/linked_aura_operation_v1/pending_meddling_mage_v1/original")
    else {
        return;
    };
    relabel_history_stamps_v1(original, objects);
    if let Some(items) = original
        .pointer_mut("/objects/items")
        .and_then(Value::as_array_mut)
    {
        if items.len() == objects.len() {
            let old = std::mem::take(items);
            let mut new = vec![Value::Null; objects.len()];
            for (index, item) in old.into_iter().enumerate() {
                new[objects[index] as usize] = item;
            }
            *items = new;
        }
    }
    if let Some(knowledge) = original
        .get_mut("hand_knowledge")
        .and_then(Value::as_array_mut)
    {
        for observer in knowledge {
            for owner in observer.as_array_mut().into_iter().flatten() {
                if let Some(entries) = owner.as_array_mut() {
                    entries.sort_by_key(|entry| entry["object"].as_u64());
                }
            }
        }
    }
}

/// The recorded origin digest of an entry checkpoint, recomputed from its
/// renumbered saved world in the recorded digest's version, as the engine
/// checks it (`linked_aura_operation_v1::origin_digest_matches`: v1 hashes
/// the state's JSON; v2 a domain tag, the history length, the history's v2
/// chain and the state's JSON with its history written as `[]`).
fn redigest_checkpoint_v1(state: &mut GameState) {
    use crate::linked_aura_operation_v1::GeneralChoiceV36 as C;
    let Some(pending) = state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
        .as_mut()
    else {
        return;
    };
    let crate::eternal_sideboard_s1b_v1::meddling_mage_entry::CheckpointV1 {
        original, choice, ..
    } = &mut **pending;
    let (C::ReanimateMetamorphV1 {
        original_sha256, ..
    }
    | C::CopyEntryOptionV1 {
        original_sha256, ..
    }
    | C::VialMetamorphV1 {
        original_sha256, ..
    }
    | C::ShowAndTellV1 {
        original_sha256, ..
    }) = choice
    else {
        return;
    };
    let world: &GameState = original;
    *original_sha256 = if original_sha256.starts_with("v2:") {
        let history = &world.engine.event_history;
        let mut digest = Sha256::new();
        digest.update(b"mtg-kernel/linked-aura-origin/v2");
        digest.update(u64::try_from(history.len()).unwrap().to_le_bytes());
        digest.update(history.chain_digest_v2());
        history.omitted_v2(|| digest.update(serde_json::to_vec(world).unwrap()));
        format!("v2:{:x}", digest.finalize())
    } else {
        format!("{:x}", Sha256::digest(serde_json::to_vec(world).unwrap()))
    };
}

/// `session`'s live decision rebuilt from `state` with the session's own
/// configuration and surface settings, carrying a surface reshape in
/// progress renamed by `objects` (`rebuilt_with_state_v1`).
fn imported_session_v1(
    session: &FastActorSessionV1,
    state: GameState,
    objects: &[u32],
) -> FastActorSessionV1 {
    let ids: std::collections::BTreeMap<u64, u64> = objects
        .iter()
        .enumerate()
        .map(|(old, &new)| (old as u64, u64::from(new)))
        .collect();
    session.rebuilt_with_state_v1(state, &ids)
}

/// Replays `substeps` on `session`'s live decision, each answer an earlier
/// substep of the first decision's physical decision.
fn replay_substeps_v1(session: &mut FastActorSessionV1, substeps: &[u32]) -> Result<(), String> {
    let crate::rl_session::FastActorResponseV1::Decision(first) = session.current_response() else {
        return Err("the rebuilt session has no decision".into());
    };
    let physical = first.physical_decision_id;
    for &index in substeps {
        let d = decision_v1(session);
        session
            .step(d.episode_id, d.step, index)
            .map_err(|error| format!("replaying row {index}: {error:?}"))?;
        let crate::rl_session::FastActorResponseV1::Decision(next) = session.current_response()
        else {
            return Err("the replay ended the decision".into());
        };
        if next.physical_decision_id != physical {
            return Err("the replay left its physical decision".into());
        }
    }
    Ok(())
}

/// `state` rebuilt as `session`'s decision (`imported_session_v1`, renamed
/// by `objects`), then the answers of `substeps` the rebuild does not
/// already hold replayed within its physical decision, so every B21 rebuild
/// reaches the live decision's substep (round-4 delta review, finding 1).
/// A partially selected trigger order lives only in the session surface,
/// which a rebuild from a state does not carry: the rebuild presents the
/// order's first substep and replays every earlier answer. A live combat
/// scan's cursor and selected candidates travel with `session`'s surface
/// context, which the import restores: the rebuild presents the scan at its
/// own substep, and only the answers past it replay (round-5 delta review,
/// finding 1). A rebuild from a fresh session restores no scan and replays
/// the whole prefix.
pub(crate) fn rebuilt_at_v1(
    session: &FastActorSessionV1,
    state: GameState,
    objects: &[u32],
    substeps: &[u32],
) -> Result<FastActorSessionV1, String> {
    let mut rebuilt = imported_session_v1(session, state, objects);
    let crate::rl_session::FastActorResponseV1::Decision(first) = rebuilt.current_response() else {
        return Err("the rebuilt session has no decision".into());
    };
    let restored = usize::try_from(first.substep_index).unwrap();
    let Some(rest) = substeps.get(restored..) else {
        return Err(format!(
            "the rebuild restored substep {restored}, past its {} recorded answers",
            substeps.len()
        ));
    };
    replay_substeps_v1(&mut rebuilt, rest)?;
    Ok(rebuilt)
}

/// `session`'s live decision under a renumbering (see `renumbering_v1`).
fn relabeled_session_v1(
    session: &FastActorSessionV1,
    objects: &[u32],
    stack_items: &std::collections::BTreeMap<u64, u64>,
) -> FastActorSessionV1 {
    imported_session_v1(
        session,
        relabeled_state_v1(session.game_state(), objects, stack_items),
        objects,
    )
}

#[test]
fn flat_v9_rebuild_keeps_renumbered_spell_copy_records() {
    use crate::event::CommittedEvent;
    use crate::state::Target;

    let actor = PlayerId::P0;
    let mut state = ready_v1(actor);
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    engine::issue_and_step_for_test(
        &mut state,
        Action::ChooseTarget(Target::Player(actor.opponent())),
    )
    .unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let cast = state.stack.last().unwrap().v4.stack_item_id;
    let (first, first_row) = engine::copy_spell_for(&mut state, bolt, actor).unwrap();
    let (second, second_row) = engine::copy_spell_for(&mut state, bolt, actor).unwrap();

    let (mut objects, _) = renumbering_v1(&state, 0);
    objects.swap(first.0 as usize, second.0 as usize);
    let stack_items = std::collections::BTreeMap::from([
        (cast.0, second_row.0),
        (first_row.0, first_row.0),
        (second_row.0, cast.0),
    ]);

    // Rebuild while both copies are live, then again after the top copy
    // ceases. The same renumbering must apply to its saved departure.
    for after_departure in [false, true] {
        if after_departure {
            for _ in 0..2 {
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::CastSpellOrPass { .. }
                ));
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            engine::advance_until_decision(&mut state);
            assert!(!state.stack.iter().any(|item| item.source == second));
        }
        let run = RunV1::new("copy-record-renumbering".into(), actor, state.clone());
        let rebuilt = relabeled_session_v1(&run.session, &objects, &stack_items);
        assert!(matches!(
            rebuilt.current_response(),
            crate::rl_session::FastActorResponseV1::Decision(_)
        ));
        assert_eq!(
            rebuilt.diagnostic_current_action_semantics().unwrap(),
            run.menu()
        );
        let restored = rebuilt.game_state();
        let expected_top = if after_departure { first } else { second };
        assert_eq!(
            restored.stack.last().unwrap().source.0,
            objects[expected_top.0 as usize]
        );
        assert_eq!(
            restored.engine.event_history.iter().any(|event| {
                matches!(event, CommittedEvent::SpellCopyCeasedV1 { copy, stack_item_id }
                    if copy.0 == objects[second.0 as usize] && *stack_item_id == cast)
            }),
            after_departure
        );
    }
}

/// #1151: a B21 rebuild while a Storm trigger waits on the stack. Weather
/// the Storm sits under its trigger, after two Lightning Bolts. Seeds 1 to 3
/// renumber every stack identity, and a full reversal then turns their whole
/// numeric order around, so the trigger's number falls below its producing
/// cast's. Each rebuild keeps the decision, the restore check accepts the
/// trigger's binding, and play goes on: the trigger copies Weather the Storm
/// twice.
#[test]
fn flat_v9_rebuild_keeps_a_renumbered_live_storm_trigger() {
    use crate::event::CommittedEvent;
    use crate::state::{StackItemKind, Target};

    let actor = PlayerId::P0;
    let mut state = ready_v1(actor);
    let bolts = [(); 2].map(|()| put(&mut state, actor, "Lightning Bolt", Zone::Hand));
    let weather = put(&mut state, actor, "Weather the Storm", Zone::Hand);
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::R, 2), (ManaColor::G, 1), (ManaColor::C, 1)],
    );
    for bolt in bolts {
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
        engine::issue_and_step_for_test(
            &mut state,
            Action::ChooseTarget(Target::Player(actor.opponent())),
        )
        .unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
    }
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(weather)).unwrap();
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let [.., producer, trigger] = state.stack.as_slice() else {
        panic!("Weather the Storm and its trigger are on the stack");
    };
    assert_eq!(
        (producer.source, producer.kind),
        (weather, StackItemKind::Spell)
    );
    assert_eq!(
        (trigger.source, trigger.kind),
        (weather, StackItemKind::TriggeredAbility)
    );
    let (producer, trigger) = (producer.v4.stack_item_id.0, trigger.v4.stack_item_id.0);
    assert!(producer < trigger);
    let life = [0, 1].map(|seat| state.players[seat].life);

    // Plays `state` out, passing priority until the stack is empty, and
    // returns its Storm batch records with their history positions.
    let play_out = |label: &str, played: &mut GameState| {
        while !played.stack.is_empty() {
            match engine::advance_until_decision(played) {
                Decision::CastSpellOrPass { .. } => {
                    engine::issue_and_step_for_test(played, Action::Pass).unwrap();
                }
                other => panic!("{label}: {other:?}"),
            }
        }
        played
            .engine
            .event_history
            .of_kinds_v2(&[crate::event_history_v1::EventKindV1::StormCopiesCreatedV1])
            .map(|(at, event)| (at, event.clone()))
            .collect::<Vec<_>>()
    };
    let baseline = play_out("unrenumbered", &mut state.clone());
    assert!(
        matches!(baseline.as_slice(), [(_, CommittedEvent::StormCopiesCreatedV1 { trigger: recorded, copies, .. })]
            if recorded.0 == trigger && copies.len() == 2),
        "{baseline:?}"
    );
    let run = RunV1::new("storm-trigger-renumbering".into(), actor, state.clone());
    // Every stack identity the state names, live or historical.
    let ids: Vec<u64> = renumbering_v1(&state, 1).1.into_keys().collect();
    assert!(ids.contains(&producer) && ids.contains(&trigger));
    let reversal: std::collections::BTreeMap<u64, u64> =
        ids.iter().copied().zip(ids.iter().rev().copied()).collect();
    for (seed, full_reversal) in [(1, false), (2, false), (3, false), (1, true)] {
        let (objects, mut stack_items) = renumbering_v1(&state, seed);
        if full_reversal {
            stack_items = reversal.clone();
            assert!(stack_items[&trigger] < stack_items[&producer]);
        }
        let label = format!("seed {seed}, full reversal {full_reversal}");
        let renumbered = relabeled_state_v1(&state, &objects, &stack_items);
        engine::validate_storm_cast_receipts_v1(&renumbered)
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        let rebuilt = relabeled_session_v1(&run.session, &objects, &stack_items);
        assert_eq!(
            rebuilt.diagnostic_current_action_semantics(),
            Some(run.menu()),
            "{label}: {:?}",
            rebuilt.current_response()
        );
        let mut played = rebuilt.game_state().clone();
        // The rebuilt game records the same batch at the same position,
        // under the renumbering (lead ruling 2026-12-08, condition 1).
        let renumber = |id: crate::ids::StackItemId| {
            crate::ids::StackItemId(stack_items.get(&id.0).copied().unwrap_or(id.0))
        };
        let expected: Vec<_> = baseline
            .iter()
            .map(|(at, event)| match event {
                CommittedEvent::StormCopiesCreatedV1 {
                    trigger,
                    cast,
                    copies,
                } => (
                    *at,
                    CommittedEvent::StormCopiesCreatedV1 {
                        trigger: renumber(*trigger),
                        cast: *cast,
                        copies: copies.iter().map(|copy| renumber(*copy)).collect(),
                    },
                ),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(play_out(&label, &mut played), expected, "{label}");
        assert_eq!(
            played
                .objects
                .get(ObjectId(objects[weather.0 as usize]))
                .zone,
            Zone::Graveyard,
            "{label}"
        );
        // Weather the Storm and its two copies each gain 3 life; the Bolts
        // deal 3 each.
        assert_eq!(
            [0, 1].map(|seat| played.players[seat].life),
            [life[0] + 9, life[1] - 6],
            "{label}"
        );
    }
}

#[test]
fn flat_v9_rebuild_keeps_reanimated_glint_hawk_offer_after_control_changes() {
    use crate::card_def::card_id_by_name;
    use crate::engine::OptionalCostChoice;
    use crate::rl_session::FastActorResponseV1;

    let (state, _) = crate::infoset_v1::reanimated_glint_hawk_offer();
    let hawk = state.engine.pending_optional_cost.as_ref().unwrap().source;
    let petal = state.players[PlayerId::P1.index()].battlefield[0];
    assert_eq!(
        state.objects.get(petal).card_def,
        card_id_by_name("Lotus Petal").unwrap()
    );
    let live = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state);
    let menu = live.diagnostic_current_action_semantics().unwrap();
    let pay = menu
        .iter()
        .position(|action| {
            matches!(
                action,
                ActionSemanticV1::ChooseOptionalCostWhich {
                    actor: PlayerSeatV1::P1,
                    choice: OptionalCostChoice::ReturnPermanent,
                }
            )
        })
        .expect("P1 can return the artifact");

    let (objects, stack_items) = renumbering_v1(live.game_state(), 1);
    assert!(objects
        .iter()
        .enumerate()
        .any(|(old, &new)| old != new as usize));
    let mut rebuilt = relabeled_session_v1(&live, &objects, &stack_items);
    let decision = decision_v1(&rebuilt);
    assert_eq!(decision.acting_player, PlayerSeatV1::P1);
    assert_eq!(rebuilt.diagnostic_current_action_semantics().unwrap(), menu);
    let hawk = ObjectId(objects[hawk.0 as usize]);
    let petal = ObjectId(objects[petal.0 as usize]);
    assert_eq!(
        rebuilt
            .game_state()
            .engine
            .pending_optional_cost
            .as_ref()
            .unwrap()
            .source,
        hawk
    );

    let after = rebuilt
        .step(decision.episode_id, decision.step, pay as u32)
        .unwrap();
    assert!(
        matches!(after, FastActorResponseV1::Decision(_)),
        "{after:?}"
    );
    let resumed = rebuilt.game_state();
    assert!(resumed.engine.pending_optional_cost.is_none());
    assert_eq!(resumed.objects.get(hawk).zone, Zone::Battlefield);
    assert_eq!(resumed.objects.get(hawk).controller, PlayerId::P0);
    assert_eq!(resumed.objects.get(petal).zone, Zone::Hand);
}

/// The FlatV9 tensor digest of a rebuilt session's live decision; B21 needs
/// it on both sides, so a refusal or a missing decision is an error.
fn imported_digest_v1(session: &FastActorSessionV1) -> Result<String, String> {
    match session.current_response() {
        crate::rl_session::FastActorResponseV1::Decision(_) => encode_v1(session)
            .map(|(tensor, pairs)| tensor_digest_v1(&tensor, &pairs))
            .map_err(|outcome| format!("FlatV9 refuses it: {outcome:?}")),
        other => Err(format!("no live decision: {other:?}")),
    }
}

/// The rehearsal recorder (`flat_policy_v6::recorder_v1`) writes what the
/// strict reader needs. With an episode open for each seat, the staged
/// trigger order above an S stack is played row by row (eighteen substeps
/// of one physical decision, then the triggers' priority decisions), and
/// each decision FlatV9 scores is recorded once, before it is applied; a
/// second encode of the same decision adds nothing. The reader then rebuilds
/// every visit, replays its recovered substeps to its exact menu and checks
/// B21 at each admitted one, reading exactly the recorded visits. The same
/// records with one visit dropped, or with a record cut short, fail.
#[test]
fn flat_v9_b21_recorder_writes_what_the_reader_checks() {
    use crate::flat_policy_v6::recorder_v1;
    let root = std::env::temp_dir().join(format!(
        "mtg-kernel-flat-v9-b21-recorder-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let recorded_dir = root.join("recorded");
    let mut recorded = 0_u64;
    for actor in SEATS {
        let mut session = staged_hidden_sources_above_a_stack_target_v1(actor);
        assert!(!recorder_v1::recording_v1());
        recorder_v1::begin_episode_v1(
            &recorded_dir,
            &label_v1("recorded-staged", actor),
            "cube-limited40-fixture",
        )
        .unwrap();
        let mut decisions = 0_u64;
        for _ in 0..24 {
            let crate::rl_session::FastActorResponseV1::Decision(d) = session.current_response()
            else {
                break;
            };
            // The scoring encode records the decision, once.
            encode_v1(&session).unwrap();
            encode_v1(&session).unwrap();
            decisions += 1;
            let menu = session.diagnostic_current_action_semantics().unwrap();
            let row = menu.iter().position(is_pass_v1).unwrap_or(0);
            session
                .step(d.episode_id, d.step, u32::try_from(row).unwrap())
                .unwrap();
        }
        assert_eq!(recorder_v1::end_episode_v1("fixture"), Ok(decisions));
        assert!(!recorder_v1::recording_v1());
        recorded += decisions;
    }
    let report = read_recorded_states_v1(&recorded_dir);
    assert_eq!(report.failures, Vec::<String>::new());
    assert_eq!(u64::try_from(report.visits).unwrap(), recorded);
    assert_eq!(report.records, SEATS.len());
    assert!(report.checked > 0);
    // The order's later substeps replay a recovered prefix.
    let record_path = recorded_dir.join(format!(
        "{}.json",
        label_v1("recorded-staged", PlayerId::P0)
    ));
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    let longest = record["visits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|visit| visit["substeps"].as_array().map_or(0, Vec::len))
        .max();
    assert!(longest.is_some_and(|substeps| substeps >= 8), "{longest:?}");
    // One visit dropped, from the record's first seven.
    let dropped_dir = root.join("dropped");
    std::fs::create_dir_all(&dropped_dir).unwrap();
    let mut dropped = record.clone();
    let visits = dropped["visits"].as_array_mut().unwrap();
    visits.truncate(7);
    visits.remove(5);
    dropped["visit_count"] = 7.into();
    std::fs::write(
        dropped_dir.join("dropped.json"),
        serde_json::to_vec(&dropped).unwrap(),
    )
    .unwrap();
    let report = read_recorded_states_v1(&dropped_dir);
    assert!(
        report
            .failures
            .iter()
            .any(|failure| failure.contains("where visit 5 belongs")),
        "{:?}",
        report.failures
    );
    assert!(
        report
            .failures
            .iter()
            .any(|failure| failure.contains("for the recorded count")),
        "{:?}",
        report.failures
    );
    // A record cut short.
    let cut_dir = root.join("cut");
    std::fs::create_dir_all(&cut_dir).unwrap();
    let bytes = std::fs::read(&record_path).unwrap();
    std::fs::write(cut_dir.join("cut.json"), &bytes[..bytes.len() / 2]).unwrap();
    let report = read_recorded_states_v1(&cut_dir);
    assert!(
        report
            .failures
            .iter()
            .any(|failure| failure.contains("unreadable record")),
        "{:?}",
        report.failures
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Final review, finding 4: the recorder records each answer the session
/// applies, and the reader checks every replayed prefix against those
/// answers. The opponent attacks with Carnage Interpreter, which has no
/// menace while its controller holds two cards, into `actor`'s two Myr
/// Enforcers: the defender's second inclusion has the same menu whether the
/// first blocker was included or not. For both choices, the record written
/// through the recorder's own path (the scoring encode, then the session's
/// step) gives the second inclusion exactly the answer given at the first,
/// and the reader accepts it; the include record carrying the exclude
/// record's prefix fails.
#[test]
fn flat_v9_b21_recorder_records_each_applied_answer() {
    use crate::flat_policy_v6::recorder_v1;
    let root = std::env::temp_dir().join(format!(
        "mtg-kernel-flat-v9-b21-answers-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut records = Vec::new();
    for include_first in [true, false] {
        let mut state = ready_v1(opponent);
        let carnage = put(
            &mut state,
            opponent,
            "Carnage Interpreter",
            Zone::Battlefield,
        );
        for _ in 0..2 {
            put(&mut state, opponent, "Island", Zone::Hand);
            put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        }
        let mut session = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state);
        let dir = root.join(if include_first { "include" } else { "exclude" });
        recorder_v1::begin_episode_v1(&dir, "blocks", "cube-engine-windows-fixture").unwrap();
        let mut first_answer = None;
        let mut blocked = false;
        for _ in 0..64 {
            let crate::rl_session::FastActorResponseV1::Decision(d) = session.current_response()
            else {
                break;
            };
            // The scoring encode records the decision.
            encode_v1(&session).unwrap();
            let menu = session.diagnostic_current_action_semantics().unwrap();
            if blocked && session.game_state().step == Step::Main2 && menu.iter().any(is_pass_v1) {
                break;
            }
            let blocking = menu
                .iter()
                .any(|row| matches!(row, ActionSemanticV1::ChooseBlockerInclusion { .. }));
            let index = menu
                .iter()
                .position(|row| match row {
                    ActionSemanticV1::ChooseAttackerInclusion {
                        attacker, include, ..
                    } => (attacker.arena_id == carnage.0) == *include,
                    // The first blocker as chosen; the second always included.
                    ActionSemanticV1::ChooseBlockerInclusion { include, .. } => {
                        *include == (d.substep_index > 0 || include_first)
                    }
                    _ => false,
                })
                .or_else(|| menu.iter().position(is_pass_v1))
                .unwrap_or(0);
            let index = u32::try_from(index).unwrap();
            if blocking {
                blocked = true;
                if d.substep_index == 0 {
                    first_answer = Some(index);
                }
            }
            session.step(d.episode_id, d.step, index).unwrap();
        }
        recorder_v1::end_episode_v1("fixture").unwrap();
        let record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("blocks.json")).unwrap()).unwrap();
        let second = record["visits"]
            .as_array()
            .unwrap()
            .iter()
            .find(|visit| {
                visit["menu"]
                    .as_str()
                    .is_some_and(|menu| menu.starts_with("choose_blocker_inclusion"))
                    && visit["substep_index"] == 1
            })
            .unwrap_or_else(|| panic!("the second inclusion was recorded: {record}"))
            .clone();
        assert_eq!(
            second["substeps"],
            serde_json::json!([first_answer.unwrap()]),
            "include_first {include_first}: the second inclusion replays the answer given"
        );
        let report = read_recorded_states_v1(&dir);
        assert_eq!(report.failures, Vec::<String>::new());
        records.push((dir, record, second));
    }
    // The two choices reach the same menu by different answers.
    let (include, exclude) = (&records[0], &records[1]);
    assert_eq!(include.2["menu_sha256"], exclude.2["menu_sha256"]);
    assert_ne!(include.2["substeps"], exclude.2["substeps"]);
    let mut swapped = include.1.clone();
    for visit in swapped["visits"].as_array_mut().unwrap() {
        if visit["index"] == include.2["index"] {
            visit["substeps"] = exclude.2["substeps"].clone();
        }
    }
    let dir = root.join("swapped");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("blocks.json"),
        serde_json::to_vec(&swapped).unwrap(),
    )
    .unwrap();
    let report = read_recorded_states_v1(&dir);
    assert!(
        report
            .failures
            .iter()
            .any(|failure| failure.contains("not the answers recorded")),
        "{:?}",
        report.failures
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Seeds of the renumberings each admitted decision is checked under.
const RENUMBERING_SEEDS_V1: [u64; 3] = [1, 2, 3];

/// A hidden occurrence of design v8 B21 (rule H's): its label, its captured
/// source incarnation and how a substitution re-points it.
struct OccurrenceV1 {
    label: String,
    captured: ObjectId,
    zone: Zone,
    kind: OccurrenceKindV1,
}

enum OccurrenceKindV1 {
    /// A nonspell stack entry or the suspended effect's resolving item, or a
    /// departed StackItem target, by the item's stack-item id: every copy of
    /// the item, its execution context and every stack-item target naming
    /// it.
    Item(crate::ids::StackItemId),
    /// One of the actor's own staged triggers whose source the projection
    /// cannot name (its `PendingTrigger{p}` record), by pending position.
    Trigger(usize),
}

/// The occurrences of design v8 B21 in `session`'s live state: a stack entry
/// or the suspended effect's resolving item (`Stack{i}`, `PendingEffect`), a
/// departed StackItem target, and one of the actor's own staged triggers
/// (`PendingTrigger{p}`), each kept when its captured source is hidden: a
/// library, or a hand the actor does not own. A staged trigger's record
/// exists only when the projection cannot name its source, so such a
/// trigger is hidden by construction, whatever its captured zone. Each
/// occurrence carries its captured zone.
fn occurrences_v1(session: &FastActorSessionV1) -> Vec<OccurrenceV1> {
    let state = session.game_state();
    let d = decision_v1(session);
    let actor = player_of_v1(d.acting_player);
    let hidden = |source: ObjectId, zone: Zone| {
        zone == Zone::Library || (zone == Zone::Hand && state.objects.get(source).owner != actor)
    };
    let mut out = Vec::new();
    let mut items: Vec<(String, &crate::state::StackItem)> = state
        .stack
        .iter()
        .enumerate()
        .map(|(index, item)| (format!("/stack/{index}"), item))
        .collect();
    if let Some(pending) = state.engine.pending_effect.as_ref() {
        items.push((
            "/engine/pending_effect/resolving_item".to_owned(),
            &pending.resolving_item,
        ));
    }
    let present: Vec<_> = items
        .iter()
        .map(|(_, item)| item.v4.stack_item_id)
        .collect();
    for (pointer, item) in &items {
        // An ability's captured source is its ability contract, a spell's its
        // stack contract; without one, the live source.
        let (captured, zone) = item
            .v4
            .ability_source_contract
            .map(|contract| (contract.source, contract.zone))
            .or_else(|| {
                item.v4
                    .source_contract
                    .map(|contract| (contract.source, contract.zone))
            })
            .unwrap_or_else(|| (item.source, state.objects.get(item.source).zone));
        if hidden(captured, zone) {
            out.push(OccurrenceV1 {
                label: pointer.clone(),
                captured,
                zone,
                kind: OccurrenceKindV1::Item(item.v4.stack_item_id),
            });
        }
        // A StackItem target whose item has departed keeps its captured
        // source in the target contract alone.
        let contracts = item.v4.target_contracts.iter().chain(
            state
                .engine
                .pending_effect
                .as_ref()
                .filter(|_| pointer.starts_with("/engine"))
                .map(|pending| pending.ctx.target_contracts.as_slice())
                .unwrap_or_default(),
        );
        for (slot, contract) in contracts.enumerate() {
            if let crate::state::StackTargetContractV4::StackItem {
                stack_item_id,
                source,
                source_zone,
                ..
            } = contract
            {
                if !present.contains(stack_item_id)
                    && hidden(*source, *source_zone)
                    && !out.iter().any(|occurrence| {
                        matches!(occurrence.kind, OccurrenceKindV1::Item(id) if id == *stack_item_id)
                    })
                {
                    out.push(OccurrenceV1 {
                        label: format!("{pointer}/target/{slot}"),
                        captured: *source,
                        zone: *source_zone,
                        kind: OccurrenceKindV1::Item(*stack_item_id),
                    });
                }
            }
        }
    }
    // The actor's staged triggers the projection cannot name.
    let observation = {
        let _scope = crate::flat_policy_v6::v9_scope_v1();
        session.flat_v9_observation_json_v1(d).ok()
    };
    for (position, trigger) in state.engine.pending_triggers.iter().enumerate() {
        let unnamed = observation.as_ref().is_some_and(|observation| {
            observation["projection"]["engine_context"]["pending_triggers"][position]["source"]
                .is_null()
        });
        let Some(contract) = trigger.source_contract else {
            continue;
        };
        if trigger.controller == actor && unnamed {
            out.push(OccurrenceV1 {
                label: format!("/engine/pending_triggers/{position}"),
                captured: contract.source,
                zone: contract.zone,
                kind: OccurrenceKindV1::Trigger(position),
            });
        }
    }
    out
}

/// Design v8 B21's hidden-source substitutions of `session`'s live state.
/// Each hidden occurrence (`occurrences_v1`) is re-pointed, one at a time,
/// to every other object the actor cannot tell apart from its captured
/// source: of the same owner, and either now in the captured zone when the
/// actor cannot see into it (unknown to the actor, when it becomes the same
/// card, or known as the same card) or departed from that zone as the same
/// card (its incarnation there, the departed side of a variant such as F).
/// A staged trigger whose source left a public zone (the battlefield) for a
/// hidden one therefore takes only another copy that left it too: any other
/// re-pointing would give the trigger a captured incarnation the engine
/// rejects (`validate_historical_ability_source_contract`). An item's copies, its execution
/// context and every stack-item target naming it, or a staged trigger's
/// source and captured contract, then name that incarnation; never a cost
/// the item paid (a channeled card stays the discarded one). Each is a
/// test-only copy, encoded and never played on.
fn substitutions_v1(session: &FastActorSessionV1) -> Vec<(String, GameState)> {
    use serde_json::Value;
    let state = session.game_state();
    let actor = player_of_v1(decision_v1(session).acting_player);
    let known = |id: ObjectId| {
        let object = state.objects.get(id);
        state.players[object.owner.index()].library.contains(&id)
            && state.library_knowledge[actor.index()][object.owner.index()]
                .iter()
                .any(|entry| entry.object == id)
            || state
                .known_hand_cards(actor, object.owner)
                .iter()
                .any(|entry| entry.object == id)
    };
    // The incarnation an object had in `zone` before its last departure from
    // it: its zone change count less the moves since that departure.
    let departed_generation = |id: ObjectId, zone: Zone| {
        let moves: Vec<_> = state
            .engine
            .event_history
            .iter()
            .filter_map(|event| match event {
                crate::event::CommittedEvent::ZoneChange { object, from, .. } if *object == id => {
                    Some(*from)
                }
                _ => None,
            })
            .collect();
        let last = moves.iter().rposition(|from| *from == zone)?;
        state
            .objects
            .get(id)
            .zone_change_count
            .checked_sub(u32::try_from(moves.len() - last).ok()?)
    };
    let mut out = Vec::new();
    for occurrence in occurrences_v1(session) {
        let captured = occurrence.captured;
        let zone = occurrence.zone;
        let original = state.objects.get(captured);
        let owner = original.owner;
        let hidden_zone = zone == Zone::Library || (zone == Zone::Hand && owner != actor);
        let substitutes: Vec<(ObjectId, u32)> = state
            .objects
            .iter()
            .map(|(id, _)| id)
            .filter(|&id| id != captured && state.objects.get(id).owner == owner)
            .filter_map(|id| {
                let object = state.objects.get(id);
                if object.zone == zone {
                    (hidden_zone && (!known(id) || object.card_def == original.card_def))
                        .then_some((id, object.zone_change_count))
                } else if object.card_def == original.card_def {
                    departed_generation(id, zone).map(|generation| (id, generation))
                } else {
                    None
                }
            })
            .collect();
        for (substitute, generation) in substitutes {
            let mut value = tagged_state_v1(state);
            let tag = |id: ObjectId| {
                Value::String(format!("{}{}", crate::ids::OBJECT_ID_TAG_PREFIX_V1, id.0))
            };
            fn repoint_key(
                map: &mut serde_json::Map<String, Value>,
                key: &str,
                from: &Value,
                to: &Value,
                generation: u32,
            ) {
                if map.get(key) != Some(from) {
                    return;
                }
                map.insert(key.to_owned(), to.clone());
                if let Some(partner) = crate::infoset_v1::rewrite::generation_partner(key, map) {
                    map.insert(partner, generation.into());
                } else if map.contains_key("zone_change_count") {
                    map.insert("zone_change_count".into(), generation.into());
                }
            }
            fn repoint_contracts(
                map: &mut serde_json::Map<String, Value>,
                from: &Value,
                to: &Value,
                generation: u32,
            ) {
                for key in ["ability_source_contract", "source_contract"] {
                    if let Some(Value::Object(contract)) = map.get_mut(key) {
                        repoint_key(contract, "source", from, to, generation);
                    }
                }
            }
            fn repoint_occurrence(
                value: &mut Value,
                item: &Value,
                from: &Value,
                to: &Value,
                generation: u32,
            ) {
                match value {
                    Value::Object(map) => {
                        // A stack-item target naming the item: its captured
                        // source. The suspended effect's execution context
                        // of the item: its source and captured contracts.
                        if map.get("stack_item_id") == Some(item) {
                            repoint_key(map, "source", from, to, generation);
                            repoint_contracts(map, from, to, generation);
                        }
                        // A copy of the item: its source and captured
                        // contracts.
                        if map.get("v4").and_then(|v4| v4.get("stack_item_id")) == Some(item) {
                            repoint_key(map, "source", from, to, generation);
                            if let Some(Value::Object(v4)) = map.get_mut("v4") {
                                repoint_contracts(v4, from, to, generation);
                            }
                        }
                        map.values_mut().for_each(|child| {
                            repoint_occurrence(child, item, from, to, generation)
                        });
                    }
                    Value::Array(items) => items
                        .iter_mut()
                        .for_each(|child| repoint_occurrence(child, item, from, to, generation)),
                    _ => {}
                }
            }
            let (from, to) = (tag(captured), tag(substitute));
            match occurrence.kind {
                OccurrenceKindV1::Item(id) => {
                    let item_tag =
                        Value::String(format!("{}{}", STACK_ITEM_ID_TAG_PREFIX_V1, id.0));
                    repoint_occurrence(&mut value, &item_tag, &from, &to, generation);
                }
                OccurrenceKindV1::Trigger(position) => {
                    if let Some(Value::Object(trigger)) =
                        value.pointer_mut(&format!("/engine/pending_triggers/{position}"))
                    {
                        repoint_key(trigger, "source", &from, &to, generation);
                        repoint_contracts(trigger, &from, &to, generation);
                    }
                }
            }
            if state.objects.get(substitute).zone == zone {
                // An unknown card in the captured zone becomes the same card.
                let entry = &mut value["objects"]["items"][substitute.0 as usize];
                entry["card_def"] = original.card_def.into();
                entry["name"] = original.name.clone().into();
            }
            let (identity, _) = renumbering_v1(state, 0);
            let substituted =
                relabeled_tagged_state_v1(value, &identity, &std::collections::BTreeMap::new());
            out.push((
                format!(
                    "{}: source {} for {}",
                    occurrence.label, substitute.0, captured.0
                ),
                substituted,
            ));
        }
    }
    out
}

/// The actor's unknown cards, including ones whose captured engine authority
/// fixes their definition. The latter still take the occurrence substitutions
/// above when rule H permits re-pointing the occurrence.
#[derive(Default)]
struct HiddenCardsV1 {
    replaceable: Vec<ObjectId>,
    definition_bound: Vec<ObjectId>,
}

fn hidden_cards_v1(session: &FastActorSessionV1) -> Result<HiddenCardsV1, String> {
    let state = session.game_state();
    let actor = player_of_v1(decision_v1(session).acting_player);
    let extensions = {
        let _scope = crate::flat_policy_v6::v9_scope_v1();
        crate::rl::policy_observation_extensions_cube_v1(state, actor)
            .map_err(|error| error.to_string())?
    };
    // A choice can show cards without retaining their positions as library
    // knowledge. Those cards already have actor-visible identities.
    let shown: std::collections::BTreeSet<_> = extensions
        .decision_local_library
        .iter()
        .flat_map(|library| &library.cards)
        .map(|card| ObjectId(card.stable.arena_id))
        .collect();
    let bound = definition_bound_cards_v1(state);
    let mut hidden = HiddenCardsV1::default();
    for (id, object) in state.objects.iter() {
        let generation = object.zone_change_count;
        let unknown = if let Some(face) = object.v4.face_down_v1 {
            face.lookers & (1 << actor.index()) == 0
        } else {
            match object.zone {
                Zone::Hand if object.owner != actor => !state
                    .known_hand_cards(actor, object.owner)
                    .iter()
                    .any(|entry| entry.object == id && entry.zone_change_count == generation),
                Zone::Library => {
                    !shown.contains(&id)
                        && !state
                            .known_library_cards(actor, object.owner)
                            .iter()
                            .any(|entry| {
                                entry.object == id
                                    && entry.zone_change_count == generation
                                    && state.players[object.owner.index()]
                                        .library
                                        .get(entry.position as usize)
                                        == Some(&id)
                            })
                }
                _ => false,
            }
        };
        if unknown {
            if bound.contains(&id) {
                hidden.definition_bound.push(id);
            } else {
                hidden.replaceable.push(id);
            }
        }
    }
    Ok(hidden)
}

/// Captures that authenticate a particular definition. A captured face-up
/// identity is fixed even after the card leaves for a hidden zone. A capture
/// of the still-concealed face can change with that face, except when the
/// engine requires the card's own printed producer (the test-built face-down
/// activation, for example).
fn definition_bound_cards_v1(state: &GameState) -> std::collections::BTreeSet<ObjectId> {
    use crate::state::{StackItemKind, StackTargetContractV4};
    let mut bound = std::collections::BTreeSet::new();
    let mut pin = |id, card_def, generation, requires_printed| {
        let object = state.objects.get(id);
        if object.card_def == card_def
            && (requires_printed
                || object.v4.face_down_v1.is_none()
                || object.zone_change_count != generation)
            && !crate::standard_cards_v1::had_card_def(state, id, generation, card_def)
        {
            bound.insert(id);
        }
    };
    for item in live_stack_items_v1(state) {
        if let Some(source) = item.v4.ability_source_contract {
            let printed = item.kind == StackItemKind::ActivatedAbility
                && item.v4.granted_by.is_none()
                && item.v4.cauldron_grant.is_empty()
                && item.v4.full_text_activation_v1.is_empty();
            pin(
                source.source,
                source.card_def,
                source.zone_change_count,
                printed,
            );
        }
        // A physical spell's exact source and cast receipt are defined by
        // its printed producer, including for a concealed spell on stack.
        if let Some(source) = item.v4.source_contract {
            pin(
                source.source,
                source.card_def,
                source.zone_change_count,
                true,
            );
        }
    }
    for trigger in &state.engine.pending_triggers {
        if let Some(source) = trigger.source_contract {
            pin(
                source.source,
                source.card_def,
                source.zone_change_count,
                false,
            );
        }
    }
    let targets = live_stack_items_v1(state)
        .flat_map(|item| &item.v4.target_contracts)
        .chain(
            state
                .engine
                .pending_triggers
                .iter()
                .flat_map(|trigger| &trigger.target_contracts),
        )
        .chain(
            state
                .engine
                .pending_effect
                .iter()
                .flat_map(|pending| &pending.ctx.target_contracts),
        );
    for target in targets {
        match *target {
            StackTargetContractV4::Object {
                object,
                card_def,
                zone_change_count,
                ..
            } => pin(object, card_def, zone_change_count, false),
            StackTargetContractV4::StackItem {
                source,
                card_def,
                source_zone_change_count,
                ..
            } => pin(source, card_def, source_zone_change_count, false),
            StackTargetContractV4::Player(_) => {}
        }
    }
    bound
}

fn replace_hidden_card_v1(object: &mut crate::state::GameObject, card_def: u16) {
    object.card_def = card_def;
    object.name = crate::card_def::CARD_DEFS[usize::from(card_def)]
        .name
        .into();
    if object.v4.face_down_v1.is_none() {
        let printed = crate::state::ObjectStateV4::from_card_def(card_def);
        object.v4.effective_color_mask = printed.effective_color_mask;
        object.v4.effective_subtype_ids = printed.effective_subtype_ids;
        object.v4.ward_generic = printed.ward_generic;
    }
}

/// Change the definition in private captures of the same concealed
/// incarnation. A granted ability retains its controller, donor, effect
/// and public face-down identity. Earlier incarnations keep their
/// original definition, as do all captures of face-up cards.
fn replace_concealed_captures_v1(
    value: &mut serde_json::Value,
    tag: &serde_json::Value,
    generation: u32,
    before: u16,
    after: u16,
) {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            let capture = [
                ("object", "zone_change_count"),
                ("source", "zone_change_count"),
                ("source", "source_zone_change_count"),
            ]
            .into_iter()
            .any(|(key, count)| {
                map.get(key) == Some(tag)
                    && map.get(count).and_then(Value::as_u64) == Some(u64::from(generation))
            });
            if capture && map.get("card_def").and_then(Value::as_u64) == Some(u64::from(before)) {
                map.insert("card_def".into(), after.into());
            }
            for child in map.values_mut() {
                replace_concealed_captures_v1(child, tag, generation, before, after);
            }
        }
        Value::Array(items) => {
            for child in items {
                replace_concealed_captures_v1(child, tag, generation, before, after);
            }
        }
        _ => {}
    }
}

/// Keep the same grant in a synthetic hidden world. Only relative slots
/// move with the host's printed prefix. Neither printed uses nor dedicated
/// actions (Crew, Lurker, turn face up) are relative grants.
fn rebase_hidden_grants_v1(state: &mut GameState, id: ObjectId, before: u16) {
    use crate::card_def::CARD_DEFS;
    use crate::state::AbilityKindV4;
    if !crate::state::incarnation_zone_holds(state, id, Zone::Battlefield) {
        return;
    }
    let host = state.objects.get_mut(id);
    let generation = host.zone_change_count;
    let printed = |def: u16| CARD_DEFS[usize::from(def)].activated_abilities.len() as u16;
    let (old, new) = (printed(before), printed(host.card_def));
    if old == new {
        return;
    }
    let relative = old..u16::from(crate::eternal_cube_c9b_v1::SWIFT_RECONFIGURATION_CREW_INDEX);
    for entry in &mut host.v4.ability_uses_this_turn {
        if entry.ability_kind == AbilityKindV4::Activated && relative.contains(&entry.ability_index)
        {
            entry.ability_index = new + (entry.ability_index - old);
        }
    }
    let resolving = state
        .engine
        .pending_effect
        .iter_mut()
        .map(|p| &mut p.resolving_item);
    for item in state.stack.iter_mut().chain(resolving) {
        let Some(slot) = &mut item.v4.activated_ability_index else {
            continue;
        };
        if relative.contains(&u16::from(*slot))
            && item.v4.granted_by.is_some()
            && item.v4.ability_source_contract.is_some_and(|source| {
                source.source == id
                    && source.zone_change_count == generation
                    && source.card_def == before
            })
        {
            *slot = u8::try_from(new + (u16::from(*slot) - old)).unwrap();
        }
    }
}

/// A different physical card in the same slot. Copy-entry checkpoints
/// reconstruct their world from the saved origin, so carry the same private
/// substitution into that world and refresh its origin commitment.
fn hidden_card_state_v1(
    state: &GameState,
    id: ObjectId,
    card_def: u16,
    identity: &[u32],
) -> GameState {
    let before = state.objects.get(id);
    let mut changed = state.clone();
    replace_hidden_card_v1(changed.objects.get_mut(id), card_def);
    if let Some(checkpoint) = changed
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
        .as_mut()
    {
        let objects = &mut checkpoint.original.objects;
        if objects.try_get(id).is_some_and(|saved| {
            saved.card_def == before.card_def
                && (matches!(saved.zone, Zone::Hand | Zone::Library)
                    || saved.v4.face_down_v1.is_some())
        }) {
            replace_hidden_card_v1(objects.get_mut(id), card_def);
        }
    }
    if before.v4.face_down_v1.is_some() {
        rebase_hidden_grants_v1(&mut changed, id, before.card_def);
        let mut value = tagged_state_v1(&changed);
        let tag =
            serde_json::Value::String(format!("{}{}", crate::ids::OBJECT_ID_TAG_PREFIX_V1, id.0));
        replace_concealed_captures_v1(
            &mut value,
            &tag,
            before.zone_change_count,
            before.card_def,
            card_def,
        );
        return relabeled_tagged_state_v1(value, identity, &Default::default());
    }
    redigest_checkpoint_v1(&mut changed);
    changed
}

/// Pick a different card without changing a committed menu. During a
/// filtered search, for example, adding another legal Island would change
/// what the chooser sees. Use the engine's pending-choice validator to
/// select a compatible definition before asking either scorer to encode it.
/// `state` with hidden card `id` given another definition the engine
/// accepts, or None when every replacement prevents the entry replay from
/// consuming all confirmed answers. In that case the engine's choice fixes
/// the definition, so the card counts in `definition_bound` and
/// `bound_by_choice`.
fn substitute_hidden_card_v1(
    state: &GameState,
    id: ObjectId,
    identity: &[u32],
) -> Result<Option<(u16, GameState)>, String> {
    static REPLACEMENTS: std::sync::OnceLock<[u16; 7]> = std::sync::OnceLock::new();
    let replacements = REPLACEMENTS.get_or_init(|| {
        [
            "Forest",
            "Mountain",
            "Plains",
            "Island",
            "Swamp",
            "Lightning Bolt",
            "Firebolt",
        ]
        .map(|name| crate::card_def::card_id_by_name(name).unwrap())
    });
    let object = state.objects.get(id);
    let mut other_refusal = None;
    let remaining = crate::card_def::CARD_DEFS
        .iter()
        .enumerate()
        .filter(|(_, def)| {
            def.capability.is_fully_supported()
                && !def.is_token
                && !matches!(def.name, "Face-down creature" | "Face-down card")
        })
        .map(|(index, _)| u16::try_from(index).unwrap())
        .filter(|def| !replacements.contains(def));
    for card_def in replacements
        .iter()
        .copied()
        .chain(remaining)
        .filter(|&def| def != object.card_def)
    {
        let changed = hidden_card_state_v1(state, id, card_def, identity);
        if changed.engine.pending_effect.is_some()
            || crate::linked_aura_operation_v1::has_pending(&changed)
        {
            if let Err(error) = crate::effect::validate_pending_effect_choice(&changed) {
                if error != "entry replay did not consume every confirmed answer" {
                    other_refusal.get_or_insert(error);
                }
                continue;
            }
        }
        return Ok(Some((card_def, changed)));
    }
    match other_refusal {
        Some(reason) => Err(format!(
            "no compatible definition for hidden card {}: {reason}",
            id.0
        )),
        None => Ok(None),
    }
}

#[derive(Debug, Default)]
struct B21CountsV1 {
    stack_visits: usize,
    stack_permutations: usize,
    hidden_cards: usize,
    definition_bound: usize,
    /// Of `definition_bound`, the cards the engine's choice in progress
    /// binds (`substitute_hidden_card_v1`).
    bound_by_choice: usize,
    hidden_substitutions: usize,
    /// Renumbered menus whose rows were put back in order (`row_order`).
    reordered_menus: usize,
}

/// Checks every transformation of an admitted visit against the successful
/// live encode. When requested, export the transformations using the same
/// rebuilt sessions. A private card replacement whose Python input matches
/// the original exactly needs no duplicate parity case. A renumbering may
/// give the rows another order in the menus of three target rules, and only
/// there (`row_order`).
fn check_b21_v1(
    session: &FastActorSessionV1,
    live: Option<&str>,
    stack_targets: bool,
    substeps: &[u32],
    mut export: Option<(&str, &mut Vec<serde_json::Value>)>,
) -> Result<B21CountsV1, String> {
    let original;
    let live = match live {
        Some(live) => live,
        None => {
            original = imported_digest_v1(session)
                .map_err(|error| format!("the original decision: {error}"))?;
            &original
        }
    };
    let state = session.game_state();
    let tagged = tagged_state_v1(state);
    let (identity, no_stack_relabel) = renumbering_v1(state, 0);
    let mut stack_ids = std::collections::BTreeSet::new();
    stack_item_ids_v1(&tagged, &mut stack_ids);
    let stack_ids: Vec<_> = stack_ids.into_iter().collect();
    let live_stack = live_stack_ids_v1(state);
    let mut counts = B21CountsV1 {
        stack_visits: usize::from(!live_stack.is_empty()),
        ..Default::default()
    };
    let original_decision = decision_v1(session);
    let original_input = std::cell::OnceCell::new();
    // The last argument is the renumbering, if this rebuild has one. True: its
    // rows had another order.
    type RenumberingV1<'a> = (&'a [u32], &'a std::collections::BTreeMap<u64, u64>);
    let mut compare = |rebuilt: &FastActorSessionV1,
                       what: &str,
                       export_case: Option<bool>,
                       renumbering: Option<RenumberingV1<'_>>| {
        let digest = imported_digest_v1(rebuilt).map_err(|error| format!("{what}: {error}"))?;
        let decision = decision_v1(rebuilt);
        if decision.acting_player != original_decision.acting_player
            || decision.substep_index != original_decision.substep_index
            || decision.substep_count != original_decision.substep_count
        {
            return Err(format!(
                "{what}: the rebuild presented a different seat or substep"
            ));
        }
        let reordered = digest != live;
        if reordered {
            let back = renumbering.map_or(Ok(None), |(objects, stack_items)| {
                row_order::digest_with_rows_put_back_v1(session, rebuilt, objects, stack_items)
            });
            let reason = match back {
                Ok(Some(back)) if back == live => None,
                Ok(_) => Some(String::new()),
                Err(reason) => Some(format!(", {reason}")),
            };
            if let Some(reason) = reason {
                return Err(format!("{what}: {live} vs {digest}{reason}"));
            }
        }
        if let (Some(private_card), Some((label, exports))) = (export_case, &mut export) {
            if !private_card
                || &python_input_v1(rebuilt)
                    != original_input.get_or_init(|| python_input_v1(session))
            {
                let mut case = case_export_v1(rebuilt, format!("{label}/{what}"))
                    .ok_or_else(|| format!("{what}: the checked decision does not export"))?;
                case["admitted"] = serde_json::Value::Bool(true);
                exports.push(case);
            }
        }
        Ok(reordered)
    };
    let unchanged = relabeled_tagged_state_v1(tagged.clone(), &identity, &no_stack_relabel);
    let rebuilt = rebuilt_at_v1(session, unchanged, &identity, substeps)
        .map_err(|error| format!("the unchanged rebuild: {error}"))?;
    compare(&rebuilt, "the unchanged rebuild", None, None)?;
    for seed in RENUMBERING_SEEDS_V1 {
        let (objects, stack_items) = renumbering_from_ids_v1(state, &stack_ids, seed);
        if !stack_order_changes_v1(&stack_ids, &stack_items)
            || !stack_order_changes_v1(&live_stack, &stack_items)
        {
            return Err(format!("renumbered-{seed}: stack ids kept their order"));
        }
        let changed = relabeled_tagged_state_v1(tagged.clone(), &objects, &stack_items);
        let rebuilt = rebuilt_at_v1(session, changed, &objects, substeps)
            .map_err(|error| format!("renumbered-{seed}: {error}"))?;
        let reordered = compare(
            &rebuilt,
            &format!("renumbered-{seed}"),
            Some(false),
            Some((&objects, &stack_items)),
        )?;
        counts.reordered_menus += usize::from(reordered);
        counts.stack_permutations += counts.stack_visits;
    }
    if stack_targets {
        for (index, (occurrence, changed)) in substitutions_v1(session).into_iter().enumerate() {
            let rebuilt = rebuilt_at_v1(session, changed, &identity, substeps)
                .map_err(|error| format!("{occurrence}: {error}"))?;
            compare(
                &rebuilt,
                &format!("substitution-{index}"),
                Some(false),
                None,
            )
            .map_err(|error| format!("{occurrence}: {error}"))?;
        }
    }
    let hidden = hidden_cards_v1(session)?;
    counts.definition_bound = hidden.definition_bound.len();
    counts.hidden_cards = hidden.replaceable.len() + counts.definition_bound;
    for id in hidden.replaceable {
        let Some((definition, changed)) = substitute_hidden_card_v1(state, id, &identity)? else {
            counts.definition_bound += 1;
            counts.bound_by_choice += 1;
            continue;
        };
        let what = format!("hidden-card-{}", id.0);
        let rebuilt = rebuilt_at_v1(session, changed, &identity, substeps)
            .map_err(|error| format!("{what}: {error}"))?;
        if rebuilt.game_state().objects.get(id).card_def != definition {
            return Err(format!(
                "{what}: the rebuild lost the substituted definition"
            ));
        }
        compare(&rebuilt, &what, Some(true), None)?;
        counts.hidden_substitutions += 1;
    }
    Ok(counts)
}

/// B21 at one admitted decision, with no parity export. Each rebuild
/// replays the answers given earlier within its physical decision.
fn invariance_breaks_v1(
    session: &FastActorSessionV1,
    live: Option<&str>,
    stack_targets: bool,
    substeps: &[u32],
) -> Option<String> {
    check_b21_v1(session, live, stack_targets, substeps, None).err()
}

/// What `read_recorded_states_v1` found in a directory of records.
struct RecordedReportV1 {
    /// The records and visits read.
    records: usize,
    visits: usize,
    /// The visits only FlatV9 admits, each checked like a fixture's
    /// decision, the base successes, rebuilt and replayed to their menu, and
    /// the London pregame visits, counted only.
    checked: usize,
    base_successes: usize,
    pregame: usize,
    coverage: B21CountsV1,
    failures: Vec<String>,
    /// Every checked decision and its transformations, for Python.
    exports: Vec<serde_json::Value>,
}

/// The template a record's decisions rebuild from, by its session kind: the
/// fixtures' Cube sessions with engine windows (`cube-engine-windows-fixture`,
/// every `RunV1`) or with the staged trigger order of a large group
/// (`cube-limited40-fixture`, as every real Cube session sets it), and the
/// T13 panel's episode settings (`recorder_v1::SESSION_T13_V1`): the Cube
/// London reset with engine windows for both seats, limited40 and a stack
/// cap of 128.
pub(crate) fn recorded_template_v1(kind: &str) -> Option<FastActorSessionV1> {
    match kind {
        "cube-engine-windows-fixture" => Some(
            FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(ready_v1(PlayerId::P0)),
        ),
        "cube-limited40-fixture" => Some(FastActorSessionV1::from_cube_v1_limited40_fixture_state(
            ready_v1(PlayerId::P0),
        )),
        SESSION_CUBE_RESET_V1 => Some(cube_reset_v1(PlayerId::P0)),
        crate::flat_policy_v6::recorder_v1::SESSION_T13_V1 => {
            let forest = crate::card_def::card_id_by_name("Forest").unwrap();
            let mut session = FastActorSessionV1::reset_cube_pauper_london_windows_deck_format_v1(
                1,
                0,
                16_384,
                32_768,
                ["t13-p0".to_string(), "t13-p1".to_string()],
                [vec![forest; 40], vec![forest; 40]],
                PlayerId::P0,
                [crate::rl_session::pauper_london_v1::PauperMulliganModeV1::Learned; 2],
                [crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1; 2],
                Some(crate::sideboard::DeckFormatV1::Limited40V1),
                false,
            )
            .unwrap();
            session.set_max_stack_objects(Some(128));
            Some(session)
        }
        _ => None,
    }
}

/// B21 on the recorded decisions in `dir`, such as the unscored rehearsal's
/// (design v8 B21, B36). Each `*.json` file is one record in the B3 corpus
/// form the action-coverage fixtures write
/// (`MTG_KERNEL_FLAT_V9_B3_CORPUS_DIR`) and the rehearsal recorder writes
/// (`flat_policy_v6::recorder_v1`): `{"label", "session", "visits":
/// [...], "visit_count", "end"}`. `session` names the session settings its
/// game was played under (`recorded_template_v1`). Its visits carry their
/// indices `0..visit_count` in order; each holds `step`, the state at the
/// decision, the answers given earlier within its physical decision
/// (`substeps`: a partially selected trigger order or a combat inclusion
/// prefix, empty at its first substep), `substep_index` and `menu_sha256_v1`
/// of its menu. A London pregame visit (`pregame`, the recorder's) is
/// counted and not rebuilt, once its state is a London pregame decision and
/// its substep index is the number of its earlier answers: B21's rebuild
/// path does not carry the London manager, and a pregame decision is never
/// one only FlatV9 admits.
///
/// Each other visit is rebuilt from its state through B21's rebuild path with its
/// record's session settings, and its substeps are replayed within one
/// physical decision (`rebuilt_at_v1`), which restores the session surface.
/// The reached decision must have the recorded substep index and exactly the
/// recorded menu. Every decision only FlatV9 admits is then checked like a
/// fixture's, its rebuilds carrying the same substeps. A failure is any
/// unreadable record, an unknown session kind, a record with no visits, a
/// missing or undecodable field, a visit out of order or missing (its
/// index), a count that is not the number of visits, an `end` that carries
/// an error, a decision that does not rebuild, a replay that leaves its
/// physical decision, another substep index or menu, and a FlatV9 refusal.
fn read_recorded_states_v1(dir: &std::path::Path) -> RecordedReportV1 {
    use serde_json::Value;
    let export_cases = std::env::var_os("MTG_KERNEL_FLAT_V9_B21_EXPORT_OUT").is_some();
    let mut report = RecordedReportV1 {
        records: 0,
        visits: 0,
        checked: 0,
        base_successes: 0,
        pregame: 0,
        coverage: B21CountsV1::default(),
        failures: Vec::new(),
        exports: Vec::new(),
    };
    let mut paths: Vec<_> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect(),
        Err(error) => {
            report.failures.push(format!("{dir:?}: {error}"));
            return report;
        }
    };
    paths.sort();
    if paths.is_empty() {
        report
            .failures
            .push(format!("no recorded decisions in {dir:?}"));
    }
    for path in paths {
        let record: Value = match std::fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
        {
            Ok(record) => record,
            Err(error) => {
                report
                    .failures
                    .push(format!("{path:?}: unreadable record: {error}"));
                continue;
            }
        };
        report.records += 1;
        let label = record["label"].as_str().unwrap_or("recorded").to_owned();
        // Every decision rebuilds through B21's own path (which also resumes
        // a pending entry checkpoint), from a template with its game's
        // session settings.
        let Some(template) = record["session"].as_str().and_then(recorded_template_v1) else {
            report.failures.push(format!(
                "{label}: unknown session kind {}",
                record["session"]
            ));
            continue;
        };
        let Some(visits) = record["visits"]
            .as_array()
            .filter(|visits| !visits.is_empty())
        else {
            report.failures.push(format!("{label}: no visits"));
            continue;
        };
        if record["visit_count"].as_u64() != u64::try_from(visits.len()).ok() {
            report.failures.push(format!(
                "{label}: {} visits for the recorded count {}",
                visits.len(),
                record["visit_count"]
            ));
        }
        if !record["end"]["error"].is_null() {
            report.failures.push(format!(
                "{label}: the recording ended with {}",
                record["end"]["error"]
            ));
        }
        // The answers recorded so far within the current physical decision:
        // every later substep must replay exactly these (final review,
        // finding 4).
        let mut chain: Option<(u64, Vec<u32>)> = None;
        for (position, visit) in visits.iter().enumerate() {
            report.visits += 1;
            let step = &visit["step"];
            let at = format!("{label} step {step}");
            if visit["index"].as_u64() != u64::try_from(position).ok() {
                report.failures.push(format!(
                    "{at}: visit {} where visit {position} belongs",
                    visit["index"]
                ));
                continue;
            }
            let state = match serde_json::from_value::<GameState>(visit["state"].clone()) {
                Ok(state) => state,
                Err(error) => {
                    report
                        .failures
                        .push(format!("{at}: undecodable state: {error}"));
                    continue;
                }
            };
            let Some(recorded_menu) = visit.get("menu_sha256").and_then(Value::as_str) else {
                report.failures.push(format!("{at}: no menu digest"));
                continue;
            };
            let substeps: Vec<u32> = match visit.get("substeps") {
                Some(Value::Array(items)) => {
                    match items
                        .iter()
                        .map(|item| item.as_u64().and_then(|index| u32::try_from(index).ok()))
                        .collect::<Option<Vec<_>>>()
                    {
                        Some(substeps) => substeps,
                        None => {
                            report.failures.push(format!("{at}: undecodable substeps"));
                            continue;
                        }
                    }
                }
                None | Some(Value::Null) => {
                    report.failures.push(format!("{at}: no substeps"));
                    continue;
                }
                Some(other) => {
                    report
                        .failures
                        .push(format!("{at}: undecodable substeps {other}"));
                    continue;
                }
            };
            // The substep the visit was recorded at is required and must be
            // the one the replay reaches (round-5 delta review, finding 2).
            let Some(recorded_substep) = visit.get("substep_index").and_then(Value::as_u64) else {
                report.failures.push(format!("{at}: no substep index"));
                continue;
            };
            // The answer the session applied here, recorded explicitly; only a
            // record's last visit may be unanswered (final review, finding 4).
            let answer = match visit.get("answer") {
                Some(Value::Null) if position + 1 == visits.len() => None,
                Some(value) => match value.as_u64().and_then(|index| u32::try_from(index).ok()) {
                    Some(answer) => Some(answer),
                    None => {
                        report
                            .failures
                            .push(format!("{at}: undecodable answer {value}"));
                        continue;
                    }
                },
                None => {
                    report.failures.push(format!("{at}: no answer"));
                    continue;
                }
            };
            let Some(physical) = visit.get("physical_decision_id").and_then(Value::as_u64) else {
                report
                    .failures
                    .push(format!("{at}: no physical decision id"));
                continue;
            };
            if chain.as_ref().is_none_or(|(id, _)| *id != physical) {
                chain = Some((physical, Vec::new()));
            }
            let (_, recorded) = chain.as_mut().unwrap();
            if substeps != *recorded {
                report.failures.push(format!(
                    "{at}: substeps {substeps:?} are not the answers recorded earlier in its                      physical decision ({recorded:?})"
                ));
                continue;
            }
            recorded.extend(answer);
            // A London pregame visit is counted, not rebuilt, once its recorded
            // fields are checked and its state is one (final review, earlier
            // finding 6): the flag alone admits nothing.
            let pregame = matches!(
                crate::rl_session::pauper_london_v1::london_pregame_view_v1(&state),
                Ok(Some(_))
            );
            if (visit["pregame"] == Value::Bool(true)) != pregame {
                report.failures.push(format!(
                    "{at}: pregame flag {} for a state that is {}a London pregame decision",
                    visit["pregame"],
                    if pregame { "" } else { "not " }
                ));
                continue;
            }
            if pregame {
                // Not rebuilt, so its recorded substep index is checked here,
                // before it is counted (round 7): the recorder writes the
                // number of answers given earlier within its physical
                // decision.
                if usize::try_from(recorded_substep).ok() != Some(substeps.len()) {
                    report.failures.push(format!(
                        "{at}: pregame substep index {recorded_substep} after {} answers",
                        substeps.len()
                    ));
                    continue;
                }
                report.pregame += 1;
                continue;
            }
            let identity: Vec<u32> = (0..u32::try_from(state.objects.len()).unwrap()).collect();
            let session = match rebuilt_at_v1(&template, state, &identity, &substeps) {
                Ok(session) => session,
                Err(error) => {
                    report.failures.push(format!("{at}: {error}"));
                    continue;
                }
            };
            let reached = decision_v1(&session).substep_index;
            if usize::try_from(reached).ok() != Some(substeps.len())
                || recorded_substep != u64::from(reached)
            {
                report.failures.push(format!(
                    "{at}: the replay reached substep {reached}, recorded {} after {} answers",
                    visit["substep_index"],
                    substeps.len()
                ));
                continue;
            }
            let Some(menu) = session.diagnostic_current_action_semantics() else {
                report
                    .failures
                    .push(format!("{at}: the rebuilt decision has no menu"));
                continue;
            };
            if menu_sha256_v1(&menu) != recorded_menu {
                report.failures.push(format!(
                    "{at}: the rebuilt menu ({}) is not the recorded one ({})",
                    menu_label_v1(&menu),
                    visit["menu"]
                ));
                continue;
            }
            let (tensor, pairs) = match encode_v1(&session) {
                Ok(encoded) => encoded,
                Err(outcome) => {
                    report
                        .failures
                        .push(format!("{at}: FlatV9 refuses it: {outcome:?}"));
                    continue;
                }
            };
            if predecessor_v1(&session) == OutcomeV1::Encodes {
                report.base_successes += 1;
                continue;
            }
            let stack_targets = s_visit_v1(&session, &menu);
            let digest = tensor_digest_v1(&tensor, &pairs);
            let case_label = format!("{label}/step-{step}");
            if export_cases {
                let Some(mut case) = case_export_v1(&session, case_label.clone()) else {
                    report
                        .failures
                        .push(format!("{at}: the checked decision does not export"));
                    continue;
                };
                case["admitted"] = Value::Bool(true);
                report.exports.push(case);
            }
            let export = export_cases.then_some((case_label.as_str(), &mut report.exports));
            match check_b21_v1(&session, Some(&digest), stack_targets, &substeps, export) {
                Ok(counts) => {
                    report.checked += 1;
                    report.coverage.stack_visits += counts.stack_visits;
                    report.coverage.stack_permutations += counts.stack_permutations;
                    report.coverage.hidden_cards += counts.hidden_cards;
                    report.coverage.definition_bound += counts.definition_bound;
                    report.coverage.bound_by_choice += counts.bound_by_choice;
                    report.coverage.hidden_substitutions += counts.hidden_substitutions;
                    report.coverage.reordered_menus += counts.reordered_menus;
                }
                Err(failure) => report.failures.push(format!("{at}: {failure}")),
            }
        }
    }
    report
}

/// The failure of `report` against an independent expected visit count, if
/// any (`MTG_KERNEL_FLAT_V9_B21_EXPECT_VISITS`).
fn expected_visits_failure_v1(
    report: &RecordedReportV1,
    expected: Option<usize>,
) -> Option<String> {
    expected
        .filter(|&expected| report.visits != expected)
        .map(|expected| {
            format!(
                "B21 read {} recorded visits, not the expected {expected}",
                report.visits
            )
        })
}

/// `MTG_KERNEL_FLAT_V9_B21_STATES_DIR`: B21 on the recorded decisions there
/// (`read_recorded_states_v1`). The test fails on any failure the reader
/// finds; on any other number of visits read than the independent count
/// `MTG_KERNEL_FLAT_V9_B21_EXPECT_VISITS`, which is required, so a record
/// left out entirely is detected too; and on fewer checked decisions than
/// `MTG_KERNEL_FLAT_V9_B21_MIN_CHECKED` (default 1). With
/// `MTG_KERNEL_FLAT_V9_B21_EXPORT_OUT` set, every checked decision and its
/// transformations are written there for the Python reference, whose parity
/// test reads that file standalone. It reports visit and transformation
/// counts, and checks that every applicable transformation was compared.
/// Nothing runs without the directory.
#[test]
fn flat_v9_b21_on_recorded_states() {
    let Some(dir) = std::env::var_os("MTG_KERNEL_FLAT_V9_B21_STATES_DIR") else {
        return;
    };
    let count = |name: &str| {
        std::env::var(name).ok().map(|text| {
            text.parse::<usize>()
                .unwrap_or_else(|_| panic!("{name} is a count"))
        })
    };
    let minimum = count("MTG_KERNEL_FLAT_V9_B21_MIN_CHECKED").unwrap_or(1);
    assert!(
        minimum > 0,
        "the minimum count of checked decisions is positive"
    );
    let expected = count("MTG_KERNEL_FLAT_V9_B21_EXPECT_VISITS").unwrap_or_else(|| {
        panic!(
            "MTG_KERNEL_FLAT_V9_B21_EXPECT_VISITS, the independent count of recorded visits, \
             is required with MTG_KERNEL_FLAT_V9_B21_STATES_DIR"
        )
    });
    let report = read_recorded_states_v1(std::path::Path::new(&dir));
    eprintln!(
        "B21 read {} recorded visits in {} records: {} checked, {} base successes, {} pregame",
        report.visits, report.records, report.checked, report.base_successes, report.pregame
    );
    eprintln!(
        "B21 checked {} stack permutations in {} visits and {} of {} hidden cards; \
         {} hidden definitions are fixed, {} of them by the engine's choice in progress",
        report.coverage.stack_permutations,
        report.coverage.stack_visits,
        report.coverage.hidden_substitutions,
        report.coverage.hidden_cards,
        report.coverage.definition_bound,
        report.coverage.bound_by_choice,
    );
    eprintln!(
        "B21 put the rows of {} renumbered menus back in order",
        report.coverage.reordered_menus
    );
    assert_eq!(report.failures, Vec::<String>::new());
    assert_eq!(expected_visits_failure_v1(&report, Some(expected)), None);
    assert_eq!(
        report.checked + report.base_successes + report.pregame,
        report.visits
    );
    assert_eq!(
        report.coverage.stack_permutations,
        report.coverage.stack_visits * RENUMBERING_SEEDS_V1.len()
    );
    assert_eq!(
        report.coverage.hidden_substitutions + report.coverage.definition_bound,
        report.coverage.hidden_cards
    );
    assert!(
        report.checked >= minimum,
        "B21 checked {} recorded admitted decisions, fewer than the minimum {minimum}",
        report.checked
    );
    if let Ok(path) = std::env::var("MTG_KERNEL_FLAT_V9_B21_EXPORT_OUT") {
        std::fs::write(
            path,
            serde_json::to_vec(&serde_json::json!({
                "schema": "flat-policy-v9-b21-recorded-cases-1",
                "feature_contract_digest": crate::native_flat_tensorizer_v9::FEATURE_CONTRACT_DIGEST_V9,
                "encoded": report.exports,
                "refused": [],
                "frozen_reference": [],
            }))
            .unwrap(),
        )
        .unwrap();
    }
}

/// A record in the B3 corpus form of `visits`, played under `kind`.
fn recorded_record_v1(label: &str, kind: &str, visits: &[serde_json::Value]) -> serde_json::Value {
    serde_json::json!({
        "label": label,
        "session": kind,
        "visits": visits,
        "visit_count": visits.len(),
        "end": {"status": "fixture", "refusal": null, "error": null},
    })
}

/// The corpus form of `session`'s live decision as the `index`th visit,
/// reached after `substeps` within its physical decision and answered with
/// `answer` (`None` for a record's unanswered last visit).
fn recorded_visit_v1(
    session: &FastActorSessionV1,
    index: usize,
    substeps: &[u32],
    answer: Option<u32>,
) -> serde_json::Value {
    let d = decision_v1(session);
    let menu = session.diagnostic_current_action_semantics().unwrap();
    serde_json::json!({
        "index": index,
        "step": d.step,
        "physical_decision_id": d.physical_decision_id,
        "substep_index": d.substep_index,
        "substep_count": d.substep_count,
        "menu": menu_label_v1(&menu),
        "menu_sha256": menu_sha256_v1(&menu),
        "substeps": substeps,
        "state": session.game_state(),
        "answer": answer,
    })
}

/// Round-4 delta review, finding 1: a partially selected trigger order
/// survives B21's rebuilds and the recorded-state reader. On the staged
/// order of eighteen triggers above an S stack (a limited40 session), after
/// one and after two selected triggers, B21 holds with every rebuild (the
/// unchanged one, each renumbering, each substitution) replaying the
/// selected prefix, while without the prefix the unchanged rebuild is
/// another decision. A record of those decisions reads back with its exact
/// menus under its own session kind; under the engine-windows template the
/// order never opens, so every visit fails.
#[test]
fn flat_v9_b21_restores_a_partial_trigger_order() {
    let root = std::env::temp_dir().join(format!(
        "mtg-kernel-flat-v9-b21-order-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    for actor in SEATS {
        let mut session = staged_hidden_sources_above_a_stack_target_v1(actor);
        let mut substeps = Vec::new();
        // Every substep is a visit with the answer it was given, the first
        // included, so the reader checks each replayed prefix against the
        // recorded answers (final review, finding 4).
        let mut visits = vec![recorded_visit_v1(&session, 0, &substeps, Some(0))];
        for round in 0..2 {
            let d = decision_v1(&session);
            session.step(d.episode_id, d.step, 0).unwrap();
            substeps.push(0);
            let now = decision_v1(&session);
            assert_eq!(now.physical_decision_id, d.physical_decision_id);
            assert_eq!(usize::try_from(now.substep_index).unwrap(), substeps.len());
            assert_ne!(predecessor_v1(&session), OutcomeV1::Encodes);
            let (tensor, pairs) = encode_v1(&session).unwrap();
            let digest = tensor_digest_v1(&tensor, &pairs);
            assert_eq!(
                invariance_breaks_v1(&session, Some(&digest), true, &substeps),
                None
            );
            assert!(invariance_breaks_v1(&session, Some(&digest), true, &[]).is_some());
            let answer = (round == 0).then_some(0);
            visits.push(recorded_visit_v1(&session, visits.len(), &substeps, answer));
        }
        for (dir, kind) in [
            ("limited40", "cube-limited40-fixture"),
            ("engine-windows", "cube-engine-windows-fixture"),
        ] {
            let dir = root.join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let label = label_v1("partial-order", actor);
            std::fs::write(
                dir.join(format!("{label}.json")),
                serde_json::to_vec(&recorded_record_v1(&label, kind, &visits)).unwrap(),
            )
            .unwrap();
        }
    }
    let report = read_recorded_states_v1(&root.join("limited40"));
    assert_eq!(report.failures, Vec::<String>::new());
    assert_eq!(report.visits, 6);
    assert!(report.checked >= 4, "checked {}", report.checked);
    assert_eq!(report.checked + report.base_successes, 6);
    let report = read_recorded_states_v1(&root.join("engine-windows"));
    assert_eq!(report.failures.len(), 6, "{:?}", report.failures);
    assert_eq!(report.checked, 0);
    let _ = std::fs::remove_dir_all(&root);
}

/// Round-5 delta review, finding 1: a rebuild restores a live combat scan's
/// cursor and selected candidates itself, so B21 replays only the answers
/// past them. `actor` declares its two Myr Enforcers' attack one candidate
/// at a time; once the first is included, the second's inclusion (substep 1
/// of the declaration) rebuilds at that substep with exactly its menu,
/// unchanged and under every renumbering, and B21 holds there. The whole
/// prefix replayed over the import would answer the second candidate and
/// complete the declaration. A record of the decision reads back with its
/// exact menu from a fresh session, which restores no scan and replays the
/// prefix.
#[test]
fn flat_v9_b21_restores_a_partial_combat_scan() {
    let root = std::env::temp_dir().join(format!(
        "mtg-kernel-flat-v9-b21-combat-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let is_inclusion =
        |row: &ActionSemanticV1| matches!(row, ActionSemanticV1::ChooseAttackerInclusion { .. });
    for actor in SEATS {
        let mut state = ready_v1(actor);
        for _ in 0..2 {
            put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        }
        let mut session = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state);
        for _ in 0..64 {
            let menu = session.diagnostic_current_action_semantics().unwrap();
            if menu.iter().any(is_inclusion) {
                break;
            }
            let index = menu.iter().position(is_pass_v1).unwrap_or(0);
            let d = decision_v1(&session);
            session
                .step(d.episode_id, d.step, u32::try_from(index).unwrap())
                .unwrap();
        }
        let d = decision_v1(&session);
        assert_eq!((d.substep_index, d.substep_count), (0, 2));
        let menu = session.diagnostic_current_action_semantics().unwrap();
        let include = menu
            .iter()
            .position(|row| {
                matches!(
                    row,
                    ActionSemanticV1::ChooseAttackerInclusion { include: true, .. }
                )
            })
            .unwrap();
        let substeps = vec![u32::try_from(include).unwrap()];
        // The first substep is a visit too, with its answer (final review,
        // finding 4).
        let first = recorded_visit_v1(&session, 0, &[], Some(substeps[0]));
        session.step(d.episode_id, d.step, substeps[0]).unwrap();
        let now = decision_v1(&session);
        assert_eq!(now.physical_decision_id, d.physical_decision_id);
        assert_eq!((now.substep_index, now.substep_count), (1, 2));
        let live_menu = session.diagnostic_current_action_semantics().unwrap();
        assert!(live_menu.iter().all(is_inclusion), "{live_menu:?}");
        // The import alone presents the scan at its own substep.
        let (identity, _) = renumbering_v1(session.game_state(), 0);
        let mut imported = imported_session_v1(&session, session.game_state().clone(), &identity);
        assert_eq!(decision_v1(&imported).substep_index, 1);
        let rebuilt =
            rebuilt_at_v1(&session, session.game_state().clone(), &identity, &substeps).unwrap();
        assert_eq!(decision_v1(&rebuilt).substep_index, 1);
        assert_eq!(
            rebuilt.diagnostic_current_action_semantics().unwrap(),
            live_menu
        );
        for seed in RENUMBERING_SEEDS_V1 {
            let (objects, stack_items) = renumbering_v1(session.game_state(), seed);
            let state = relabeled_state_v1(session.game_state(), &objects, &stack_items);
            let renumbered = rebuilt_at_v1(&session, state, &objects, &substeps).unwrap();
            let at = decision_v1(&renumbered);
            assert_eq!(
                at.physical_decision_id, now.physical_decision_id,
                "seed {seed}"
            );
            assert_eq!((at.substep_index, at.substep_count), (1, 2), "seed {seed}");
        }
        // The whole prefix replayed over the import answers the second
        // candidate, which completes the declaration.
        assert!(replay_substeps_v1(&mut imported, &substeps).is_err());
        let (tensor, pairs) = encode_v1(&session).unwrap();
        let digest = tensor_digest_v1(&tensor, &pairs);
        assert_eq!(
            invariance_breaks_v1(&session, Some(&digest), false, &substeps),
            None
        );
        let label = label_v1("partial-combat", actor);
        std::fs::write(
            root.join(format!("{label}.json")),
            serde_json::to_vec(&recorded_record_v1(
                &label,
                "cube-engine-windows-fixture",
                &[first, recorded_visit_v1(&session, 1, &substeps, None)],
            ))
            .unwrap(),
        )
        .unwrap();
    }
    let report = read_recorded_states_v1(&root);
    assert_eq!(report.failures, Vec::<String>::new());
    assert_eq!(report.visits, 4);
    assert_eq!(report.checked + report.base_successes, 4);
    let _ = std::fs::remove_dir_all(&root);
}

/// Three priority decisions of one game, each passed, as recorded visits:
/// the first two answered, the last unanswered.
fn priority_visits_v1() -> Vec<serde_json::Value> {
    let mut session =
        FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(ready_v1(PlayerId::P0));
    let mut visits = Vec::new();
    for round in 0..3 {
        let menu = session.diagnostic_current_action_semantics().unwrap();
        let pass = menu.iter().position(is_pass_v1).unwrap();
        let answer = (round < 2).then(|| u32::try_from(pass).unwrap());
        visits.push(recorded_visit_v1(&session, visits.len(), &[], answer));
        let d = decision_v1(&session);
        session
            .step(d.episode_id, d.step, u32::try_from(pass).unwrap())
            .unwrap();
    }
    visits
}

/// Final review, the earlier finding 6: the reader trusts a visit's
/// `pregame` flag only once the visit's recorded fields check and its state
/// is a London pregame decision. An in-game priority decision flagged
/// pregame fails, and so does a flagged visit without its substep index.
#[test]
fn flat_v9_b21_reader_checks_the_pregame_flag() {
    let root = std::env::temp_dir().join(format!(
        "mtg-kernel-flat-v9-b21-pregame-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let mut flagged = recorded_record_v1(
        "pregame",
        "cube-engine-windows-fixture",
        &priority_visits_v1(),
    );
    flagged["visits"][1]["pregame"] = true.into();
    let mut unindexed = flagged.clone();
    unindexed["visits"][1]
        .as_object_mut()
        .unwrap()
        .remove("substep_index");
    for (name, record, wanted) in [
        ("flagged", &flagged, "pregame flag"),
        ("unindexed", &unindexed, "no substep index"),
    ] {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("record.json"), serde_json::to_vec(record).unwrap()).unwrap();
        let report = read_recorded_states_v1(&dir);
        assert_eq!(report.pregame, 0, "{name}");
        assert!(
            report
                .failures
                .iter()
                .any(|failure| failure.contains(wanted)),
            "{name}: {:?}",
            report.failures
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Round 7 (both reviews): a genuine London pregame visit, the first
/// decision of the T13 panel's session, reads back as pregame with no
/// failure, and the same visit with another substep index fails before it
/// is counted.
#[test]
fn flat_v9_b21_reader_counts_a_london_pregame_visit() {
    let root = std::env::temp_dir().join(format!(
        "mtg-kernel-flat-v9-b21-london-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let kind = crate::flat_policy_v6::recorder_v1::SESSION_T13_V1;
    let session = recorded_template_v1(kind).unwrap();
    assert!(matches!(
        crate::rl_session::pauper_london_v1::london_pregame_view_v1(session.game_state()),
        Ok(Some(_))
    ));
    let mut genuine = recorded_visit_v1(&session, 0, &[], None);
    genuine["pregame"] = true.into();
    let mut moved = genuine.clone();
    moved["substep_index"] = (genuine["substep_index"].as_u64().unwrap() + 1).into();
    for (name, visit, pregame, wanted) in [
        ("genuine", &genuine, 1, None),
        ("moved", &moved, 0, Some("pregame substep index")),
    ] {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let record = recorded_record_v1("london", kind, std::slice::from_ref(visit));
        std::fs::write(
            dir.join("record.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let report = read_recorded_states_v1(&dir);
        assert_eq!(
            (report.visits, report.pregame),
            (1, pregame),
            "{name}: {:?}",
            report.failures
        );
        match wanted {
            None => assert_eq!(report.failures, Vec::<String>::new(), "{name}"),
            Some(wanted) => assert!(
                report
                    .failures
                    .iter()
                    .any(|failure| failure.contains(wanted)),
                "{name}: {:?}",
                report.failures
            ),
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Round-4 delta review, finding 2: the reader checks a record's visits
/// exactly. Three priority decisions of one game read back as three visits,
/// and an independent expected count other than three fails; the same
/// record with its second visit dropped (its indices skip and its count is
/// not its length), with no visits, or cut short fails. So does a visit
/// without its substep index or with another one (round-5 delta review,
/// finding 2), and a record whose recording ended with an error.
#[test]
fn flat_v9_b21_recorded_counts_are_exact() {
    let root = std::env::temp_dir().join(format!(
        "mtg-kernel-flat-v9-b21-counts-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let visits = priority_visits_v1();
    let kind = "cube-engine-windows-fixture";
    let write = |name: &str, record: &serde_json::Value| {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("record.json"), serde_json::to_vec(record).unwrap()).unwrap();
        dir
    };
    let whole = recorded_record_v1("counts", kind, &visits);
    let report = read_recorded_states_v1(&write("whole", &whole));
    assert_eq!(report.failures, Vec::<String>::new());
    assert_eq!(report.visits, 3);
    assert_eq!(expected_visits_failure_v1(&report, Some(3)), None);
    assert!(expected_visits_failure_v1(&report, Some(4)).is_some());
    let mut dropped = whole.clone();
    dropped["visits"].as_array_mut().unwrap().remove(1);
    let report = read_recorded_states_v1(&write("dropped", &dropped));
    for wanted in ["where visit 1 belongs", "for the recorded count"] {
        assert!(
            report
                .failures
                .iter()
                .any(|failure| failure.contains(wanted)),
            "{wanted}: {:?}",
            report.failures
        );
    }
    let report = read_recorded_states_v1(&write("empty", &recorded_record_v1("counts", kind, &[])));
    assert!(
        report
            .failures
            .iter()
            .any(|failure| failure.contains("no visits")),
        "{:?}",
        report.failures
    );
    let bytes = serde_json::to_vec(&whole).unwrap();
    let cut = root.join("cut");
    std::fs::create_dir_all(&cut).unwrap();
    std::fs::write(cut.join("record.json"), &bytes[..bytes.len() / 2]).unwrap();
    let report = read_recorded_states_v1(&cut);
    assert!(
        report
            .failures
            .iter()
            .any(|failure| failure.contains("unreadable record")),
        "{:?}",
        report.failures
    );
    // Round-5 delta review, finding 2: a visit's substep index is required
    // and must be the one its replay reaches.
    let mut unindexed = whole.clone();
    unindexed["visits"][1]
        .as_object_mut()
        .unwrap()
        .remove("substep_index");
    let report = read_recorded_states_v1(&write("unindexed", &unindexed));
    assert!(
        report
            .failures
            .iter()
            .any(|failure| failure.contains("no substep index")),
        "{:?}",
        report.failures
    );
    let mut misindexed = whole.clone();
    misindexed["visits"][1]["substep_index"] = 1.into();
    let report = read_recorded_states_v1(&write("misindexed", &misindexed));
    assert!(
        report
            .failures
            .iter()
            .any(|failure| failure.contains("the replay reached substep 0, recorded 1")),
        "{:?}",
        report.failures
    );
    // A recording that ended with an error is not a complete record.
    let mut ended = whole.clone();
    ended["end"]["error"] = "the recorder stopped".into();
    let report = read_recorded_states_v1(&write("ended", &ended));
    assert!(
        report
            .failures
            .iter()
            .any(|failure| failure.contains("the recording ended with")),
        "{:?}",
        report.failures
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Checks B21 at every decision `runs` visited that only FlatV9 admits, and
/// B3 and B5 against the base matrix at every visited decision (with no
/// listed base refusals; `assert_admitted_v1` lists them).
fn assert_renumbering_invariant_v1(runs: &[RunV1]) {
    assert_base_matrix_v1(runs, None);
    for run in runs {
        if let Some((step, failure)) = run.invariance.first() {
            panic!(
                "{}: B21 fails at the admitted decision at step {step}: {failure}\n{}",
                run.label,
                run.text()
            );
        }
    }
}

// ---- Phase 2: family I (design v8 B28) ----------------------------------------

/// B28: Echo of Eons, a draw for both players. Each player shuffles hand and
/// graveyard into library and draws seven. Every card the actor shuffles is a
/// Metamorphosis Fanatic, so the actor's first draw this turn is a Fanatic
/// and its miracle reveal is issued while Echo is suspended; the opponent
/// draws Forests. The reveal is made, then the miracle trigger casts the
/// Fanatic or declines.
fn echo_miracle_v1(actor: PlayerId, cast: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_state_for(actor);
    let fanatics: Vec<_> = (0..8)
        .map(|_| put(&mut state, actor, "Metamorphosis Fanatic", Zone::Library))
        .collect();
    for _ in 0..8 {
        put(&mut state, opponent, "Forest", Zone::Library);
    }
    crate::flat_v9_history_v1::enable_v1(&mut state);
    let echo = put(&mut state, actor, "Echo of Eons", Zone::Hand);
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 2), (ManaColor::B, 1), (ManaColor::C, 5)],
    );
    assert_eq!(state.players[actor.index()].draws_this_turn, 0);
    let name = if cast {
        "echo-miracle-cast"
    } else {
        "echo-miracle-decline"
    };
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    run.take("cast Echo of Eons", cast_v1(echo));
    let is_reveal = |menu: &[ActionSemanticV1]| {
        effect_source_v1(menu).is_some_and(|source| {
            fanatics.contains(&source)
                && menu.len() == 2
                && menu
                    .iter()
                    .all(|row| matches!(row, ActionSemanticV1::ChooseEffectOption { .. }))
        })
    };
    run.pass_until("the miracle reveal", is_reveal);
    let fanatic = effect_source_v1(&run.menu()).unwrap();
    run.answer(1);
    run.settle(|_, menu| options_of_v1(menu, fanatic, 2).then(|| usize::from(!cast)));
    run
}

#[test]
fn flat_v9_coverage_i_miracle_reveal_under_echo_of_eons_admits() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| [echo_miracle_v1(actor, true), echo_miracle_v1(actor, false)])
        .collect();
    assert_admitted_v1(
        &runs,
        &[(
            "actor",
            "choose_effect_option x2",
            action_v1(A::InvalidActionReference),
        )],
    );
}

/// Brainstorm draws Metamorphosis Fanatic, the reveal is made, and the
/// Miracle trigger's own choice casts it (option 0) or declines (option 1).
fn brainstorm_miracle_answer_v1(actor: PlayerId, cast: bool) -> RunV1 {
    let mut state = ready_v1(actor);
    let fanatic = put(&mut state, actor, "Metamorphosis Fanatic", Zone::Library);
    let library = &mut state.players[actor.index()].library;
    library.retain(|&card| card != fanatic);
    library.insert(0, fanatic);
    let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
    add_mana_v1(
        &mut state,
        actor,
        &[(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 1)],
    );
    let name = if cast {
        "brainstorm-miracle-cast"
    } else {
        "brainstorm-miracle-decline"
    };
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    run.take("cast Brainstorm", cast_v1(brainstorm));
    run.pass_until("the miracle reveal", |menu| options_of_v1(menu, fanatic, 2));
    run.answer(1);
    run.settle(|state, menu| {
        if options_of_v1(menu, fanatic, 2) {
            Some(usize::from(!cast))
        } else {
            put_back_forests_v1(state, menu)
        }
    });
    let zone = run.state().objects.get(fanatic).zone;
    assert_eq!(zone == Zone::Hand, !cast, "{}", run.text());
    run
}

/// Brainstorm draws `top` as its owner's first draw of the turn; a miracle
/// reveal stays hidden (option 0). The actor then passes, and the opponent
/// decides.
fn brainstorm_draw_hidden_v1(actor: PlayerId, top: &str) -> RunV1 {
    let mut state = ready_v1(actor);
    let card = put(&mut state, actor, top, Zone::Library);
    let library = &mut state.players[actor.index()].library;
    library.retain(|&other| other != card);
    library.insert(0, card);
    let brainstorm = put(&mut state, actor, "Brainstorm", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    let mut run = RunV1::new(
        label_v1(&format!("brainstorm-hidden-{top}"), actor),
        actor,
        state,
    );
    run.take("cast Brainstorm", cast_v1(brainstorm));
    run.settle(|state, menu| {
        if options_of_v1(menu, card, 2) {
            Some(0)
        } else {
            put_back_forests_v1(state, menu)
        }
    });
    run.take("pass", is_pass_v1);
    run.visit();
    run
}

/// Flash puts Phantasmal Image while each battlefield holds a creature: the
/// copy menu offers both, P0's first; the Image copies the opponent's.
fn flash_image_both_battlefields_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    put(
        &mut state,
        actor,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    put(
        &mut state,
        actor.opponent(),
        "Kappa Cannoneer",
        Zone::Battlefield,
    );
    let flash = put(&mut state, actor, "Flash", Zone::Hand);
    let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 2)]);
    let mut run = RunV1::new(label_v1("flash-image-both", actor), actor, state);
    run.take("cast Flash", cast_v1(flash));
    run.pass_until("Flash's creature choice", |menu| {
        menu.iter().any(object_target_v1(image))
    });
    run.take("put Phantasmal Image", object_target_v1(image));
    run.finish_if_offered();
    run.expect("the copy menu", |menu| options_of_v1(menu, image, 3));
    let kappa_option = if actor == PlayerId::P0 { 2 } else { 1 };
    run.answer(kappa_option);
    assert_eq!(
        engine::effective_name(run.state(), image),
        "Kappa Cannoneer",
        "{}",
        run.text()
    );
    run.expect("Flash's pay-or-sacrifice menu", |menu| {
        options_of_v1(menu, flash, 2)
    });
    run.answer(1);
    run.settle(|_, _| None);
    run
}

/// Flash puts Superior Spider-Man while each graveyard holds a creature
/// card: the copy menu offers both, P0's first; it copies the opponent's.
fn flash_spider_man_both_graveyards_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    put(
        &mut state,
        actor,
        "Ragavan, Nimble Pilferer",
        Zone::Graveyard,
    );
    put(
        &mut state,
        actor.opponent(),
        "Kappa Cannoneer",
        Zone::Graveyard,
    );
    let flash = put(&mut state, actor, "Flash", Zone::Hand);
    let spider = put(&mut state, actor, "Superior Spider-Man", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 2)]);
    let mut run = RunV1::new(label_v1("flash-spider-man-both", actor), actor, state);
    run.take("cast Flash", cast_v1(flash));
    run.pass_until("Flash's creature choice", |menu| {
        menu.iter().any(object_target_v1(spider))
    });
    run.take("put Superior Spider-Man", object_target_v1(spider));
    run.finish_if_offered();
    run.expect("the copy menu", |menu| options_of_v1(menu, spider, 3));
    run.answer(if actor == PlayerId::P0 { 2 } else { 1 });
    run.expect("Flash's pay-or-sacrifice menu", |menu| {
        options_of_v1(menu, flash, 2)
    });
    run.answer(1);
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_coverage_i_miracle_trigger_casts_and_declines() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                brainstorm_miracle_answer_v1(actor, true),
                brainstorm_miracle_answer_v1(actor, false),
            ]
        })
        .collect();
    assert_admitted_v1(
        &runs,
        &[(
            "actor",
            "choose_effect_option x2",
            action_v1(A::InvalidActionReference),
        )],
    );
}

/// B28 keep hidden: after a hidden reveal the waiting player's tensors equal
/// those of the same game with a non-Miracle card drawn instead.
#[test]
fn flat_v9_coverage_i_hidden_reveal_is_invisible_to_the_waiting_player() {
    for actor in SEATS {
        let miracle = brainstorm_draw_hidden_v1(actor, "Metamorphosis Fanatic");
        let plain = brainstorm_draw_hidden_v1(actor, "Lightning Bolt");
        assert_eq!(miracle.refusals(), Vec::new(), "{}", miracle.text());
        assert_eq!(plain.refusals(), Vec::new(), "{}", plain.text());
        let waiting = |run: &RunV1| {
            let last = run.visits.last().unwrap();
            assert_eq!(last.seat, "opponent", "{}", run.text());
            last.digest.clone()
        };
        assert_eq!(
            waiting(&miracle),
            waiting(&plain),
            "{}\n{}",
            miracle.text(),
            plain.text()
        );
    }
}

#[test]
fn flat_v9_coverage_i_copy_offers_from_both_battlefields_and_graveyards() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                flash_image_both_battlefields_v1(actor),
                flash_spider_man_both_graveyards_v1(actor),
            ]
        })
        .collect();
    assert_admitted_v1(
        &runs,
        &[(
            "actor",
            "choose_effect_option x3",
            action_v1(A::InvalidActionReference),
        )],
    );
}

/// B28 negatives: at Painter's interposed color menu, a menu whose issuer is
/// not current (an inconsistent option count) and relabeled rows refuse.
#[test]
fn flat_v9_coverage_i_inconsistent_interposed_menus_refuse() {
    use crate::engine::Decision as D;
    use crate::policy_surface_v5::PolicyDecisionV5;
    use crate::surface::SurfaceDecision;
    for actor in SEATS {
        let mut state = ready_v1(actor);
        let flash = put(&mut state, actor, "Flash", Zone::Hand);
        let painter = put(&mut state, actor, "Painter's Servant", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 2)]);
        let mut run = RunV1::new(label_v1("inconsistent-interposed", actor), actor, state);
        run.take("cast Flash", cast_v1(flash));
        run.pass_until("Flash's creature choice", |menu| {
            menu.iter().any(object_target_v1(painter))
        });
        run.take("put Painter's Servant", object_target_v1(painter));
        run.finish_if_offered();
        assert_eq!(
            run.expect("Painter's color menu", |menu| options_of_v1(
                menu, painter, 5
            )),
            OutcomeV1::Encodes
        );
        // Not the current issuer: the chain issues five options, not four.
        let mut stale = run.session.clone();
        stale.alter_current_v9(|origin, candidates| {
            if let PolicyDecisionV5::Surface(SurfaceDecision::Decision(D::ChooseEffectOption {
                option_count,
                ..
            })) = origin
            {
                *option_count = 4;
            }
            candidates.truncate(4);
            for candidate in candidates.iter_mut() {
                if let ActionSemanticV1::ChooseEffectOption { option_count, .. } =
                    &mut candidate.semantic
                {
                    *option_count = 4;
                }
            }
        });
        assert_ne!(encode_v1(&stale).err(), None, "a stale issuer menu refuses");
        // Relabeled rows: the color rendering the suspended choice keys on.
        let mut relabeled = run.session.clone();
        relabeled.alter_current_v9(|_, candidates| {
            for candidate in candidates.iter_mut() {
                if let ActionSemanticV1::ChooseEffectOption { actor, source, .. } =
                    candidate.semantic.clone()
                {
                    candidate.semantic = ActionSemanticV1::ChooseEffectColor {
                        actor,
                        source,
                        color: crate::mana::ManaColor::W,
                    };
                }
            }
        });
        assert_ne!(encode_v1(&relabeled).err(), None, "relabeled rows refuse");
    }
}

// ---- Phase 2: family L (design v8 B10-B13, B21) --------------------------------

/// Answers the live copy menu with `donor`: as an effect target under a
/// resolving effect, or by its numbered option (option 0 declines, option
/// `i` copies candidate `i - 1`, `eternal_cube_c8b_v1::entry_copy_choice_v1`).
fn copy_donor_v1(run: &mut RunV1, donor: ObjectId) {
    let menu = run.menu();
    if let Some(index) = menu.iter().position(object_target_v1(donor)) {
        run.answer(index);
        run.finish_if_offered();
        return;
    }
    let (_, candidates) = crate::eternal_cube_c8b_v1::entry_copy_choice_v1(run.state())
        .unwrap_or_else(|| panic!("{}: no copy menu\n{}", run.label, run.text()));
    let index = candidates
        .iter()
        .position(|&candidate| candidate == donor)
        .unwrap_or_else(|| panic!("{}: {donor:?} is not offered\n{}", run.label, run.text()));
    run.answer(index + 1);
}

/// `copies` Phantasmal Images enter together beside `actor`'s Ragavan and
/// each copies it. Returns the run at the legend rule, and Ragavan.
fn ragavan_copies_v1(actor: PlayerId, copies: usize, name: &str) -> (RunV1, ObjectId) {
    let mut state = ready_v1(actor);
    let ragavan = put(
        &mut state,
        actor,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    let images: Vec<_> = (0..copies)
        .map(|_| put(&mut state, actor, "Phantasmal Image", Zone::Hand))
        .collect();
    propose_and_commit_batch(
        &mut state,
        images
            .iter()
            .map(|&image| ProposedEvent::zone_change(image, Zone::Battlefield))
            .collect(),
    );
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    for _ in 0..copies {
        copy_donor_v1(&mut run, ragavan);
    }
    (run, ragavan)
}

/// B11: a seven-member group fits, and its identical copies' rows differ.
fn seven_legends_v1(actor: PlayerId) -> RunV1 {
    let (mut run, ragavan) = ragavan_copies_v1(actor, 6, "seven-legends");
    run.expect("the legend rule", |menu| legend_menu_v1(menu, 7));
    let (tensor, _) = encode_v1(&run.session).unwrap();
    let width = tensor.action_features.len() / 7;
    let rows: Vec<&[f32]> = tensor.action_features.chunks(width).collect();
    for (index, row) in rows.iter().enumerate() {
        for other in &rows[..index] {
            assert_ne!(
                row, other,
                "{}: identical copies must keep distinct rows",
                run.label
            );
        }
    }
    run.take("keep Ragavan", keep_v1(ragavan));
    run.settle(|_, _| None);
    run
}

/// B12: two groups for one controller (a prefix): Images copy Ragavan and
/// Laelia, and the actor keeps each original in turn.
fn two_groups_one_controller_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let originals = [
        put(
            &mut state,
            actor,
            "Ragavan, Nimble Pilferer",
            Zone::Battlefield,
        ),
        put(
            &mut state,
            actor,
            "Laelia, the Blade Reforged",
            Zone::Battlefield,
        ),
    ];
    let images = [0, 1].map(|_| put(&mut state, actor, "Phantasmal Image", Zone::Hand));
    propose_and_commit_batch(
        &mut state,
        images
            .iter()
            .map(|&image| ProposedEvent::zone_change(image, Zone::Battlefield))
            .collect(),
    );
    let mut run = RunV1::new(label_v1("two-groups-one-controller", actor), actor, state);
    for donor in originals {
        copy_donor_v1(&mut run, donor);
    }
    run.settle(|_, menu| {
        menu.iter().position(|row| {
            matches!(row, ActionSemanticV1::ChooseLegendPermanent { keep, .. }
                if originals.iter().any(|original| original.0 == keep.arena_id))
        })
    });
    for original in originals {
        assert_eq!(
            run.state().objects.get(original).zone,
            Zone::Battlefield,
            "{}",
            run.text()
        );
    }
    run
}

/// B13: a legend choice while a trigger waits: Mulldrifter enters with the
/// Image, and its draw trigger waits for the legend checkpoint.
fn legend_with_waiting_trigger_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let ragavan = put(
        &mut state,
        actor,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
    let drifter = put(&mut state, actor, "Mulldrifter", Zone::Hand);
    propose_and_commit_batch(
        &mut state,
        [image, drifter]
            .into_iter()
            .map(|card| ProposedEvent::zone_change(card, Zone::Battlefield))
            .collect(),
    );
    let mut run = RunV1::new(label_v1("legend-waiting-trigger", actor), actor, state);
    copy_donor_v1(&mut run, ragavan);
    run.expect("the legend rule", |menu| legend_menu_v1(menu, 2));
    assert!(
        run.state()
            .pending_legend_rule_v1
            .as_ref()
            .is_some_and(|pending| !pending.waiting_triggers().is_empty()),
        "{}: Mulldrifter's trigger waits at the checkpoint\n{}",
        run.label,
        run.text()
    );
    run.take("keep Ragavan", keep_v1(ragavan));
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_coverage_l_seven_members_two_groups_and_waiting_triggers() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                seven_legends_v1(actor),
                two_groups_one_controller_v1(actor),
                legend_with_waiting_trigger_v1(actor),
            ]
        })
        .collect();
    for run in &runs {
        eprintln!("{}", run.text());
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
        assert!(
            run.predecessor_refusals()
                .iter()
                .all(
                    |(_, menu, outcome)| menu.starts_with("choose_legend_permanent")
                        && *outcome == action_v1(A::UnsupportedActionSemantic)
                ),
            "{}",
            run.text()
        );
        assert!(!run.predecessor_refusals().is_empty(), "{}", run.text());
    }
    assert_renumbering_invariant_v1(&runs);
}

/// B10: a stale menu (a member missing), a reordered menu and a menu for a
/// foreign group (another controller's) refuse.
#[test]
fn flat_v9_coverage_l_inconsistent_legend_menus_refuse() {
    use crate::engine::Decision as D;
    use crate::policy_surface_v5::PolicyDecisionV5;
    use crate::surface::SurfaceDecision;
    for actor in SEATS {
        let (mut run, _) = ragavan_copies_v1(actor, 2, "inconsistent-legend");
        assert_eq!(
            run.expect("the legend rule", |menu| legend_menu_v1(menu, 3)),
            OutcomeV1::Encodes
        );
        let mut reordered = run.session.clone();
        reordered.alter_current_v9(|_, candidates| candidates.swap(0, 2));
        assert_ne!(
            encode_v1(&reordered).err(),
            None,
            "a reordered menu refuses"
        );
        let mut stale = run.session.clone();
        stale.alter_current_v9(|origin, candidates| {
            if let PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                D::ChooseLegendPermanent {
                    candidates: members,
                    ..
                },
            )) = origin
            {
                members.pop();
            }
            candidates.pop();
            for candidate in candidates.iter_mut() {
                if let ActionSemanticV1::ChooseLegendPermanent {
                    candidates: offered,
                    ..
                } = &mut candidate.semantic
                {
                    offered.pop();
                }
            }
        });
        assert_ne!(encode_v1(&stale).err(), None, "a stale menu refuses");
        let mut foreign = run.session.clone();
        foreign.alter_current_v9(|origin, _| {
            if let PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                D::ChooseLegendPermanent { player, .. },
            )) = origin
            {
                *player = player.opponent();
            }
        });
        assert_ne!(
            encode_v1(&foreign).err(),
            None,
            "a foreign group's menu refuses"
        );
    }
}

/// The V9 action cores of `session`'s live decision, as the V9 encode
/// builds them.
fn v9_action_cores_v1(session: &FastActorSessionV1) -> Vec<crate::rl_session::FlatActionCoreV1> {
    let _scope = crate::flat_policy_v6::v9_scope_v1();
    let _relaxed = crate::flat_policy_v6::relaxed_scope_v1();
    let d = decision_v1(session);
    let count = usize::try_from(d.legal_action_count).unwrap();
    let mut actions = vec![crate::rl_session::FlatActionCoreV1::default(); count];
    let mut refs = vec![crate::rl_session::FlatActionRefV2::default(); count * 8];
    let mut objects = vec![crate::rl_session::FlatActionObjectV2::default(); count * 8];
    session
        .encode_current_flat_action_slice_v4(
            d,
            &mut crate::rl_session::FlatActionDecisionSliceBuffersV2 {
                actions: &mut actions,
                refs: &mut refs,
                objects: &mut objects,
            },
        )
        .unwrap();
    actions
}

/// B11: each legend row's `option_index` (the canonical `keep_ordinal`) is
/// its keep's rank in its controller's battlefield list.
fn assert_legend_ordinals_v1(session: &FastActorSessionV1) {
    let state = session.game_state();
    let menu = session.diagnostic_current_action_semantics().unwrap();
    let cores = v9_action_cores_v1(session);
    for (row, core) in menu.iter().zip(&cores) {
        let ActionSemanticV1::ChooseLegendPermanent { keep, .. } = row else {
            panic!("not a legend row: {row:?}");
        };
        let object = ObjectId(keep.arena_id);
        let controller = state.objects.get(object).controller;
        let rank = state.players[controller.index()]
            .battlefield
            .iter()
            .position(|&id| id == object)
            .unwrap();
        assert_eq!(usize::from(core.option_index), rank, "{row:?}");
    }
}

/// B11: Ragavan and its Phantasmal Image copy, with Sol Ring between them on
/// the battlefield, at the legend rule; play continues through the keep.
fn interleaved_legend_v1(actor: PlayerId) -> RunV1 {
    let mut state = ready_v1(actor);
    let ragavan = put(
        &mut state,
        actor,
        "Ragavan, Nimble Pilferer",
        Zone::Battlefield,
    );
    put(&mut state, actor, "Sol Ring", Zone::Battlefield);
    let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
    propose_and_commit_batch(
        &mut state,
        vec![ProposedEvent::zone_change(image, Zone::Battlefield)],
    );
    let mut run = RunV1::new(label_v1("interleaved-legend", actor), actor, state);
    copy_donor_v1(&mut run, ragavan);
    run.expect("the legend rule", |menu| legend_menu_v1(menu, 2));
    assert_legend_ordinals_v1(&run.session);
    run.settle(|_, menu| {
        menu.iter().position(|row| {
            matches!(row, ActionSemanticV1::ChooseLegendPermanent { keep, .. }
                if keep.arena_id == image.0)
        })
    });
    run
}

/// B11 and ruling B-A2: Ragavan and its Phantasmal Image copy form a group
/// with Sol Ring, a nonmember, between them on the battlefield. Under every
/// renumbering the legend pass is rebuilt (`relabeled_state_v1`), each row
/// still names the member of its public rank, and executing each row keeps
/// exactly that member and the nonmember.
#[test]
fn flat_v9_b11_renumbered_legend_rows_execute_their_keep() {
    for actor in SEATS {
        let mut state = ready_v1(actor);
        let ragavan = put(
            &mut state,
            actor,
            "Ragavan, Nimble Pilferer",
            Zone::Battlefield,
        );
        let ring = put(&mut state, actor, "Sol Ring", Zone::Battlefield);
        let image = put(&mut state, actor, "Phantasmal Image", Zone::Hand);
        propose_and_commit_batch(
            &mut state,
            vec![ProposedEvent::zone_change(image, Zone::Battlefield)],
        );
        let mut run = RunV1::new(label_v1("b11-interleaved-legend", actor), actor, state);
        copy_donor_v1(&mut run, ragavan);
        run.expect("the legend rule", |menu| legend_menu_v1(menu, 2));
        // The encoded ordinal is each keep's battlefield rank: Ragavan's and
        // the Image's, with Sol Ring between them (round-2 delta finding 3).
        assert_legend_ordinals_v1(&run.session);
        let battlefield = &run.state().players[actor.index()].battlefield;
        let ranks: Vec<_> = [ragavan, ring, image]
            .iter()
            .map(|id| battlefield.iter().position(|object| object == id))
            .collect();
        assert!(
            ranks[0] < ranks[1] && ranks[1] < ranks[2],
            "interleaved: {ranks:?}"
        );
        let keeps = |session: &FastActorSessionV1| -> Vec<u32> {
            session
                .diagnostic_current_action_semantics()
                .unwrap()
                .iter()
                .map(|row| match row {
                    ActionSemanticV1::ChooseLegendPermanent { keep, .. } => keep.arena_id,
                    other => panic!("not a legend row: {other:?}"),
                })
                .collect()
        };
        let original = keeps(&run.session);
        for seed in (0..=7).chain(RENUMBERING_SEEDS_V1) {
            let (objects, stack_items) = renumbering_v1(run.state(), seed);
            let renumbered = relabeled_session_v1(&run.session, &objects, &stack_items);
            let rows = keeps(&renumbered);
            let expected: Vec<u32> = original
                .iter()
                .map(|&keep| objects[keep as usize])
                .collect();
            assert_eq!(rows, expected, "seed {seed}: rows follow public rank");
            assert_legend_ordinals_v1(&renumbered);
            for (index, &keep) in rows.iter().enumerate() {
                let mut fork = renumbered.clone();
                let d = decision_v1(&fork);
                fork.step(d.episode_id, d.step, u32::try_from(index).unwrap())
                    .unwrap_or_else(|error| panic!("seed {seed} row {index}: {error:?}"));
                let zone = |id: u32| fork.game_state().objects.get(ObjectId(id)).zone;
                assert_eq!(
                    zone(keep),
                    Zone::Battlefield,
                    "seed {seed} row {index} keeps"
                );
                for &other in rows.iter().filter(|&&other| other != keep) {
                    assert_eq!(zone(other), Zone::Graveyard, "seed {seed} row {index}");
                }
                assert_eq!(
                    zone(objects[ring.0 as usize]),
                    Zone::Battlefield,
                    "seed {seed} row {index}: the nonmember stays"
                );
            }
        }
    }
}

/// B21 must detect a disabled legend public order: some renumbering flips
/// the engine's arena-id member order, which then reaches the rows.
#[test]
fn flat_v9_b21_detects_a_disabled_legend_public_order() {
    use crate::flat_policy_v6::rule_h_v1::switches::NO_LEGEND_ORDER;
    for actor in SEATS {
        let (mut run, _) = ragavan_copies_v1(actor, 1, "b21-legend");
        run.expect("the legend rule", |menu| legend_menu_v1(menu, 2));
        let digest = |seed: u64| {
            let (objects, stack_items) = renumbering_v1(run.state(), seed);
            imported_digest_v1(&relabeled_session_v1(&run.session, &objects, &stack_items))
        };
        let base = digest(0);
        assert!(base.is_ok(), "{base:?}");
        for seed in 1..=32 {
            assert_eq!(digest(seed), base, "seed {seed}");
        }
        NO_LEGEND_ORDER.with(|switch| switch.set(true));
        let disabled_base = digest(0);
        assert!(disabled_base.is_ok(), "{disabled_base:?}");
        let detected = (1..=32).any(|seed| digest(seed) != disabled_base);
        NO_LEGEND_ORDER.with(|switch| switch.set(false));
        assert!(detected, "B21 detects the disabled legend public order");
    }
}

// ---- Phase 2: rule H acceptance (design v8 B20, B21) ---------------------------

/// Puts `fanatic` on top of `drawer`'s library, passes through the active
/// player's upkeep, and reveals it as the turn's first draw: the Miracle
/// trigger then waits to be placed with its Hand source.
fn draw_step_miracle_v1(state: &mut GameState, drawer: PlayerId, fanatic: ObjectId) {
    let library = &mut state.players[drawer.index()].library;
    library.retain(|&card| card != fanatic);
    library.insert(0, fanatic);
    // 103.8a: only the starting player skips the first draw.
    state.starting_player = drawer.opponent();
    state.step = Step::Upkeep;
    for _ in 0..8 {
        match engine::advance_until_decision(state) {
            Decision::ChooseEffectOption {
                source,
                option_count: 2,
                ..
            } if source == fanatic => {
                engine::step(state, Action::ChooseEffectOption(1)).unwrap();
                return;
            }
            Decision::CastSpellOrPass { .. } => engine::step(state, Action::Pass).unwrap(),
            other => panic!("the draw step: {other:?}"),
        }
    }
    panic!("no miracle reveal");
}

/// The actor casts Tidebinder in response and targets the stack entry whose
/// captured source is `source`, then play settles.
fn tidebinder_targets_entry_v1(run: &mut RunV1, tidebinder: ObjectId, source: ObjectId) {
    run.pass_until("the Tidebinder's cast", |menu| {
        menu.iter().any(cast_v1(tidebinder))
    });
    run.take("cast Tishana's Tidebinder", cast_v1(tidebinder));
    run.pass_until("Tidebinder's target menu", |menu| {
        menu.iter().any(stack_target_v1(source))
    });
    run.take("target the entry", stack_target_v1(source));
    run.finish_if_offered();
}

/// Variant M: the opponent holds two Metamorphosis Fanatics, X (created
/// first) and Y, both known to the actor: one by its own Miracle reveal as
/// the turn's first draw, the other by the engine's reveal path. The
/// supplier's trigger waits on the stack with its Hand source, and the
/// actor's Tidebinder targets it.
fn rule_h_miracle_v1(actor: PlayerId, x_supplies: bool) -> RunV1 {
    rule_h_miracle_in_v1(actor, x_supplies, false)
}

/// The rule H variants' setting: `ready_v1`, or with `production` the
/// production Cube reset (B20's production coverage), whose labels end in
/// `-production`.
fn rule_h_state_v1(active: PlayerId, production: bool) -> GameState {
    if production {
        // A later turn of the reset game: no card drawn yet this turn, so
        // the next draw may be a Miracle's first (the reset counts its
        // opening hands as draws).
        let mut state = production_state_v1(active);
        for player in &mut state.players {
            player.draws_this_turn = 0;
        }
        state
    } else {
        ready_v1(active)
    }
}

fn rule_h_label_v1(name: &str, production: bool, actor: PlayerId) -> String {
    if production {
        label_v1(&format!("{name}-production"), actor)
    } else {
        label_v1(name, actor)
    }
}

/// Variant M in its setting.
fn rule_h_miracle_in_v1(actor: PlayerId, x_supplies: bool, production: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = rule_h_state_v1(opponent, production);
    assert!(!state.hand_knowledge_by_name_v2);
    let zones = if x_supplies {
        [Zone::Library, Zone::Hand]
    } else {
        [Zone::Hand, Zone::Library]
    };
    let copies = zones.map(|zone| put(&mut state, opponent, "Metamorphosis Fanatic", zone));
    let (supplier, other) = if x_supplies {
        (copies[0], copies[1])
    } else {
        (copies[1], copies[0])
    };
    state
        .reveal_distinct_hand_card(actor, opponent, other)
        .unwrap();
    draw_step_miracle_v1(&mut state, opponent, supplier);
    let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let name = if x_supplies {
        "rule-h-m-x"
    } else {
        "rule-h-m-y"
    };
    let mut run = RunV1::new(rule_h_label_v1(name, production, actor), actor, state);
    tidebinder_targets_entry_v1(&mut run, tidebinder, supplier);
    run.settle(|_, _| None);
    run
}

/// Variant C: the opponent holds two Boseiju, Who Endures, X and Y, both
/// known to the actor, and channels the supplier at the actor's Polluted
/// Delta; the known entry lapses as the card leaves the hand. With
/// `pending`, the actor's Tidebinder first targets the opponent's Manifold
/// Key ability, the opponent channels above it, and the channel's choice
/// comes to the actor while Tidebinder's trigger waits (the pending-effect
/// phase); otherwise the Tidebinder targets the channel ability itself.
fn rule_h_channel_v1(actor: PlayerId, x_supplies: bool, pending: bool) -> RunV1 {
    rule_h_channel_in_v1(actor, x_supplies, pending, false)
}

/// Variant C in its setting.
fn rule_h_channel_in_v1(
    actor: PlayerId,
    x_supplies: bool,
    pending: bool,
    production: bool,
) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = rule_h_state_v1(opponent, production);
    assert!(!state.hand_knowledge_by_name_v2);
    let delta = put(&mut state, actor, "Polluted Delta", Zone::Battlefield);
    put(&mut state, actor, "Island", Zone::Library);
    let copies = [0, 1].map(|_| put(&mut state, opponent, "Boseiju, Who Endures", Zone::Hand));
    for copy in copies {
        state
            .reveal_distinct_hand_card(actor, opponent, copy)
            .unwrap();
    }
    let supplier = if x_supplies { copies[0] } else { copies[1] };
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::G, 1), (ManaColor::C, 1)],
    );
    let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let key = pending.then(|| {
        let key = put(&mut state, opponent, "Manifold Key", Zone::Battlefield);
        let ring = put(&mut state, opponent, "Sol Ring", Zone::Battlefield);
        state.objects.get_mut(ring).tapped = true;
        add_mana_v1(&mut state, opponent, &[(ManaColor::C, 1)]);
        (key, ring)
    });
    let name = match (pending, x_supplies) {
        (false, true) => "rule-h-c-x",
        (false, false) => "rule-h-c-y",
        (true, true) => "rule-h-c-pending-x",
        (true, false) => "rule-h-c-pending-y",
    };
    let mut run = RunV1::new(rule_h_label_v1(name, production, actor), actor, state);
    match key {
        None => {
            run.take("channel Boseiju", activate_v1(supplier, None));
            run.take("destroy the Delta", object_target_v1(delta));
            tidebinder_targets_entry_v1(&mut run, tidebinder, supplier);
        }
        Some((key, ring)) => {
            activate_key_v1(&mut run, key, ring);
            tidebinder_targets_entry_v1(&mut run, tidebinder, key);
            run.pass_until("the opponent's priority above the trigger", |menu| {
                menu.iter().any(activate_v1(supplier, None))
            });
            run.take("channel Boseiju", activate_v1(supplier, None));
            run.take("destroy the Delta", object_target_v1(delta));
        }
    }
    run.settle(|_, _| None);
    run
}

/// The actor's visits at decisions A4 admits for S (rule H's scope; earlier
/// and later base successes keep V8's binding, design v8 C7), in order: the
/// menu and the tensor digest.
fn actor_visits_v1(run: &RunV1) -> Vec<(String, Option<String>)> {
    run.visits
        .iter()
        .filter(|visit| visit.seat == "actor" && visit.stack_targets)
        .map(|visit| (visit.menu.clone(), visit.digest.clone()))
        .collect()
}

/// Invariant H on one variant: the actor's tensors are byte-identical
/// whether copy X or copy Y supplies the hidden ability.
fn substitution_holds_v1(make: impl Fn(PlayerId, bool) -> RunV1) -> bool {
    SEATS.into_iter().all(|actor| {
        let (x, y) = (make(actor, true), make(actor, false));
        assert_eq!(x.refusals(), Vec::new(), "{}", x.text());
        assert_eq!(y.refusals(), Vec::new(), "{}", y.text());
        let equal = actor_visits_v1(&x) == actor_visits_v1(&y);
        if !equal {
            report_substitution_difference_v1(&x, &y);
        }
        equal
    })
}

/// Every path below `at` where two JSON values differ, with both values.
fn differing_paths_v1(
    a: &serde_json::Value,
    b: &serde_json::Value,
    at: String,
    out: &mut Vec<String>,
) {
    use serde_json::Value;
    match (a, b) {
        (Value::Object(left), Value::Object(right)) => {
            for key in left
                .keys()
                .chain(right.keys().filter(|key| !left.contains_key(*key)))
            {
                let (l, r) = (
                    left.get(key).unwrap_or(&Value::Null),
                    right.get(key).unwrap_or(&Value::Null),
                );
                differing_paths_v1(l, r, format!("{at}.{key}"), out);
            }
        }
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
            for (index, (l, r)) in left.iter().zip(right).enumerate() {
                differing_paths_v1(l, r, format!("{at}[{index}]"), out);
            }
        }
        _ if a != b => out.push(format!("{at}: {a} vs {b}")),
        _ => {}
    }
}

/// Prints the first actor visit whose tensors differ between two runs: the
/// differing tensors and the observation paths that differ.
fn report_substitution_difference_v1(x: &RunV1, y: &RunV1) {
    let actor_x: Vec<_> = x
        .visits
        .iter()
        .filter(|visit| visit.seat == "actor" && visit.stack_targets)
        .collect();
    let actor_y: Vec<_> = y
        .visits
        .iter()
        .filter(|visit| visit.seat == "actor" && visit.stack_targets)
        .collect();
    for (left, right) in actor_x.iter().zip(&actor_y) {
        if left.menu == right.menu && left.digest == right.digest {
            continue;
        }
        eprintln!(
            "{} / {}: first difference at steps {} / {} ({} / {})",
            x.label, y.label, left.step, right.step, left.menu, right.menu
        );
        if let (Some(a), Some(b)) = (&left.export, &right.export) {
            let mut out = Vec::new();
            differing_paths_v1(&a["tensor"], &b["tensor"], "tensor".into(), &mut out);
            let tensors: std::collections::BTreeSet<_> = out
                .iter()
                .filter_map(|path| path.split(['.', '[']).nth(1).map(str::to_owned))
                .collect();
            eprintln!("  differing tensors: {tensors:?}");
            let mut out = Vec::new();
            differing_paths_v1(
                &a["observation"],
                &b["observation"],
                "observation".into(),
                &mut out,
            );
            for path in out
                .iter()
                .filter(|path| {
                    !path.contains("arena_id")
                        && !path.contains("zone_change_count")
                        && !path.contains("stack_item_id")
                        && !path.contains("physical_decision_id")
                        && !path.contains("step_index")
                        && !path.contains("visible_projection_hash")
                })
                .take(40)
            {
                eprintln!("  {path}");
            }
            let mut out = Vec::new();
            differing_paths_v1(
                &a["tensor"]["object_features"],
                &b["tensor"]["object_features"],
                "objects".into(),
                &mut out,
            );
            eprintln!("  object feature differences: {}", out.len());
            for name in [
                "edge_source_indices",
                "edge_target_indices",
                "action_ref_node_indices",
                "object_card_ids",
                "object_groups",
            ] {
                if a["tensor"][name] != b["tensor"][name] {
                    eprintln!("  {name}: {} vs {}", a["tensor"][name], b["tensor"][name]);
                }
            }
        }
        return;
    }
    eprintln!("{} / {}: visit counts or menus differ", x.label, y.label);
}

#[test]
fn flat_v9_rule_h_miracle_and_channel_substitutions_are_invisible() {
    assert!(substitution_holds_v1(rule_h_miracle_v1), "variant M");
    assert!(
        substitution_holds_v1(|actor, x| rule_h_channel_v1(actor, x, false)),
        "variant C"
    );
    assert!(
        substitution_holds_v1(|actor, x| rule_h_channel_v1(actor, x, true)),
        "variant C, the pending-effect phase"
    );
}

/// B20 and B21 on the production Cube reset (40-card decks and opening
/// hands): variants M, C (both phases) and F hold the deciding check, and
/// every decision only FlatV9 admits holds B21, whose substitutions now
/// reach the opening hands' unknown cards.
#[test]
fn flat_v9_rule_h_variants_on_the_production_reset() {
    assert!(
        substitution_holds_v1(|actor, x| rule_h_miracle_in_v1(actor, x, true)),
        "variant M"
    );
    assert!(
        substitution_holds_v1(|actor, x| rule_h_channel_in_v1(actor, x, false, true)),
        "variant C"
    );
    assert!(
        substitution_holds_v1(|actor, x| rule_h_channel_in_v1(actor, x, true, true)),
        "variant C, the pending-effect phase"
    );
    assert!(
        substitution_holds_v1(|actor, x| rule_h_frog_in_v1(actor, x, true)),
        "variant F"
    );
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [true, false].into_iter().flat_map(move |x| {
                [
                    rule_h_miracle_in_v1(actor, x, true),
                    rule_h_channel_in_v1(actor, x, false, true),
                    rule_h_channel_in_v1(actor, x, true, true),
                    rule_h_frog_in_v1(actor, x, true),
                ]
            })
        })
        .collect();
    assert_renumbering_invariant_v1(&runs);
}

/// B21 on variant C's pending-effect phase: the channel's departed hand
/// source is re-pointed in the stack entry, in the suspended effect's
/// resolving item and in its execution context alike, so each substituted
/// state is one the engine continues and its tensors match.
#[test]
fn flat_v9_b21_substitutes_a_suspended_channel_source() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| [true, false].map(|x| rule_h_channel_v1(actor, x, true)))
        .collect();
    assert!(
        runs.iter().any(|run| run.visits.iter().any(|visit| visit
            .menu
            .starts_with("choose_effect_option")
            && visit.stack_targets
            && visit.predecessor != OutcomeV1::Encodes)),
        "the suspended channel's choice is an admitted S decision"
    );
    assert_renumbering_invariant_v1(&runs);
}

/// B21 detects the disabled rule H rewrite through its own substitutions:
/// variant M's supplier, a known Fanatic in the opponent's hand, is
/// re-pointed to the other known Fanatic, and without the rewrite the link
/// to the supplier's known-hand row shows.
#[test]
fn flat_v9_b21_detects_a_disabled_rewrite() {
    use crate::flat_policy_v6::rule_h_v1::switches::NO_REWRITE;
    for actor in SEATS {
        let run = rule_h_miracle_v1(actor, true);
        assert_eq!(run.invariance, Vec::new(), "{}", run.text());
    }
    NO_REWRITE.with(|switch| switch.set(true));
    let detected: Vec<bool> = SEATS
        .into_iter()
        .map(|actor| !rule_h_miracle_v1(actor, true).invariance.is_empty())
        .collect();
    NO_REWRITE.with(|switch| switch.set(false));
    assert_eq!(detected, [true, true], "B21 detects the disabled rewrite");
}

/// B20 sensitivity and B21 detection: without the rewrite, variant M's link
/// shows and C's control does not; without the reorder, neither changes.
#[test]
fn flat_v9_rule_h_sensitivity() {
    use crate::flat_policy_v6::rule_h_v1::switches::{NO_REORDER, NO_REWRITE};
    NO_REWRITE.with(|switch| switch.set(true));
    let m = substitution_holds_v1(rule_h_miracle_v1);
    let c = substitution_holds_v1(|actor, x| rule_h_channel_v1(actor, x, false));
    NO_REWRITE.with(|switch| switch.set(false));
    assert!(!m, "without the rewrite, variant M must see the link");
    assert!(c, "without the rewrite, variant C's control stays equal");
    NO_REORDER.with(|switch| switch.set(true));
    let m = substitution_holds_v1(rule_h_miracle_v1);
    let c = substitution_holds_v1(|actor, x| rule_h_channel_v1(actor, x, false));
    NO_REORDER.with(|switch| switch.set(false));
    assert!(m && c, "without the reorder, variants M and C stay equal");
}

/// B29: a draw-step Miracle reveal with no interposed decision. The trigger
/// waits on the stack with its Hand source; it casts the card, declines, or
/// finds the card departed (discarded while the trigger waits).
#[derive(Clone, Copy, PartialEq, Eq)]
enum MiracleAnswerV1 {
    Cast,
    Decline,
    Departed,
}

fn draw_step_miracle_run_v1(actor: PlayerId, drawer: PlayerId, answer: MiracleAnswerV1) -> RunV1 {
    let mut state = ready_v1(drawer);
    let fanatic = put(&mut state, drawer, "Metamorphosis Fanatic", Zone::Library);
    draw_step_miracle_v1(&mut state, drawer, fanatic);
    add_mana_v1(&mut state, drawer, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
    if answer == MiracleAnswerV1::Departed {
        engine::advance_until_decision(&mut state);
        assert_eq!(state.stack.len(), 1, "the Miracle trigger waits");
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(fanatic, Zone::Graveyard),
        );
    }
    let name = match answer {
        MiracleAnswerV1::Cast => "draw-miracle-cast",
        MiracleAnswerV1::Decline => "draw-miracle-decline",
        MiracleAnswerV1::Departed => "draw-miracle-departed",
    };
    let seat = if drawer == actor { "self" } else { "other" };
    let mut run = RunV1::new(label_v1(&format!("{name}-{seat}"), actor), actor, state);
    run.settle(|_, menu| {
        options_of_v1(menu, fanatic, 2).then_some(usize::from(answer != MiracleAnswerV1::Cast))
    });
    run
}

fn draw_step_miracle_runs_v1(actor: PlayerId) -> Vec<RunV1> {
    [actor, actor.opponent()]
        .into_iter()
        .flat_map(|drawer| {
            [
                MiracleAnswerV1::Cast,
                MiracleAnswerV1::Decline,
                MiracleAnswerV1::Departed,
            ]
            .map(|answer| draw_step_miracle_run_v1(actor, drawer, answer))
        })
        .collect()
}

#[test]
fn flat_v9_coverage_p_draw_step_miracle_encodes_at_base_too() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(draw_step_miracle_runs_v1)
        .collect();
    assert_admitted_v1(&runs, &[]);
}

// ---- Phase 2: B5, B8, B14 and B15 ---------------------------------------------

/// `actor`'s Lightning Bolt at the opponent's Sedgemoor Witch queues the
/// life Ward; returns the run at the actor's priority above it.
fn bolt_the_witch_v1(actor: PlayerId, name: &str, extra: impl FnOnce(&mut GameState)) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let witch = put(&mut state, opponent, "Sedgemoor Witch", Zone::Battlefield);
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    extra(&mut state);
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    run.take("cast Lightning Bolt", cast_v1(bolt));
    run.take("target Sedgemoor Witch", object_target_v1(witch));
    run
}

/// B5: Vampiric Tutor resolves above the queued life Ward. The search is a
/// decision only FlatV9 admits; its stored rows are in canonical order.
fn witch_tutor_v1(actor: PlayerId) -> RunV1 {
    let mut tutor = None;
    let mut run = bolt_the_witch_v1(actor, "witch-tutor", |state| {
        tutor = Some(put(state, actor, "Vampiric Tutor", Zone::Hand));
        for name in ["Island", "Lightning Bolt", "Island"] {
            put(state, actor, name, Zone::Library);
        }
        add_mana_v1(state, actor, &[(ManaColor::B, 1)]);
    });
    let tutor = tutor.unwrap();
    run.pass_until("the Tutor's cast", |menu| menu.iter().any(cast_v1(tutor)));
    run.take("cast Vampiric Tutor", cast_v1(tutor));
    run.pass_until("the search", |menu| {
        menu.iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseEffectTarget { .. }))
    });
    // The stored rows follow the canonical class order (card, owner,
    // controller), never the arena order.
    let classes: Vec<_> = run
        .menu()
        .iter()
        .filter_map(|row| match row {
            ActionSemanticV1::ChooseEffectTarget {
                target: TargetRefV1::Object { object },
                ..
            } => Some((
                object.card_db_id,
                object.owner as u8,
                object.controller as u8,
            )),
            _ => None,
        })
        .collect();
    let mut sorted = classes.clone();
    sorted.sort_unstable();
    assert_eq!(
        classes,
        sorted,
        "{}: canonical search rows\n{}",
        run.label,
        run.text()
    );
    run.settle(|_, menu| boolean_v1(menu, true));
    run
}

/// B8: an effect-target menu (Brainstorm's put-back) with the life Ward
/// queued.
fn witch_brainstorm_v1(actor: PlayerId) -> RunV1 {
    let mut brainstorm = None;
    let mut run = bolt_the_witch_v1(actor, "witch-brainstorm", |state| {
        brainstorm = Some(put(state, actor, "Brainstorm", Zone::Hand));
        add_mana_v1(state, actor, &[(ManaColor::U, 1)]);
    });
    let brainstorm = brainstorm.unwrap();
    run.pass_until("Brainstorm's cast", |menu| {
        menu.iter().any(cast_v1(brainstorm))
    });
    run.take("cast Brainstorm", cast_v1(brainstorm));
    run.settle(|state, menu| boolean_v1(menu, true).or_else(|| put_back_forests_v1(state, menu)));
    run
}

#[test]
fn flat_v9_coverage_w_search_and_effect_targets_above_a_queued_ward() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| [witch_tutor_v1(actor), witch_brainstorm_v1(actor)])
        .collect();
    for run in &runs {
        eprintln!("{}", run.text());
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
        assert!(!run.predecessor_refusals().is_empty(), "{}", run.text());
        // B5: the V3 cache, built with the frozen extension and normalizer,
        // keeps base's refusal wherever a life Ward is queued or pending.
        for visit in &run.visits {
            if visit.predecessor != OutcomeV1::Encodes {
                assert_eq!(
                    visit.live[4],
                    action_v1(A::InvalidDecisionRelation),
                    "{} step {}: the V3 cache error\n{}",
                    run.label,
                    visit.step,
                    run.text()
                );
            }
        }
    }
    assert_renumbering_invariant_v1(&runs);
}

/// B14: Flash puts Tishana's Tidebinder in response to the opponent's
/// Manifold Key ability. While Flash's own choice waits (a pending effect),
/// the Tidebinder's trigger waits too and the recompute returns nothing;
/// once Flash is paid, the recompute is exactly the issued target menu.
#[test]
fn flat_v9_coverage_s_recompute_waits_for_a_pending_effect() {
    use crate::policy_surface_v5::PolicyDecisionV5;
    use crate::surface::SurfaceDecision;
    for actor in SEATS {
        let (mut state, key, ring, _) = key_state_v1(actor, 0);
        let flash = put(&mut state, actor, "Flash", Zone::Hand);
        let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 2), (ManaColor::C, 1)]);
        let mut run = RunV1::new(label_v1("flash-tidebinder", actor), actor, state);
        activate_key_v1(&mut run, key, ring);
        run.pass_until("Flash's cast", |menu| menu.iter().any(cast_v1(flash)));
        run.take("cast Flash", cast_v1(flash));
        run.pass_until("Flash's creature choice", |menu| {
            menu.iter().any(object_target_v1(tidebinder))
        });
        run.take("put the Tidebinder", object_target_v1(tidebinder));
        run.finish_if_offered();
        run.expect("Flash's pay-or-sacrifice menu", |menu| {
            options_of_v1(menu, flash, 2)
        });
        // Flash's continuation waits; the Tidebinder's trigger is collected
        // only once it drains.
        assert!(
            run.state().engine.pending_effect.is_some(),
            "{}",
            run.text()
        );
        assert_eq!(
            engine::current_trigger_target_decision_v1(run.state()),
            None
        );
        run.answer(0);
        run.pass_until("Tidebinder's target menu", |menu| {
            menu.iter().any(stack_target_v1(key))
        });
        let issued = match run.session.current_origin_and_candidates_v9() {
            Some((PolicyDecisionV5::Surface(SurfaceDecision::Decision(decision)), _)) => {
                decision.clone()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(
            engine::current_trigger_target_decision_v1(run.state()),
            Some(issued)
        );
        run.take("target the Key ability", stack_target_v1(key));
        run.finish_if_offered();
        run.settle(|_, _| None);
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    }
}

/// B15: an altered menu that drops every StackItem row and keeps only Finish
/// refuses (the recompute offers the Key ability).
#[test]
fn flat_v9_coverage_s_altered_finish_only_menu_refuses() {
    use crate::engine::Decision as D;
    use crate::policy_surface_v5::PolicyDecisionV5;
    use crate::surface::SurfaceDecision;
    for actor in SEATS {
        let (state, key, ring, held) = key_state_v1(actor, 1);
        let mut run = RunV1::new(label_v1("altered-finish-only", actor), actor, state);
        activate_key_v1(&mut run, key, ring);
        run.pass_until("the Tidebinder's cast", |menu| {
            menu.iter().any(cast_v1(held[0]))
        });
        run.take("cast Tishana's Tidebinder", cast_v1(held[0]));
        run.pass_until("Tidebinder's target menu", |menu| {
            menu.iter().any(stack_target_v1(key))
        });
        assert_eq!(run.visit(), OutcomeV1::Encodes);
        let mut altered = run.session.clone();
        altered.alter_current_v9(|origin, candidates| {
            if let PolicyDecisionV5::Surface(SurfaceDecision::Decision(D::ChooseTargets {
                legal_targets,
                ..
            })) = origin
            {
                legal_targets.clear();
            }
            candidates.retain(|candidate| is_finish_v1(&candidate.semantic));
        });
        assert_ne!(
            encode_v1(&altered).err(),
            None,
            "an altered Finish-only menu refuses"
        );
    }
}

// ---- Phase 2: rule H variants S and K (design v8 B20, B21) --------------------

/// Variant S: the opponent's Manifold Key ability is on the stack and the
/// actor's Tidebinder trigger targets it (an admitted S observation). The
/// actor then cracks Polluted Delta above it; at its search, two Islands are
/// eligible and the actor already knows one of them.
fn rule_h_search_tie_state_v1(actor: PlayerId) -> RunV1 {
    let (mut state, key, ring, held) = key_state_v1(actor, 1);
    let delta = put(&mut state, actor, "Polluted Delta", Zone::Battlefield);
    let islands = [0, 1].map(|_| put(&mut state, actor, "Island", Zone::Library));
    let position = state.players[actor.index()]
        .library
        .iter()
        .position(|&card| card == islands[1])
        .unwrap();
    state.reveal_library_position(actor, actor, position);
    let mut run = RunV1::new(label_v1("rule-h-search-tie", actor), actor, state);
    activate_key_v1(&mut run, key, ring);
    tidebinder_targets_entry_v1(&mut run, held[0], key);
    run.pass_until("the Delta's activation", |menu| {
        menu.iter().any(activate_v1(delta, None))
    });
    run.take("crack Polluted Delta", activate_v1(delta, None));
    run.pass_until("the Delta's search", |menu| {
        menu.iter().any(object_target_v1(islands[0]))
    });
    run
}

#[test]
fn flat_v9_rule_h_search_tie_rule() {
    use crate::flat_policy_v6::rule_h_v1::switches::NO_SEARCH_TIE;
    let mut runs = Vec::new();
    for actor in SEATS {
        let mut run = rule_h_search_tie_state_v1(actor);
        assert_eq!(run.visit(), OutcomeV1::Encodes, "{}", run.text());
        // Round-1 A5: outside the V9 scope every predecessor scorer returns
        // the base's own error, the stack-item target's ObservationContract,
        // not the frozen candidate comparison's InvalidDecisionRelation.
        assert_eq!(
            scorers_v1(&run.session)[1..4],
            [OBSERVATION_V1; 3],
            "{}",
            run.text()
        );
        let digest = |seed: u64| {
            let (objects, stack_items) = renumbering_v1(run.state(), seed);
            imported_digest_v1(&relabeled_session_v1(&run.session, &objects, &stack_items))
        };
        let live = run.visits.last().unwrap().digest.as_deref().unwrap();
        assert_eq!(digest(0).as_deref(), Ok(live));
        for seed in 1..=32 {
            assert_eq!(digest(seed).as_deref(), Ok(live), "seed {seed}");
        }
        // Ruling B-A1: the projected legal targets, whose ordinals feed the
        // pending-effect edges, follow the decision-local library's tie-ruled
        // search order (the known Island first).
        let observation = run
            .session
            .flat_v9_observation_json_v1(decision_v1(&run.session))
            .unwrap();
        let library: Vec<u64> = observation["extensions"]["decision_local_library"]["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|card| card["stable"]["arena_id"].as_u64().unwrap())
            .collect();
        let choice = &observation["projection"]["engine_context"]["pending_effect"]["choice"];
        let legal: Vec<u64> = choice["legal_targets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|target| target["object"]["arena_id"].as_u64().unwrap())
            .collect();
        assert_eq!(legal, library, "{}", run.text());
        let known: Vec<u64> = run.state().library_knowledge[actor.index()][actor.index()]
            .iter()
            .map(|entry| u64::from(entry.object.0))
            .collect();
        assert!(known.contains(&legal[0]), "the known Island comes first");
        NO_SEARCH_TIE.with(|switch| switch.set(true));
        let disabled = digest(0);
        assert!(disabled.is_ok(), "{disabled:?}");
        let detected = (1..=32).any(|seed| digest(seed) != disabled);
        NO_SEARCH_TIE.with(|switch| switch.set(false));
        assert!(detected, "B21 detects the disabled search tie rule");
        run.settle(|_, _| None);
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
        runs.push(run);
    }
    assert_renumbering_invariant_v1(&runs);
}

/// Variant K: the opponent channels Boseiju at the actor's Polluted Delta
/// while the actor's Tidebinder trigger targets the Key ability, and the
/// actor already knows an eligible basic: the actor's choice and search
/// encode.
fn rule_h_known_basic_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let (mut state, key, ring, held) = key_state_v1(actor, 1);
    let delta = put(&mut state, actor, "Polluted Delta", Zone::Battlefield);
    let island = put(&mut state, actor, "Island", Zone::Library);
    let position = state.players[actor.index()]
        .library
        .iter()
        .position(|&card| card == island)
        .unwrap();
    state.reveal_library_position(actor, actor, position);
    let boseiju = put(&mut state, opponent, "Boseiju, Who Endures", Zone::Hand);
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::G, 1), (ManaColor::C, 1)],
    );
    let mut run = RunV1::new(label_v1("rule-h-known-basic", actor), actor, state);
    activate_key_v1(&mut run, key, ring);
    tidebinder_targets_entry_v1(&mut run, held[0], key);
    run.pass_until("the opponent's priority above the trigger", |menu| {
        menu.iter().any(activate_v1(boseiju, None))
    });
    run.take("channel Boseiju", activate_v1(boseiju, None));
    run.take("destroy the Delta", object_target_v1(delta));
    // The actor searches (option 1) and takes the known Island.
    run.settle(|_, menu| {
        if menu.len() == 2
            && menu
                .iter()
                .all(|row| matches!(row, ActionSemanticV1::ChooseEffectOption { .. }))
        {
            Some(1)
        } else {
            menu.iter().position(object_target_v1(island))
        }
    });
    assert_eq!(
        run.state().objects.get(island).zone,
        Zone::Battlefield,
        "{}",
        run.text()
    );
    run
}

#[test]
fn flat_v9_rule_h_known_basic_under_boseiju_encodes() {
    let runs: Vec<_> = SEATS.into_iter().map(rule_h_known_basic_v1).collect();
    for run in &runs {
        eprintln!("{}", run.text());
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    }
    assert_renumbering_invariant_v1(&runs);
}

/// Variant F (design v8 B20, the review's counterexample): the opponent
/// holds Metamorphosis Fanatics X and Y, both known to the actor; the
/// supplier is drawn and revealed as the turn's first draw, then the
/// opponent discards Y (a fixed copy) to Psychic Frog, the Frog's ability
/// resolves, and the opponent cracks Polluted Delta (a visible record with a
/// fresh row). Both runs show one known Fanatic in hand, one in the
/// graveyard and the same stack; when X supplies, V8 reuses X's known-hand
/// row, and when Y does, Y has departed and V8 appends a fresh row.
fn rule_h_frog_v1(actor: PlayerId, x_supplies: bool) -> RunV1 {
    rule_h_frog_in_v1(actor, x_supplies, false)
}

/// Variant F in its setting.
fn rule_h_frog_in_v1(actor: PlayerId, x_supplies: bool, production: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = rule_h_state_v1(opponent, production);
    assert!(!state.hand_knowledge_by_name_v2);
    let zones = if x_supplies {
        [Zone::Library, Zone::Hand]
    } else {
        [Zone::Hand, Zone::Library]
    };
    let copies = zones.map(|zone| put(&mut state, opponent, "Metamorphosis Fanatic", zone));
    let (supplier, other) = if x_supplies {
        (copies[0], copies[1])
    } else {
        (copies[1], copies[0])
    };
    let y = copies[1];
    state
        .reveal_distinct_hand_card(actor, opponent, other)
        .unwrap();
    let frog = put(&mut state, opponent, "Psychic Frog", Zone::Battlefield);
    let delta = put(&mut state, opponent, "Polluted Delta", Zone::Battlefield);
    put(&mut state, opponent, "Island", Zone::Library);
    draw_step_miracle_v1(&mut state, opponent, supplier);
    let (mut discarded, mut cracked) = (false, false);
    for _ in 0..32 {
        match engine::advance_until_decision(&mut state) {
            Decision::CastSpellOrPass {
                player,
                activatable_abilities,
                ..
            } if player == opponent => {
                let ability = |source: ObjectId| {
                    activatable_abilities
                        .iter()
                        .find(|(own, _)| *own == source)
                        .copied()
                        .unwrap_or_else(|| panic!("{source:?} cannot activate"))
                };
                let action = if !discarded {
                    let (source, index) = ability(frog);
                    Action::ActivateAbility(source, index)
                } else if !cracked && state.stack.len() == 1 {
                    cracked = true;
                    let (source, index) = ability(delta);
                    Action::ActivateAbility(source, index)
                } else {
                    Action::Pass
                };
                engine::step(&mut state, action).unwrap();
            }
            Decision::Discard { choices, .. } if choices.contains(&y) => {
                engine::step(&mut state, Action::Discard(vec![y])).unwrap();
                discarded = true;
            }
            Decision::CastSpellOrPass { player, .. } if player == actor => {
                if cracked {
                    break;
                }
                engine::step(&mut state, Action::Pass).unwrap();
            }
            other => panic!("variant F setup: {other:?}"),
        }
    }
    assert!(discarded && cracked, "variant F setup");
    assert_eq!(
        state.stack.len(),
        2,
        "the Miracle trigger and the Delta's ability"
    );
    assert_eq!(state.objects.get(y).zone, Zone::Graveyard);
    let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let name = if x_supplies {
        "rule-h-f-x"
    } else {
        "rule-h-f-y"
    };
    let mut run = RunV1::new(rule_h_label_v1(name, production, actor), actor, state);
    tidebinder_targets_entry_v1(&mut run, tidebinder, supplier);
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_rule_h_frog_substitution_is_invisible_and_needs_the_reorder() {
    use crate::flat_policy_v6::rule_h_v1::switches::NO_REORDER;
    assert!(substitution_holds_v1(rule_h_frog_v1), "variant F");
    NO_REORDER.with(|switch| switch.set(true));
    let held = substitution_holds_v1(rule_h_frog_v1);
    NO_REORDER.with(|switch| switch.set(false));
    assert!(
        !held,
        "without the reorder, variant F must see the placement"
    );
}

// ---- Phase 2: B6, a waiting trigger with a hidden source -----------------------

/// Design v8 B6: Tishana's Tidebinder's trigger leads, targeting the
/// opponent's Manifold Key ability, while a second trigger of the actor waits
/// whose source is unrevealed in the actor's library (test-built, as
/// `flat_action_v3.rs`'s hidden-source trigger test builds one). The native
/// decision reads the waiting trigger's `PendingTrigger` record, so the
/// ordinary export must carry V7 history. Without `with_key`, B6's matched
/// control: the same state without a StackItem target, where no ability is on
/// the stack and the Tidebinder's trigger offers only Finish (a base success
/// whose native decision reads the record as well).
fn tidebinder_with_hidden_trigger_v1(actor: PlayerId, with_key: bool) -> RunV1 {
    let opponent = actor.opponent();
    let (mut state, key, ring, held) = key_state_v1(actor, 1);
    let tidebinder = held[0];
    let lembas = put(&mut state, actor, "Lembas", Zone::Battlefield);
    let contract = crate::state::AbilitySourceContractV4::capture(&state, lembas);
    let effect = (crate::trigger::triggers_for(state.objects.get(lembas).card_def)[0].effect)();
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(lembas, Zone::Library),
    );
    let (mut activated, mut cast) = (false, false);
    for _ in 0..32 {
        match engine::advance_until_decision(&mut state) {
            Decision::ChooseTargets { spell, .. } if spell == tidebinder => break,
            Decision::ChooseTargets { spell, .. } if spell == key => {
                engine::step(
                    &mut state,
                    Action::ChooseTarget(crate::state::Target::Object(ring)),
                )
                .unwrap();
            }
            Decision::CastSpellOrPass { player, .. }
                if player == opponent && with_key && !activated =>
            {
                activated = true;
                engine::step(&mut state, Action::ActivateAbility(key, 0)).unwrap();
            }
            Decision::CastSpellOrPass { player, .. }
                if player == actor && (activated || !with_key) && !cast =>
            {
                cast = true;
                engine::step(&mut state, Action::CastSpell(tidebinder)).unwrap();
            }
            Decision::CastSpellOrPass { .. } => engine::step(&mut state, Action::Pass).unwrap(),
            Decision::ChooseCastMode { options, .. } => {
                engine::step(&mut state, Action::ChooseCastMode(options[0])).unwrap();
            }
            other => panic!("B6 setup: {other:?}"),
        }
    }
    assert_eq!(
        state
            .engine
            .pending_triggers
            .first()
            .map(|trigger| trigger.source),
        Some(tidebinder)
    );
    // The waiting trigger, ordered behind the Tidebinder's as after an
    // order choice, with its source hidden in its owner's library.
    state
        .engine
        .pending_triggers
        .push(crate::trigger::PendingTrigger {
            controller: actor,
            source: lembas,
            effect,
            is_madness_offer: false,
            kicked: false,
            target_spec: crate::card_def::TargetSpec::None,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: true,
            source_contract: Some(contract),
            granted_by: None,
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        });
    let label = if with_key {
        "tidebinder-hidden-trigger"
    } else {
        "tidebinder-hidden-trigger-control"
    };
    let mut run = RunV1::new(label_v1(label, actor), actor, state);
    if with_key {
        run.expect("Tidebinder's target menu", |menu| {
            menu.iter().any(stack_target_v1(key))
        });
        run.take("target the Key ability", stack_target_v1(key));
    } else {
        run.expect("Tidebinder's Finish-only target menu", |menu| {
            !menu.is_empty() && menu.iter().all(is_finish_v1)
        });
    }
    run.finish_if_offered();
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_coverage_s_target_selection_with_a_hidden_waiting_trigger() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(|actor| tidebinder_with_hidden_trigger_v1(actor, true))
        .collect();
    for run in &runs {
        eprintln!("{}", run.text());
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    }
    assert_renumbering_invariant_v1(&runs);
    // B6's matched control: a base success throughout, whose waiting
    // trigger's record the export carries too.
    let controls: Vec<_> = SEATS
        .into_iter()
        .map(|actor| tidebinder_with_hidden_trigger_v1(actor, false))
        .collect();
    for run in &controls {
        eprintln!("{}", run.text());
        assert!(
            run.visits.iter().any(|visit| visit
                .export
                .as_ref()
                .is_some_and(|export| export.to_string().contains("\"pending_trigger\""))),
            "{}: the control carries the waiting trigger's record\n{}",
            run.label,
            run.text()
        );
    }
    assert_admitted_v1(&controls, &[]);
}

/// Round-2 delta finding 1: outside the V9 scope the predecessor reads the
/// candidates base stored only when the live list is exactly what B5
/// stores, so a live list with two rows swapped, on a decision both encode,
/// refuses in the predecessor (whose slice row would otherwise describe
/// another row than execution selects) and in FlatV9 alike.
#[test]
fn flat_v9_predecessor_refuses_swapped_live_rows() {
    for actor in SEATS {
        let mut state = ready_v1(actor);
        put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        put(&mut state, actor, "Firebolt", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
        let session = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state);
        let menu = session.diagnostic_current_action_semantics().unwrap();
        assert!(menu.len() >= 2, "{menu:#?}");
        assert_eq!(predecessor_v1(&session), OutcomeV1::Encodes);
        assert_eq!(encode_v1(&session).err(), None);
        let mut swapped = session.clone();
        swapped.alter_current_v9(|_, candidates| candidates.swap(0, 1));
        assert_eq!(
            predecessor_v1(&swapped),
            action_v1(A::InvalidDecisionRelation),
            "the predecessor compares the live rows"
        );
        assert_ne!(encode_v1(&swapped).err(), None, "FlatV9 refuses too");
    }
}

fn assert_reordered_search_bindings_v1(run: &RunV1, base_error: FlatDecisionErrorV2) {
    use crate::rl_session::{
        FlatActionCoreV1, FlatActionDecisionSliceBuffersV2, FlatActionKindV1,
        FlatActionObjectGroupV1, FlatActionObjectV2, FlatActionRefRoleV1, FlatActionRefV2,
        FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1,
    };

    assert!(!crate::flat_policy_v6::in_v9_scope_v1());
    let session = &run.session;
    let decision = decision_v1(session);
    let mut owned = OwnedV1::default();
    let scoring = session.encode_current_flat_scoring_decision_owned_v3(
        decision,
        &mut crate::flat_policy_v3::FlatDecisionEncoderV3::default(),
        &mut owned.buffers(),
    );
    assert_eq!(scoring.err(), Some(base_error), "{}", run.label);

    let target = |row: &ActionSemanticV1| match row {
        ActionSemanticV1::ChooseEffectTarget {
            target: TargetRefV1::Object { object },
            ..
        } => Some(ObjectId(object.arena_id)),
        ActionSemanticV1::FinishEffectSelection { .. } => None,
        _ => panic!("unexpected search row: {row:?}"),
    };
    let menu = run.menu();
    let live_targets: Vec<_> = menu.iter().map(target).collect();
    let (observation, human_v1, binding_v1) = session
        .human_current_decision_input_v1(decision, decision.acting_player)
        .unwrap();
    let (_, human_v4, binding_v4) = session
        .human_current_decision_input_v4(decision, decision.acting_player)
        .unwrap();
    let search = observation.extensions.decision_local_library.unwrap();
    assert_eq!(search.cards.len(), 2, "{}", run.label);
    let cards = [0, 1].map(|index| ObjectId(search.cards[index].stable.arena_id));
    assert_eq!(live_targets[..2], [Some(cards[1]), Some(cards[0])]);
    let mut frozen_targets = live_targets.clone();
    frozen_targets.swap(0, 1);
    assert_eq!(human_v1.len(), menu.len());
    assert_eq!(human_v4, menu);

    let assert_chosen = |branch: &FastActorSessionV1, chosen, input, row| {
        for card in cards {
            let zone = if chosen == Some(card) {
                Zone::Battlefield
            } else {
                Zone::Library
            };
            assert_eq!(
                branch.game_state().objects.get(card).zone,
                zone,
                "{} {input} row {row} card {card:?}",
                run.label
            );
        }
    };

    let mut actions = vec![FlatActionCoreV1::default(); menu.len()];
    let max_refs = menu.len() * FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1;
    let mut refs = vec![FlatActionRefV2::default(); max_refs];
    let mut objects = vec![FlatActionObjectV2::default(); max_refs];
    for (index, frozen_target) in frozen_targets.into_iter().enumerate() {
        let row = index as u32;
        let mut branch = session.clone();
        let slice = branch
            .encode_current_flat_action_slice_v3(
                decision,
                &mut FlatActionDecisionSliceBuffersV2 {
                    actions: &mut actions,
                    refs: &mut refs,
                    objects: &mut objects,
                },
            )
            .unwrap();
        assert_eq!(slice.active_action_count, decision.legal_action_count);
        let action = actions[index];
        let chosen = match action.kind {
            FlatActionKindV1::ChooseEffectTarget => {
                let start = action.ref_start as usize;
                let end = start + usize::from(action.ref_len);
                let reference = refs[start..end]
                    .iter()
                    .find(|reference| reference.role == FlatActionRefRoleV1::TargetObject)
                    .unwrap();
                assert_eq!(reference.action_index, row);
                let object = objects[usize::from(reference.object_index)];
                assert_eq!(object.group, FlatActionObjectGroupV1::DecisionLocalLibrary);
                Some(cards[usize::from(object.actor_visible_ordinal)])
            }
            FlatActionKindV1::FinishEffectSelection => None,
            kind => panic!("unexpected search row kind: {kind:?}"),
        };
        assert_eq!(chosen, frozen_target, "{} row {row}", run.label);
        branch
            .consume_current_flat_action_slice_v3(slice.binding, row)
            .unwrap();
        assert_chosen(&branch, chosen, "V3 slice", row);

        assert_eq!(binding_v1, slice.binding);
        let human_target = target(&human_v1[index]);
        assert_eq!(human_target, chosen);
        let mut branch = session.clone();
        branch
            .consume_current_flat_action_slice_v3(binding_v1, row)
            .unwrap();
        assert_chosen(&branch, human_target, "V1 human input", row);

        let mut branch = session.clone();
        branch
            .step(
                binding_v4.0.episode_id,
                binding_v4.0.bound_policy_step_count,
                row,
            )
            .unwrap();
        assert_chosen(&branch, target(&human_v4[index]), "V4 human input", row);
    }

    let frozen_v4 = session
        .encode_current_flat_action_slice_v4(
            decision,
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut actions,
                refs: &mut refs,
                objects: &mut objects,
            },
        )
        .unwrap();
    assert_ne!(
        binding_v4.0.candidate_order_commitment, frozen_v4.binding.0.candidate_order_commitment,
        "V4 human input binds the live search order"
    );
}

#[test]
fn flat_v3_reordered_cube_search_bindings_follow_their_rows() {
    for actor in SEATS {
        assert_reordered_search_bindings_v1(
            &rule_h_search_tie_state_v1(actor),
            FlatDecisionErrorV2::ObservationContract,
        );
        let (run, _) = cr::shelldock_fetch_tie_v1(actor);
        assert_reordered_search_bindings_v1(&run, FlatDecisionErrorV2::InvalidReference);
    }
}

/// A recorded search for both seats has live and suspended stack items,
/// plus unknown cards of every kind. Known cards and cards shown only by the
/// search stay fixed. The reader checks every variant and rejects a scorer
/// that leaks any one of these private inputs.
#[test]
fn flat_v9_b21_checks_stack_ids_and_hidden_cards_in_every_record() {
    let root = std::env::temp_dir().join(format!(
        "mtg-kernel-flat-v9-b21-transformations-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut expected_hidden = 0;
    for actor in SEATS {
        let run = rule_h_search_tie_state_v1(actor);
        let opponent = actor.opponent();
        let mut state = run.state().clone();
        let hand = put(&mut state, opponent, "Forest", Zone::Hand);
        let revealed = put(&mut state, opponent, "Forest", Zone::Hand);
        state
            .reveal_distinct_hand_card(actor, opponent, revealed)
            .unwrap();
        put(&mut state, actor, "Forest", Zone::Hand);
        let known_position = state.players[opponent.index()].library.len() - 1;
        let known_library = state.players[opponent.index()].library[known_position];
        state.reveal_library_position(actor, opponent, known_position);
        let face = put(&mut state, opponent, "Forest", Zone::Battlefield);
        let looked = put(&mut state, opponent, "Forest", Zone::Battlefield);
        for (id, lookers) in [(face, 1 << opponent.index()), (looked, 0b11)] {
            state.objects.get_mut(id).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
                disguised: true,
                lookers,
                hidden_by: None,
                hidden_by_source: None,
            });
        }
        let mut expected: Vec<_> = state
            .players
            .iter()
            .flat_map(|player| player.library.iter().copied())
            .filter(|&id| id != known_library && state.objects.get(id).name == "Forest")
            .chain([hand, face])
            .collect();
        expected.sort_unstable();
        let session = run
            .session
            .rebuilt_with_state_v1(state, &Default::default());
        assert_eq!(player_of_v1(decision_v1(&session).acting_player), actor);
        assert_ne!(predecessor_v1(&session), OutcomeV1::Encodes);
        let digest = imported_digest_v1(&session).unwrap();
        let hidden = hidden_cards_v1(&session).unwrap();
        assert_eq!(hidden.replaceable, expected);
        assert!(hidden.definition_bound.is_empty());
        expected_hidden += expected.len();

        let ids = live_stack_ids_v1(session.game_state());
        assert!(
            ids.len() >= 2,
            "the search has multiple allocated stack ids"
        );
        let offset = ids.iter().map(|&id| (id, id + 100)).collect();
        assert!(!stack_order_changes_v1(&ids, &offset));
        for seed in RENUMBERING_SEEDS_V1 {
            let (_, permutation) = renumbering_v1(session.game_state(), seed);
            assert!(stack_order_changes_v1(&ids, &permutation), "seed {seed}");
        }
        let (identity, _) = renumbering_v1(session.game_state(), 0);
        let non_candidate = session.game_state().players[actor.index()].library[0];
        let island = crate::card_def::card_id_by_name("Island").unwrap();
        let illegal = hidden_card_state_v1(session.game_state(), non_candidate, island, &identity);
        assert!(crate::effect::validate_pending_effect_choice(&illegal).is_err());
        let (definition, compatible) =
            substitute_hidden_card_v1(session.game_state(), non_candidate, &identity)
                .unwrap()
                .unwrap();
        assert_ne!(definition, island);
        assert_eq!(
            crate::effect::validate_pending_effect_choice(&compatible),
            Ok(())
        );
        let template = recorded_template_v1(SESSION_FIXTURE_V1).unwrap();
        let fresh = rebuilt_at_v1(&template, session.game_state().clone(), &identity, &[]).unwrap();
        assert_eq!(imported_digest_v1(&fresh).as_deref(), Ok(digest.as_str()));
        let label = label_v1("b21-transformations", actor);
        let record = recorded_record_v1(
            &label,
            SESSION_FIXTURE_V1,
            &[recorded_visit_v1(&session, 0, &[], None)],
        );
        std::fs::write(
            root.join(format!("{label}.json")),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
    }
    let report = read_recorded_states_v1(&root);
    assert_eq!(report.failures, Vec::<String>::new());
    assert_eq!((report.records, report.visits, report.checked), (2, 2, 2));
    assert_eq!(report.coverage.stack_visits, 2);
    assert_eq!(
        report.coverage.stack_permutations,
        2 * RENUMBERING_SEEDS_V1.len()
    );
    assert_eq!(report.coverage.hidden_cards, expected_hidden);
    assert_eq!(report.coverage.hidden_substitutions, expected_hidden);
    assert_eq!(report.coverage.definition_bound, 0);

    let probes: [(B21ProbeV1, &str); 4] = [
        (
            |session, tensor| {
                for (index, item) in live_stack_items_v1(session.game_state()).enumerate() {
                    tensor.state[index] = item.v4.stack_item_id.0 as f32;
                }
                Ok(())
            },
            "renumbered-",
        ),
        (
            |session, tensor| {
                let actor = player_of_v1(decision_v1(session).acting_player);
                let state = session.game_state();
                let hand = state.players[actor.opponent().index()].hand[0];
                tensor.state[0] = f32::from(state.objects.get(hand).card_def);
                Ok(())
            },
            "hidden-card-",
        ),
        (
            |session, tensor| {
                let actor = player_of_v1(decision_v1(session).acting_player);
                let state = session.game_state();
                let library = state.players[actor.opponent().index()].library[0];
                tensor.state[0] = f32::from(state.objects.get(library).card_def);
                Ok(())
            },
            "hidden-card-",
        ),
        (
            |session, tensor| {
                let actor = player_of_v1(decision_v1(session).acting_player);
                let (_, face) = session
                    .game_state()
                    .objects
                    .iter()
                    .find(|(_, object)| {
                        object
                            .v4
                            .face_down_v1
                            .is_some_and(|face| face.lookers & (1 << actor.index()) == 0)
                    })
                    .unwrap();
                tensor.state[0] = f32::from(face.card_def);
                Ok(())
            },
            "hidden-card-",
        ),
    ];
    for (probe, change) in probes {
        B21_PROBE_V1.with(|switch| switch.set(Some(probe)));
        let report = read_recorded_states_v1(&root);
        B21_PROBE_V1.with(|switch| switch.set(None));
        assert_eq!(report.failures.len(), 2, "{:?}", report.failures);
        assert!(
            report
                .failures
                .iter()
                .all(|failure| failure.contains(change)),
            "{:?}",
            report.failures
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn flat_v9_b21_substitutes_hidden_cards_without_stack_items() {
    for actor in SEATS {
        let (run, _) = ragavan_copies_v1(actor, 1, "b21-legend-substitution");
        assert!(legend_menu_v1(&run.menu(), 2), "{}", run.text());
        assert!(live_stack_ids_v1(run.state()).is_empty(), "{}", run.text());
        assert_ne!(predecessor_v1(&run.session), OutcomeV1::Encodes);
        let counts = check_b21_v1(&run.session, None, false, &[], None).unwrap();
        assert_eq!(counts.stack_permutations, 0);
        assert_eq!(counts.hidden_substitutions, 16, "{counts:?}");
    }
}

/// A rebuild must preserve both success and bytes. Equal refusals on an
/// unchanged and a renumbered import do not satisfy either requirement.
#[test]
fn flat_v9_b21_rejects_identical_fresh_refusals() {
    let run = rule_h_search_tie_state_v1(PlayerId::P0);
    let live = imported_digest_v1(&run.session).unwrap();
    let template = recorded_template_v1(SESSION_FIXTURE_V1).unwrap();
    let (identity, _) = renumbering_v1(run.state(), 0);
    let fresh = rebuilt_at_v1(&template, run.state().clone(), &identity, &[]).unwrap();
    let (objects, stack_items) = renumbering_v1(run.state(), 1);
    let renumbered = relabeled_session_v1(&fresh, &objects, &stack_items);
    assert_eq!(imported_digest_v1(&fresh).as_deref(), Ok(live.as_str()));
    assert_eq!(
        imported_digest_v1(&renumbered).as_deref(),
        Ok(live.as_str())
    );
    B21_PROBE_V1.with(|switch| switch.set(Some(|_, _| Err(OBSERVATION_V1))));
    let unchanged_outcome = imported_digest_v1(&fresh);
    let renumbered_outcome = imported_digest_v1(&renumbered);
    let failure = invariance_breaks_v1(&fresh, Some(&live), true, &[]).unwrap();
    let original_failure = invariance_breaks_v1(&fresh, None, true, &[]).unwrap();
    B21_PROBE_V1.with(|switch| switch.set(None));
    assert_eq!(unchanged_outcome, renumbered_outcome);
    assert!(unchanged_outcome.is_err());
    assert!(
        failure.starts_with("the unchanged rebuild: FlatV9 refuses"),
        "{failure}"
    );
    assert!(
        original_failure.starts_with("the original decision: FlatV9 refuses"),
        "{original_failure}"
    );
}

// ---- Phase 2: B32 forced menace blockers and B20's sacrificed fetchland --------

/// B32: the opponent attacks with Carnage Interpreter, which has menace while
/// its controller holds one card or fewer, into the actor's two blockers.
/// (With one candidate blocker the engine issues no blocker prompt.) Once
/// the first is included only the include row remains for the second; once
/// it is excluded, only the exclusion.
fn menace_blocks_v1(actor: PlayerId, include_first: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
    let carnage = put(
        &mut state,
        opponent,
        "Carnage Interpreter",
        Zone::Battlefield,
    );
    for _ in 0..2 {
        put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    }
    let name = if include_first {
        "menace-include-first"
    } else {
        "menace-exclude-first"
    };
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    let mut blocked = false;
    for _ in 0..64 {
        let menu = run.menu();
        if blocked && run.state().step == Step::Main2 && menu.iter().any(is_pass_v1) {
            run.visit();
            break;
        }
        let index = menu
            .iter()
            .position(|row| match row {
                ActionSemanticV1::ChooseAttackerInclusion {
                    attacker, include, ..
                } => (attacker.arena_id == carnage.0) == *include,
                ActionSemanticV1::ChooseBlockerInclusion { include, .. } => {
                    blocked = true;
                    *include == include_first
                }
                _ => false,
            })
            .or_else(|| menu.iter().position(is_pass_v1))
            .unwrap_or(0);
        if menu
            .iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseBlockerInclusion { .. }))
        {
            blocked = true;
        }
        run.answer(index);
    }
    assert!(
        run.visits
            .iter()
            .any(|visit| visit.menu.starts_with("choose_blocker_inclusion")),
        "{}",
        run.text()
    );
    run
}

#[test]
fn flat_v9_coverage_p_forced_menace_blockers_encode() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                menace_blocks_v1(actor, true),
                menace_blocks_v1(actor, false),
            ]
        })
        .collect();
    assert_admitted_v1(&runs, &[]);
}

/// Final review, finding 3: B3 compares each live decision, later substeps
/// included. The menace blocker scan's second substep is held to its own
/// base digest, and a change confined to that live substep (its FlatV9
/// digest altered, the visited state and every other decision unchanged)
/// fails the base matrix check.
#[test]
fn flat_v9_b3_holds_the_live_second_substep() {
    if b3_corpus_dir_v1().is_some() {
        return;
    }
    for actor in SEATS {
        for include_first in [true, false] {
            let mut run = menace_blocks_v1(actor, include_first);
            let second = run
                .visits
                .iter()
                .position(|visit| visit.substep_index == 1)
                .unwrap_or_else(|| panic!("{}: a second substep\n{}", run.label, run.text()));
            assert_base_matrix_v1(std::slice::from_ref(&run), None);
            run.visits[second].digest = Some("0".repeat(64));
            let changed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                assert_base_matrix_v1(std::slice::from_ref(&run), None);
            }));
            assert!(
                changed.is_err(),
                "{} step {}: a change confined to the live second substep must fail B3",
                run.label,
                run.visits[second].step
            );
        }
    }
}

/// B20: Tidebinder targets the opponent's Polluted Delta ability; the Delta
/// was sacrificed as its cost, so the captured source has left the
/// battlefield and its record's row is appended.
fn tidebinder_fetchland_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
    let delta = put(&mut state, opponent, "Polluted Delta", Zone::Battlefield);
    put(&mut state, opponent, "Island", Zone::Library);
    let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let mut run = RunV1::new(label_v1("tidebinder-fetchland", actor), actor, state);
    run.take("crack Polluted Delta", activate_v1(delta, None));
    tidebinder_targets_entry_v1(&mut run, tidebinder, delta);
    run.settle(|_, _| None);
    run
}

/// B14: an entry choice waits before trigger placement. Tidebinder's trigger
/// waits to target the opponent's Manifold Key ability, and Painter's
/// Servant enters for the actor without a chosen color: its color choice
/// comes first, the read-only recompute returns None there, and no
/// StackItem row is admitted until it is answered.
#[test]
fn flat_v9_b14_recompute_waits_for_an_entry_choice() {
    for actor in SEATS {
        let (state, key, ring, held) = key_state_v1(actor, 1);
        let mut run = RunV1::new(label_v1("b14-entry-choice-waits", actor), actor, state);
        activate_key_v1(&mut run, key, ring);
        run.pass_until("the Tidebinder's cast", |menu| {
            menu.iter().any(cast_v1(held[0]))
        });
        run.take("cast Tishana's Tidebinder", cast_v1(held[0]));
        run.pass_until("Tidebinder's target menu", |menu| {
            menu.iter().any(stack_target_v1(key))
        });
        let mut state = run.state().clone();
        let painter = put(&mut state, actor, "Painter's Servant", Zone::Hand);
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(painter, Zone::Battlefield),
        );
        state.engine.event_log.clear();
        assert!(!state.engine.pending_triggers.is_empty());
        let mut waiting = RunV1::with_session(
            label_v1("b14-entry-choice-waits", actor),
            actor,
            FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state),
        );
        let menu = waiting.menu();
        assert!(
            options_of_v1(&menu, painter, 5),
            "the color choice comes first: {menu:#?}"
        );
        assert_eq!(
            engine::current_trigger_target_decision_v1(waiting.state()),
            None
        );
        assert!(!menu.iter().any(|row| matches!(
            row,
            ActionSemanticV1::ChooseTarget {
                target: TargetRefV1::StackItem { .. },
                ..
            }
        )));
        waiting.answer(0);
        waiting.expect(
            "Tidebinder's target menu, once the color is chosen",
            |menu| menu.iter().any(stack_target_v1(key)),
        );
        assert!(engine::current_trigger_target_decision_v1(waiting.state()).is_some());
    }
}

/// Round-1 A2: Tidebinder's trigger asks for its target after Tidebinder has
/// left for its owner's library, so the leading trigger's source is hidden
/// and its target rows name the `PendingTrigger{0}` record
/// (`policy_observation_v7.rs`, `flat_action_v4.rs`).
fn tidebinder_hidden_source_menu_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
    let delta = put(&mut state, opponent, "Polluted Delta", Zone::Battlefield);
    put(&mut state, opponent, "Island", Zone::Library);
    let tidebinder = put(&mut state, actor, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let mut setup = RunV1::new(
        label_v1("tidebinder-hidden-source-menu-setup", actor),
        actor,
        state,
    );
    setup.take("crack Polluted Delta", activate_v1(delta, None));
    setup.pass_until("the Tidebinder's cast", |menu| {
        menu.iter().any(cast_v1(tidebinder))
    });
    setup.take("cast Tishana's Tidebinder", cast_v1(tidebinder));
    setup.pass_until("Tidebinder's target menu", |menu| {
        menu.iter().any(stack_target_v1(delta))
    });
    let mut state = setup.state().clone();
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(tidebinder, Zone::Library),
    );
    state.engine.event_log.clear();
    let mut run = RunV1::with_session(
        label_v1("tidebinder-hidden-source-menu", actor),
        actor,
        FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state),
    );
    run.expect("the target menu of a hidden source", |menu| {
        menu.iter().any(stack_target_v1(delta))
    });
    run.take("target the entry", stack_target_v1(delta));
    run.finish_if_offered();
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_coverage_s_hidden_trigger_source_target_menu_admits() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(tidebinder_hidden_source_menu_v1)
        .collect();
    assert_admitted_v1(
        &runs,
        &[
            (
                "actor",
                "choose_target+finish_target_selection x2",
                action_v1(A::InvalidDecisionRelation),
            ),
            ("opponent", "pass x1", OBSERVATION_V1),
            ("actor", "pass x1", OBSERVATION_V1),
        ],
    );
}

#[test]
fn flat_v9_coverage_s_sacrificed_fetchland_source() {
    let runs: Vec<_> = SEATS.into_iter().map(tidebinder_fetchland_v1).collect();
    for run in &runs {
        eprintln!("{}", run.text());
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
        assert!(!run.predecessor_refusals().is_empty(), "{}", run.text());
    }
    assert_renumbering_invariant_v1(&runs);
}

// ---- C/R addendum v3 (design `FLAT-V9-ACTION-COVERAGE-ADDENDUM-CR-v3.md`) ---------

#[path = "flat_v9_action_coverage_cr_tests.rs"]
mod cr;

// Issue 1606: six kinds of values FlatV9 refused before its contract froze.
#[path = "flat_v9_former_refusals_tests.rs"]
mod former_refusals;

// B21's menus whose rows a renumbering puts in another order.
#[path = "flat_v9_row_order_tests.rs"]
mod row_order;

#[path = "flat_v9_hand_knowledge_tests.rs"]
mod hand_knowledge;

// Issue 1400: the Python reference's cases of a game that keeps hands by name.
#[path = "flat_v9_hand_rule_tests.rs"]
mod hand_rule;

#[path = "flat_v9_storm_history_tests.rs"]
mod storm_history;

#[path = "flat_v9_brainstorm_draw_count_tests.rs"]
mod brainstorm_draw_count;
