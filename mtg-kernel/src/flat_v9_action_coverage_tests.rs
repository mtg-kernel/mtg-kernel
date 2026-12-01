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

use super::{decision_v1, OwnedV1};
use crate::engine::{self, Action, Decision};
use crate::event::{propose_and_commit, propose_and_commit_batch, ProposedEvent};
use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::flat_policy_v4::FlatDecisionEncoderV4;
use crate::flat_policy_v6::FlatScoringDecisionViewV9;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::native_flat_tensorizer_v2::{NativeFlatDecisionTensorV2, NativeFlatTensorErrorV2};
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

/// The live decision's FlatV9 tensors and pairing (as `v9_tensors_v1`), or
/// the encoder's or the tensorizer's refusal.
fn encode_v1(
    session: &FastActorSessionV1,
) -> Result<(NativeFlatDecisionTensorV2, Vec<i64>), OutcomeV1> {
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

fn player_of_v1(seat: PlayerSeatV1) -> PlayerId {
    if seat == PlayerSeatV1::from(PlayerId::P0) {
        PlayerId::P0
    } else {
        PlayerId::P1
    }
}

/// One visited decision.
struct VisitV1 {
    step: u64,
    /// The decision's actor relative to the scenario's actor.
    seat: &'static str,
    menu: String,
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
}

/// A scenario's session and the decisions it visited.
struct RunV1 {
    label: String,
    actor: PlayerId,
    session: FastActorSessionV1,
    visits: Vec<VisitV1>,
    /// B21 failures: (step, detail) of each admitted decision whose tensors a
    /// renumbering changes.
    invariance: Vec<(u64, String)>,
    /// Parity exports of the renumbered admitted states (B21).
    extra_exports: Vec<serde_json::Value>,
}

impl RunV1 {
    fn new(label: String, actor: PlayerId, mut state: GameState) -> Self {
        // B21: a consistent renumbering of every stack-item id the scenario
        // creates (test-only offset, zero unless a test sets it).
        state.engine.next_stack_item_id += STACK_ITEM_ID_OFFSET_V1.with(std::cell::Cell::get);
        Self::with_session(
            label,
            actor,
            FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state),
        )
    }

    fn with_session(label: String, actor: PlayerId, session: FastActorSessionV1) -> Self {
        Self {
            label,
            actor,
            session,
            visits: Vec::new(),
            invariance: Vec::new(),
            extra_exports: Vec::new(),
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
        let predecessor = predecessor_v1(&self.session);
        if outcome == OutcomeV1::Encodes && predecessor != OutcomeV1::Encodes {
            // Design v8 B21: a decision only FlatV9 admits.
            if let Some((seed, detail)) = renumbering_breaks_v1(self.state()) {
                self.invariance
                    .push((d.step, format!("seed {seed}: {detail}")));
            }
        }
        let (detail, export) = if encoded.is_ok() {
            // `admitted`: a decision only FlatV9 admits, where the Python
            // reference must match; elsewhere it may keep the frozen
            // chain's own refusals of rows outside v8's family P.
            let admitted = predecessor != OutcomeV1::Encodes;
            let export = case_export_v1(
                &self.session,
                format!("{}/{}/step-{}", self.label, seat, d.step),
            )
            .map(|mut value| {
                value["admitted"] = serde_json::Value::Bool(admitted);
                value
            });
            if outcome == OutcomeV1::Encodes && predecessor != OutcomeV1::Encodes {
                // B21's renumbered state, for the Python reference too.
                let renumbered = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(
                    renumbered_v1(self.state(), RENUMBERING_SEEDS_V1[0]),
                );
                self.extra_exports.extend(
                    case_export_v1(
                        &renumbered,
                        format!("{}/{}/step-{}/renumbered", self.label, seat, d.step),
                    )
                    .map(|mut value| {
                        value["admitted"] = serde_json::Value::Bool(true);
                        value
                    }),
                );
            }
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
            let observation = self.session.flat_v9_observation_json_v1(d).ok();
            let legal_actions: Vec<_> = menu
                .iter()
                .enumerate()
                .filter_map(|(index, semantic)| {
                    crate::rl::make_legal_action_v5(index as u32, semantic.clone(), None).ok()
                })
                .collect();
            let export = serde_json::json!({
                "label": format!("{}/{}/step-{}", self.label, seat, d.step),
                "rust": format!("{outcome:?}"),
                "menu": label,
                "observation": observation,
                "legal_actions": legal_actions,
            });
            (detail, Some(export))
        };
        let stack_targets = self.state().stack.iter().any(|item| {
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
        });
        self.visits.push(VisitV1 {
            step: d.step,
            seat,
            menu: label,
            outcome,
            predecessor,
            stack_targets,
            detail,
            digest,
            export,
        });
        outcome
    }

    /// Visits the live decision and answers with row `index`.
    fn answer(&mut self, index: usize) {
        self.visit();
        let d = decision_v1(&self.session);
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
    assert_renumbering_invariant_v1(runs);
    for run in runs {
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
        let actual = run.predecessor_refusals();
        let mut remaining = actual.iter();
        for (seat, menu, outcome) in base {
            assert!(
                remaining.any(|(own_seat, own_menu, own_outcome)| own_seat == seat
                    && own_menu == menu
                    && own_outcome == outcome),
                "{}: the predecessor no longer refuses {seat} {menu} with {outcome:?}
{}",
                run.label,
                run.text()
            );
        }
    }
}

/// The parity export of `session`'s live decision when FlatV9 encodes it:
/// its observation, menu and every tensor.
fn case_export_v1(session: &FastActorSessionV1, label: String) -> Option<serde_json::Value> {
    let crate::rl_session::FastActorResponseV1::Decision(_) = session.current_response() else {
        return None;
    };
    let d = decision_v1(session);
    let (t, pairs) = encode_v1(session).ok()?;
    let menu = session.diagnostic_current_action_semantics()?;
    let legal_actions: Vec<_> = menu
        .iter()
        .enumerate()
        .map(|(index, semantic)| {
            crate::rl::make_legal_action_v5(index as u32, semantic.clone(), None).unwrap()
        })
        .collect();
    Some(serde_json::json!({
        "label": label,
        "rust": "Encodes",
        "menu": menu_label_v1(&menu),
        "observation": session.flat_v9_observation_json_v1(d).ok(),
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
    engine::step(&mut state, Action::CastSpell(metamorph)).unwrap();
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
    engine::step(&mut state, Action::CastSpell(bolt)).unwrap();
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

/// Every family P case by label.
fn parity_sessions_v1(actor: PlayerId) -> Vec<(String, FastActorSessionV1)> {
    let [pile, mixed] = doomsday_v1(actor);
    vec![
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
        (label_v1("p-doomsday-pile", actor), pile),
        (label_v1("p-doomsday-mixed-picks", actor), mixed),
        (
            label_v1("p-staged-trigger-order", actor),
            staged_trigger_order_v1(actor),
        ),
    ]
}

fn assert_encodes_v1(label: &str, session: &FastActorSessionV1) {
    let menu = session.diagnostic_current_action_semantics().unwrap();
    match encode_v1(session) {
        Ok(_) => eprintln!("{label}: {} encodes", menu_label_v1(&menu)),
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

/// Writes the family P cases (encoded in Rust, through the Cube parity
/// exporter) and the observation and menu of every refusal above to
/// `MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT` when it is set.
#[test]
fn flat_v9_coverage_cases_for_python() {
    let mut encoded = Vec::new();
    let mut refused = Vec::new();
    for actor in SEATS {
        for (label, session) in parity_sessions_v1(actor) {
            assert_encodes_v1(&label, &session);
            encoded.push(super::cube_parity_case_v1(&session, &label).1);
        }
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
            tidebinder_reverted_copy_v1(actor),
            brainstorm_miracle_answer_v1(actor, true),
            brainstorm_miracle_answer_v1(actor, false),
            flash_image_both_battlefields_v1(actor),
            flash_spider_man_both_graveyards_v1(actor),
            seven_legends_v1(actor),
            two_groups_one_controller_v1(actor),
            legend_with_waiting_trigger_v1(actor),
            witch_bolt_v1(actor, true),
            witch_image_covenant_v1(actor),
            witch_kappa_covenant_v1(actor),
            rule_h_miracle_v1(actor, true),
            rule_h_miracle_v1(actor, false),
            rule_h_channel_v1(actor, true, false),
            rule_h_channel_v1(actor, true, true),
            witch_tutor_v1(actor),
            witch_brainstorm_v1(actor),
            rule_h_known_basic_v1(actor),
            rule_h_frog_v1(actor, true),
            rule_h_frog_v1(actor, false),
            tidebinder_with_hidden_trigger_v1(actor),
            menace_blocks_v1(actor, true),
            menace_blocks_v1(actor, false),
            tidebinder_fetchland_v1(actor),
        ];
        let runs: Vec<_> = runs
            .into_iter()
            .chain(draw_step_miracle_runs_v1(actor))
            .collect();
        for run in &runs {
            for export in run.exports() {
                if export.get("tensor").is_some() {
                    encoded.push(export);
                } else {
                    refused.push(export);
                }
            }
        }
    }
    if let Ok(path) = std::env::var("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema": "flat-policy-v9-cube-coverage-cases-2",
                "feature_contract_digest": crate::native_flat_tensorizer_v9::FEATURE_CONTRACT_DIGEST_V9,
                "encoded": encoded,
                "refused": refused,
            }))
            .unwrap(),
        )
        .unwrap();
    }
}

// ---- B21: no identifiers, the invariance property test ------------------------

/// A consistent random renumbering of every arena id of `state` (design v8
/// B21): object ids are permuted by a seeded shuffle everywhere they occur,
/// map keys included, and the arena is reordered to match, as the infoset
/// relabel does (`infoset_v1/recovery.rs`). Binding fingerprints that hash
/// ids are recomputed. The result is encoded, never played on.
fn renumbered_v1(state: &GameState, seed: u64) -> GameState {
    use serde_json::Value;
    let count = state.objects.len();
    let mut permutation: Vec<u32> = (0..u32::try_from(count).unwrap()).collect();
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for i in (1..count).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let j = usize::try_from(x % (i as u64 + 1)).unwrap();
        permutation.swap(i, j);
    }
    fn relabel(value: &mut Value, permutation: &[u32]) {
        if let Some(id) = crate::infoset_v1::rewrite::parse_tag(value) {
            *value = permutation[id.0 as usize].into();
            return;
        }
        match value {
            Value::Array(items) => items.iter_mut().for_each(|item| relabel(item, permutation)),
            Value::Object(map) => {
                let entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
                for (key, mut child) in entries {
                    relabel(&mut child, permutation);
                    let key =
                        match crate::infoset_v1::rewrite::parse_tag(&Value::String(key.clone())) {
                            Some(id) => permutation[id.0 as usize].to_string(),
                            None => key,
                        };
                    map.insert(key, child);
                }
            }
            _ => {}
        }
    }
    let mut value = crate::infoset_v1::rewrite::tagged_value(state);
    relabel(&mut value, &permutation);
    let items = value["objects"]["items"].as_array_mut().unwrap();
    let old = std::mem::take(items);
    let mut new = vec![Value::Null; count];
    for (index, item) in old.into_iter().enumerate() {
        new[permutation[index] as usize] = item;
    }
    *items = new;
    // Lists the engine builds in arena-id order are rebuilt as it would have
    // built them under the new ids: the legend checkpoint's prepared pass
    // (`legend_rule_v1::prepare`, which `validate` recomputes) and the hand
    // knowledge rows (sorted by object, as the infoset export sorts them).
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
    crate::effect::refresh_binding_fingerprints_v1(&mut out);
    out
}

/// The FlatV9 tensor digest of a fresh Cube session on `state`, or its
/// refusal.
fn fresh_digest_v1(state: &GameState) -> Result<String, String> {
    let session = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state.clone());
    match session.current_response() {
        crate::rl_session::FastActorResponseV1::Decision(_) => encode_v1(&session)
            .map(|(tensor, pairs)| tensor_digest_v1(&tensor, &pairs))
            .map_err(|outcome| format!("{outcome:?}")),
        other => Err(format!("no live decision: {other:?}")),
    }
}

/// Seeds of the renumberings each admitted decision is checked under.
const RENUMBERING_SEEDS_V1: [u64; 3] = [1, 2, 3];

/// B21 at one admitted decision: the actor's FlatV9 tensors and pairing are
/// byte-identical under every renumbering. Returns the first seed whose
/// renumbering changes them, with both outcomes.
fn renumbering_breaks_v1(state: &GameState) -> Option<(u64, String)> {
    let base = fresh_digest_v1(state);
    RENUMBERING_SEEDS_V1.into_iter().find_map(|seed| {
        let renumbered = fresh_digest_v1(&renumbered_v1(state, seed));
        (renumbered != base).then(|| (seed, format!("{base:?} vs {renumbered:?}")))
    })
}

/// Checks B21 at every decision `runs` visited that only FlatV9 admits.
fn assert_renumbering_invariant_v1(runs: &[RunV1]) {
    for run in runs {
        if let Some((step, failure)) = run.invariance.first() {
            panic!(
                "{}: renumbering changes the admitted decision at step {step}: {failure}\n{}",
                run.label,
                run.text()
            );
        }
    }
}

// ---- Phase 2: family I (design v8 B28) ----------------------------------------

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

/// B21 must detect a disabled legend public order: some renumbering flips
/// the engine's arena-id member order, which then reaches the rows.
#[test]
fn flat_v9_b21_detects_a_disabled_legend_public_order() {
    use crate::flat_policy_v6::rule_h_v1::switches::NO_LEGEND_ORDER;
    for actor in SEATS {
        let (mut run, _) = ragavan_copies_v1(actor, 1, "b21-legend");
        run.expect("the legend rule", |menu| legend_menu_v1(menu, 2));
        let state = run.state().clone();
        let base = fresh_digest_v1(&state);
        assert!(base.is_ok());
        for seed in 1..=32 {
            assert_eq!(
                fresh_digest_v1(&renumbered_v1(&state, seed)),
                base,
                "seed {seed}"
            );
        }
        NO_LEGEND_ORDER.with(|switch| switch.set(true));
        let disabled_base = fresh_digest_v1(&state);
        let detected =
            (1..=32).any(|seed| fresh_digest_v1(&renumbered_v1(&state, seed)) != disabled_base);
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
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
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
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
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
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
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
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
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

/// Prints the first actor visit whose tensors differ between two runs: the
/// differing tensors and the observation paths that differ.
fn report_substitution_difference_v1(x: &RunV1, y: &RunV1) {
    fn paths(a: &serde_json::Value, b: &serde_json::Value, at: String, out: &mut Vec<String>) {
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
                    paths(l, r, format!("{at}.{key}"), out);
                }
            }
            (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
                for (index, (l, r)) in left.iter().zip(right).enumerate() {
                    paths(l, r, format!("{at}[{index}]"), out);
                }
            }
            _ if a != b => out.push(format!("{at}: {a} vs {b}")),
            _ => {}
        }
    }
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
            paths(&a["tensor"], &b["tensor"], "tensor".into(), &mut out);
            let tensors: std::collections::BTreeSet<_> = out
                .iter()
                .filter_map(|path| path.split(['.', '[']).nth(1).map(str::to_owned))
                .collect();
            eprintln!("  differing tensors: {tensors:?}");
            let mut out = Vec::new();
            paths(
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
            paths(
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
    for actor in SEATS {
        let mut run = rule_h_search_tie_state_v1(actor);
        assert_eq!(run.visit(), OutcomeV1::Encodes, "{}", run.text());
        let state = run.state().clone();
        let base = fresh_digest_v1(&state);
        for seed in 1..=32 {
            assert_eq!(
                fresh_digest_v1(&renumbered_v1(&state, seed)),
                base,
                "seed {seed}"
            );
        }
        NO_SEARCH_TIE.with(|switch| switch.set(true));
        let disabled = fresh_digest_v1(&state);
        let detected =
            (1..=32).any(|seed| fresh_digest_v1(&renumbered_v1(&state, seed)) != disabled);
        NO_SEARCH_TIE.with(|switch| switch.set(false));
        assert!(detected, "B21 detects the disabled search tie rule");
        run.settle(|_, _| None);
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    }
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
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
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
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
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
/// ordinary export must carry V7 history.
fn tidebinder_with_hidden_trigger_v1(actor: PlayerId) -> RunV1 {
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
            Decision::CastSpellOrPass { player, .. } if player == opponent && !activated => {
                activated = true;
                engine::step(&mut state, Action::ActivateAbility(key, 0)).unwrap();
            }
            Decision::CastSpellOrPass { player, .. } if player == actor && activated && !cast => {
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
    let mut run = RunV1::new(label_v1("tidebinder-hidden-trigger", actor), actor, state);
    run.expect("Tidebinder's target menu", |menu| {
        menu.iter().any(stack_target_v1(key))
    });
    run.take("target the Key ability", stack_target_v1(key));
    run.finish_if_offered();
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_coverage_s_target_selection_with_a_hidden_waiting_trigger() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(tidebinder_with_hidden_trigger_v1)
        .collect();
    for run in &runs {
        eprintln!("{}", run.text());
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    }
    assert_renumbering_invariant_v1(&runs);
}

thread_local! {
    /// B21: the offset `RunV1::new` adds to the engine's stack-item id
    /// counter, so every stack item a scenario creates is consistently
    /// renumbered.
    static STACK_ITEM_ID_OFFSET_V1: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// B21: stack-item ids never reach a tensor. Every S scenario, replayed with
/// every stack-item id renumbered, gives byte-identical tensors and pairing
/// at every visited decision.
#[test]
fn flat_v9_b21_stack_item_ids_never_reach_a_tensor() {
    let scenarios: [fn(PlayerId) -> RunV1; 4] = [
        tidebinder_key_v1,
        tidebinder_monolith_v1,
        tidebinder_departed_v1,
        tidebinder_reverted_copy_v1,
    ];
    for actor in SEATS {
        for scenario in scenarios {
            let base = scenario(actor);
            STACK_ITEM_ID_OFFSET_V1.with(|offset| offset.set(977));
            let shifted = scenario(actor);
            STACK_ITEM_ID_OFFSET_V1.with(|offset| offset.set(0));
            let digests = |run: &RunV1| {
                run.visits
                    .iter()
                    .map(|visit| (visit.seat, visit.menu.clone(), visit.digest.clone()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                digests(&base),
                digests(&shifted),
                "{}
{}",
                base.text(),
                shifted.text()
            );
        }
    }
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
