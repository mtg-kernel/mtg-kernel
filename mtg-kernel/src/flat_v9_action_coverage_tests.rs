//! FlatV9 action coverage for the Cube Gate 1 candidate: fail-before-fix
//! fixtures for the design note `FLAT-V9-ACTION-COVERAGE-DESIGN.md`
//! (families I, L, S, W and P).
//!
//! Every scenario plays real engine entries in a Cube engine-windows session
//! for both seats and records the FlatV9 outcome of each decision it visits:
//! the tensors and pairing, or the exact encoder or tensorizer refusal. The
//! tests assert the exact refusals the coverage gaps produce on the base of
//! this change. A fix flips exactly the listed refusals and must leave every
//! other visited decision encoding. The zero-instance controls pin a SHA-256
//! of every tensor and pairing they visit, so a fix that changes their bytes
//! fails them.
//!
//! Family P rows encode in Rust and not in the Python reference. Those cases
//! go through the Cube parity exporter (`super::cube_parity_case_v1`), and,
//! with the observation and menu of every refusal above, are written to
//! `MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT` when it is set. The Python half is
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
    /// For a refusal: the Cube extension guard text (stage 1) or the
    /// recording-only V4 input diagnosis (later stages).
    detail: String,
    digest: Option<String>,
    /// For a refusal: the label, outcome, observation (when it builds) and
    /// raw menu, for the Python reference.
    export: Option<serde_json::Value>,
}

/// A scenario's session and the decisions it visited.
struct RunV1 {
    label: String,
    actor: PlayerId,
    session: FastActorSessionV1,
    visits: Vec<VisitV1>,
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
        Self {
            label,
            actor,
            session,
            visits: Vec::new(),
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
        let (detail, export) = if outcome == OutcomeV1::Encodes {
            (String::new(), None)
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
        self.visits.push(VisitV1 {
            step: d.step,
            seat,
            menu: label,
            outcome,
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
            out += &format!(
                "  step {:>3} {:<8} {:<52} {}",
                visit.step, visit.seat, visit.menu, outcome
            );
            if !visit.detail.is_empty() {
                out += &format!(" | {}", visit.detail);
            }
            out += "\n";
        }
        out
    }

    /// Every refusal visited, as (seat, menu, outcome).
    fn refusals(&self) -> Vec<(&'static str, String, OutcomeV1)> {
        self.visits
            .iter()
            .filter(|visit| visit.outcome != OutcomeV1::Encodes)
            .map(|visit| (visit.seat, visit.menu.clone(), visit.outcome))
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
        self.visits.iter().filter_map(|visit| visit.export.clone())
    }
}

/// Prints every trace, then checks each run's refusals against `expected`.
fn assert_refusals_v1(runs: &[RunV1], expected: &[(&str, &str, OutcomeV1)]) {
    for run in runs {
        eprintln!("{}", run.text());
    }
    for run in runs {
        let actual = run.refusals();
        let actual: Vec<(&str, &str, OutcomeV1)> = actual
            .iter()
            .map(|(seat, menu, outcome)| (*seat, menu.as_str(), *outcome))
            .collect();
        assert_eq!(actual, expected, "{}", run.text());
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
fn flat_v9_coverage_i_flash_painter_refuses_the_interposed_color_menu() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                flash_painter_v1(actor, true),
                flash_painter_v1(actor, false),
            ]
        })
        .collect();
    assert_refusals_v1(
        &runs,
        &[(
            "actor",
            "choose_effect_option x5",
            action_v1(A::InvalidActionReference),
        )],
    );
}

#[test]
fn flat_v9_coverage_i_flash_image_painter_refuses_the_copy_and_color_menus() {
    let runs: Vec<_> = SEATS.into_iter().map(flash_image_painter_v1).collect();
    assert_refusals_v1(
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
fn flat_v9_coverage_i_miracle_reveal_under_brainstorm_refuses() {
    let hidden: Vec<_> = SEATS
        .into_iter()
        .map(|actor| brainstorm_miracle_v1(actor, false))
        .collect();
    assert_refusals_v1(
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
    assert_refusals_v1(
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
fn flat_v9_coverage_l_image_copy_of_a_legend_refuses_keep_one() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| [image_legend_v1(actor, true), image_legend_v1(actor, false)])
        .collect();
    assert_refusals_v1(
        &runs,
        &[(
            "actor",
            "choose_legend_permanent x2",
            action_v1(A::UnsupportedActionSemantic),
        )],
    );
}

#[test]
fn flat_v9_coverage_l_three_candidates_refuse_keep_one() {
    let runs: Vec<_> = SEATS.into_iter().map(two_images_legend_v1).collect();
    assert_refusals_v1(
        &runs,
        &[(
            "actor",
            "choose_legend_permanent x3",
            action_v1(A::UnsupportedActionSemantic),
        )],
    );
}

#[test]
fn flat_v9_coverage_l_both_players_groups_refuse_keep_one() {
    let runs: Vec<_> = SEATS.into_iter().map(show_and_tell_legends_v1).collect();
    assert_refusals_v1(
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
fn flat_v9_coverage_s_tidebinder_on_key_refuses_target_and_placed_trigger() {
    let runs: Vec<_> = SEATS.into_iter().map(tidebinder_key_v1).collect();
    assert_refusals_v1(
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
fn flat_v9_coverage_s_two_monolith_activations_refuse() {
    let runs: Vec<_> = SEATS.into_iter().map(tidebinder_monolith_v1).collect();
    assert_refusals_v1(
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
fn flat_v9_coverage_s_departed_target_refuses() {
    let runs: Vec<_> = SEATS.into_iter().map(tidebinder_departed_v1).collect();
    assert_refusals_v1(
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
fn flat_v9_coverage_w_witch_queued_and_pending_ward_refuse_both_views() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| [witch_bolt_v1(actor, true), witch_bolt_v1(actor, false)])
        .collect();
    let corrupt = action_v1(A::CorruptCurrentBinding);
    assert_refusals_v1(
        &runs,
        &[
            ("actor", "pass x1", corrupt),
            ("opponent", "pass x1", corrupt),
            ("actor", "choose_effect_boolean x2", corrupt),
        ],
    );
}

#[test]
fn flat_v9_coverage_w_witch_and_image_copy_refuse() {
    let runs: Vec<_> = SEATS.into_iter().map(witch_image_covenant_v1).collect();
    let corrupt = action_v1(A::CorruptCurrentBinding);
    let ward = [
        ("actor", "pass x1", corrupt),
        ("opponent", "pass x1", corrupt),
        ("actor", "choose_effect_boolean x2", corrupt),
    ];
    assert_refusals_v1(&runs, &[ward, ward].concat());
}

#[test]
fn flat_v9_coverage_w_witch_and_kappa_refuse() {
    let runs: Vec<_> = SEATS.into_iter().map(witch_kappa_covenant_v1).collect();
    let corrupt = action_v1(A::CorruptCurrentBinding);
    assert_refusals_v1(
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
            witch_bolt_v1(actor, true),
            witch_image_covenant_v1(actor),
            witch_kappa_covenant_v1(actor),
        ];
        for run in &runs {
            refused.extend(run.exports());
        }
    }
    if let Ok(path) = std::env::var("MTG_KERNEL_FLAT_V9_CUBE_COVERAGE_OUT") {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema": "flat-policy-v9-cube-coverage-cases-1",
                "feature_contract_digest": crate::native_flat_tensorizer_v9::FEATURE_CONTRACT_DIGEST_V9,
                "encoded": encoded,
                "refused": refused,
            }))
            .unwrap(),
        )
        .unwrap();
    }
}
