use super::*;
use crate::native_flat_tensorizer_v3::{encoded_decision_view_v3, NativeFlatDecisionTensorV3};
use crate::native_policy_train_step_v1::tests::{perturbed_model, real_map_training_tensor_v3};
use crate::native_policy_value_net_v1::ForwardActivationModeV1;

const VC: f32 = 0.75;
const LR: f32 = 0.00003;

struct Fixture {
    tensors: [NativeFlatDecisionTensorV3; 2],
    logits: [Vec<u32>; 2],
    values: [u32; 2],
}

impl Fixture {
    fn capture(model: &NativePolicyValueNetV1) -> Self {
        Self::capture_mode(model, ForwardActivationModeV1::LibmTanh)
    }

    /// Outputs recorded by the forward under `mode`; an update replays them
    /// under its own math.
    fn capture_mode(model: &NativePolicyValueNetV1, mode: ForwardActivationModeV1) -> Self {
        let first = real_map_training_tensor_v3();
        let mut second = first.clone();
        second.common.state[0] += 0.125;
        let tensors = [first, second];
        let outputs = tensors.each_ref().map(|tensor| {
            model
                .forward_feature_transfer_v3_mode(encoded_decision_view_v3(tensor), mode)
                .unwrap()
        });
        assert!(outputs.iter().all(|output| output.logits.len() >= 2));
        Self {
            tensors,
            logits: outputs
                .each_ref()
                .map(|output| output.logits.iter().map(|v| v.to_bits()).collect()),
            values: outputs.each_ref().map(|output| output.value.to_bits()),
        }
    }

    fn substeps(&self) -> [Vec<NativePolicySubstepV1<'_>>; 2] {
        let step = |tensor: usize, selected: usize| NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(encoded_decision_view_v3(
                &self.tensors[tensor],
            ))),
            selected_action_index: selected,
            expected_raw_action_logit_bits: self.logits[tensor].as_slice(),
            expected_value_bits: self.values[tensor],
        };
        [
            vec![step(0, 0), step(1, 1)],
            vec![step(1, self.logits[1].len() - 1)],
        ]
    }
}

fn groups<'a>(
    steps: &'a [Vec<NativePolicySubstepV1<'a>>; 2],
) -> [NativePolicyPhysicalDecisionV1<'a>; 2] {
    [
        NativePolicyPhysicalDecisionV1 {
            substeps: &steps[0],
            terminal_return: 1,
            baseline_bits: 0,
        },
        NativePolicyPhysicalDecisionV1 {
            substeps: &steps[1],
            terminal_return: -1,
            baseline_bits: 0,
        },
    ]
}

fn model() -> NativePolicyValueNetV1 {
    NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1()).unwrap()
}

fn state_bits(state: &NativePolicyValueTrainStateV1) -> (u64, u32, Vec<u32>) {
    let mut bits = Vec::new();
    state
        .model
        .visit_parameters_v1(|_, _, values| bits.extend(values.iter().map(|v| v.to_bits())));
    for values in state.first_moments.iter().chain(&state.second_moments) {
        bits.extend(values.iter().map(|v| v.to_bits()));
    }
    (state.adam_step, state.scorer_bias_anchor_bits, bits)
}

#[test]
fn exploration_zero_and_diagnostic_switch_preserve_complete_state() {
    let base = model();
    let fixture = Fixture::capture(&base);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let targets = [0.3, -0.2];
    let advantages = [0.15, -0.4];
    for beta in [0.0, 0.01] {
        let mut plain = NativePolicyValueTrainStateV1::new_v1(base.clone()).unwrap();
        let mut diagnostic = plain.clone();
        let (a, _) = plain
            .train_step_gae_recovery_v1(
                crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
                &groups,
                &targets,
                &advantages,
                VC,
                LR,
                beta,
                1,
                false,
            )
            .unwrap();
        let (b, report) = diagnostic
            .train_step_gae_recovery_v1(
                crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
                &groups,
                &targets,
                &advantages,
                VC,
                LR,
                beta,
                1,
                true,
            )
            .unwrap();
        assert_eq!(a.gradients, b.gradients);
        assert_eq!(a.scorer_bias_gauge, b.scorer_bias_gauge);
        assert_eq!(a.loss.to_bits(), b.loss.to_bits());
        assert_eq!(state_bits(&plain), state_bits(&diagnostic));
        assert_eq!(report["diagnostics"]["extra_backward_passes"], 2);
        assert_eq!(report["diagnostics"]["blocks"].as_array().unwrap().len(), 3);
        assert!(
            report["diagnostics"]["tanh"]["scorer"]["count"]
                .as_u64()
                .unwrap()
                > 0
        );
        if beta == 0.0 {
            let mut legacy = NativePolicyValueTrainStateV1::new_v1(base.clone()).unwrap();
            let c = legacy
                .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
                .unwrap();
            assert_eq!(a.gradients, c.gradients);
            assert_eq!(a.scorer_bias_gauge, c.scorer_bias_gauge);
            assert_eq!(a.loss.to_bits(), c.loss.to_bits());
            assert_eq!(state_bits(&plain), state_bits(&legacy));
            assert_eq!(
                plain.state_sha256_v1().unwrap(),
                legacy.state_sha256_v1().unwrap()
            );
        }
    }
}

#[test]
fn exploration_group_weighting_and_parameter_derivative() {
    let base = model();
    let fixture = Fixture::capture(&base);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let targets = [0.3, -0.2];
    let advantages = [0.15, -0.4];
    let beta = 0.01;
    let mut state = NativePolicyValueTrainStateV1::new_v1(base.clone()).unwrap();
    let (result, report) = state
        .train_step_gae_recovery_v1(
            crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
            &groups,
            &targets,
            &advantages,
            VC,
            LR,
            beta,
            1,
            false,
        )
        .unwrap();
    let regularizer = |model: &NativePolicyValueNetV1| -> f64 {
        groups
            .iter()
            .flat_map(|g| g.substeps)
            .map(|step| {
                let NativePolicyForwardInputV1::Encoded(view) = &step.forward else {
                    unreachable!()
                };
                exploration_v1::uniform_kl_v1(
                    &model.forward_feature_transfer_v3(**view).unwrap().logits,
                )
            })
            .sum::<f64>()
            / groups.len() as f64
    };
    assert_eq!(report["normalization_physical_groups"], 2.0);
    assert!((report["regularizer_sum"].as_f64().unwrap() - regularizer(&base) * 2.0).abs() < 1e-12);
    let epsilon = 0.002;
    for name in [
        "card_embedding.weight",
        "scorer.2.weight",
        "value_head.2.weight",
    ] {
        let gradient = result.gradients.iter().find(|p| p.name == name).unwrap();
        let (i, &analytic) = gradient
            .values
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap();
        let positive = perturbed_model(&base, name, i, epsilon);
        let negative = perturbed_model(&base, name, i, -epsilon);
        let loss = |model: &NativePolicyValueNetV1| {
            loss_oracle(model, &groups, &targets, &advantages)
                + f64::from(beta) * regularizer(model)
        };
        let numerical = (loss(&positive) - loss(&negative)) / (2.0 * f64::from(epsilon));
        assert!(
            (numerical - f64::from(analytic)).abs() < 0.003 + 0.03 * f64::from(analytic.abs()),
            "{name}: {numerical} vs {analytic}"
        );
    }
}

/// Each group here is its own single-decision episode. A one-decision
/// episode's GAE advantage/value_target reduce to today's v3 formula for
/// *any* gamma/lambda (`bootstrapped_advantage_v1`'s own goldens prove the
/// general case; this integration test proves the wiring around it): with
/// `value_targets[g] = terminal_return[g]` and `advantages[g] =
/// terminal_return[g] - value[g]`, `train_step_gae_feature_transfer_v3` must
/// reproduce `train_step_feature_transfer_v3` exactly, group by group,
/// gradient by gradient, state bit by state bit, across repeated updates.
#[test]
fn phase1_gae_single_decision_episodes_reproduce_legacy_v3_gradients_and_state() {
    let mut legacy = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let mut gae = legacy.clone();
    for _ in 0..2 {
        let fixture = Fixture::capture(legacy.model_v1());
        let steps = fixture.substeps();
        let groups = groups(&steps);
        let value_targets: Vec<f32> = groups
            .iter()
            .map(|group| f32::from(group.terminal_return))
            .collect();
        let advantages: Vec<f32> = groups
            .iter()
            .zip(&value_targets)
            .map(|(group, target)| target - f32::from_bits(group.substeps[0].expected_value_bits))
            .collect();
        let a = legacy
            .train_step_feature_transfer_v3(&groups, VC, LR)
            .unwrap();
        let b = gae
            .train_step_gae_feature_transfer_v3(&groups, &value_targets, &advantages, VC, LR)
            .unwrap();
        assert_eq!(a.policy_sum.to_bits(), b.policy_sum.to_bits());
        assert_eq!(a.value_sum.to_bits(), b.value_sum.to_bits());
        assert_eq!(a.loss.to_bits(), b.loss.to_bits());
        assert_eq!(a.selected_outputs, b.selected_outputs);
        assert_eq!(a.physical_terms, b.physical_terms);
        assert_eq!(a.gradients, b.gradients);
        assert_eq!(a.scorer_bias_gauge, b.scorer_bias_gauge);
        assert_eq!(state_bits(&legacy), state_bits(&gae));
        assert_eq!(
            legacy.state_sha256_v1().unwrap(),
            gae.state_sha256_v1().unwrap()
        );
    }
    assert_eq!(gae.adam_step_v1(), 2);
}

fn loss_oracle(
    model: &NativePolicyValueNetV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    value_targets: &[f32],
    advantages: &[f32],
) -> f64 {
    // Independent f64 log-softmax/reduction, mirroring `weighted_v3`'s own
    // `loss_oracle`, generalized from a fixed `terminal_return` target to an
    // arbitrary precomputed `value_target`, and divided by `group_count`
    // (this path's own denominator idiom, not a per-group weight).
    let group_count = groups.len() as f64;
    groups
        .iter()
        .zip(value_targets)
        .zip(advantages)
        .map(|((group, &value_target), &advantage)| {
            let mut joint = 0.0f64;
            let mut first_value = None;
            for substep in group.substeps {
                let NativePolicyForwardInputV1::Encoded(view) = &substep.forward else {
                    unreachable!()
                };
                let output = model.forward_feature_transfer_v3(**view).unwrap();
                first_value.get_or_insert(f64::from(output.value));
                let maximum = output
                    .logits
                    .iter()
                    .copied()
                    .map(f64::from)
                    .fold(f64::NEG_INFINITY, f64::max);
                let denominator: f64 = output
                    .logits
                    .iter()
                    .map(|&v| (f64::from(v) - maximum).exp())
                    .sum();
                joint += f64::from(output.logits[substep.selected_action_index])
                    - maximum
                    - denominator.ln();
            }
            let error = first_value.unwrap() - f64::from(value_target);
            (-f64::from(advantage) * joint + f64::from(VC) * error * error) / group_count
        })
        .sum()
}

/// Numeric-derivative (central differences) proof that the hand-written
/// backward in `train_step_gae_with_input_config_v1` matches its own
/// forward loss, for arbitrary (not v3-reducible) `value_targets`/
/// `advantages`, mirroring `weighted_v3`'s own central-difference test.
#[test]
fn phase1_gae_central_differences_freeze_advantage_and_use_first_value_only() {
    let model = model();
    let fixture = Fixture::capture(&model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    // Arbitrary, not-reducible-to-v3 targets/advantages: proves the general
    // shape, not just the single-decision-episode special case above.
    let value_targets = [0.3f32, -0.2f32];
    let advantages = [0.15f32, -0.4f32];
    let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    let result = state
        .train_step_gae_feature_transfer_v3(&groups, &value_targets, &advantages, VC, LR)
        .unwrap();
    let epsilon = 2e-3f32;
    for target in [
        "card_embedding.weight",
        "scorer.2.weight",
        "value_head.2.weight",
        "value_head.2.bias",
    ] {
        let gradient = result.gradients.iter().find(|p| p.name == target).unwrap();
        let (index, analytic) = gradient
            .values
            .iter()
            .copied()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap();
        assert!(analytic.abs() > 1e-7, "{target} has no derivative witness");
        let positive = perturbed_model(&model, target, index, epsilon);
        let negative = perturbed_model(&model, target, index, -epsilon);
        let numerical = (loss_oracle(&positive, &groups, &value_targets, &advantages)
            - loss_oracle(&negative, &groups, &value_targets, &advantages))
            / (2.0 * f64::from(epsilon));
        let tolerance = 3e-3 + 3e-2 * f64::from(analytic.abs());
        assert!(
            (numerical - f64::from(analytic)).abs() <= tolerance,
            "{target}[{index}]: numerical={numerical}, analytic={analytic}, tolerance={tolerance}"
        );
    }
    let first_error = f32::from_bits(fixture.values[0]) - value_targets[0];
    let second_error = f32::from_bits(fixture.values[1]) - value_targets[1];
    // `value_sum` itself is the raw, undivided accumulator: only `loss`
    // divides by `group_count` (`train_step_gae_with_input_config_v1`'s
    // `loss = (policy_sum + value_coefficient * value_sum) / group_count`).
    assert_eq!(
        result.value_sum.to_bits(),
        (first_error * first_error + second_error * second_error).to_bits()
    );
    assert_eq!(result.physical_terms[0].substep_count, 2);
}

#[test]
fn phase1_gae_invalid_inputs_reject_before_mutation() {
    let model = model();
    let fixture = Fixture::capture(&model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let before = model.clone();

    let mut empty_batch = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    assert!(matches!(
        empty_batch.train_step_gae_feature_transfer_v3(&[], &[], &[], VC, LR),
        Err(NativePolicyTrainErrorV1::EmptyBatch)
    ));

    let mut mismatched = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    assert!(matches!(
        mismatched.train_step_gae_feature_transfer_v3(&groups, &[0.0], &[0.0, 0.0], VC, LR),
        Err(NativePolicyTrainErrorV1::GaeGroupCountMismatch { .. })
    ));

    let mut non_finite = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    assert!(matches!(
        non_finite.train_step_gae_feature_transfer_v3(
            &groups,
            &[f32::NAN, 0.0],
            &[0.0, 0.0],
            VC,
            LR
        ),
        Err(NativePolicyTrainErrorV1::NonFinite {
            stage: "gae_value_target",
            ..
        })
    ));

    let mut baseline = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    let mut with_baseline = groups;
    with_baseline[0].baseline_bits = 1.0f32.to_bits();
    assert!(matches!(
        baseline.train_step_gae_feature_transfer_v3(
            &with_baseline,
            &[0.0, 0.0],
            &[0.0, 0.0],
            VC,
            LR
        ),
        Err(NativePolicyTrainErrorV1::BaselineUnsupportedBackend { group_index: 0 })
    ));

    assert_eq!(
        model.parameter_snapshot_v1(),
        before.parameter_snapshot_v1()
    );
}

fn line_b_target(fixture: &Fixture) -> crate::line_b_teacher_target_v1::LineBSoftmaxV1 {
    let logits: Vec<f64> = fixture.logits[1]
        .iter()
        .map(|bits| f64::from(f32::from_bits(*bits)))
        .collect();
    let returns: Vec<f64> = (0..logits.len()).map(|i| [1.0, 0.0, -1.0][i % 3]).collect();
    crate::line_b_teacher_target_v1::line_b_teacher_target_v1(&logits, &returns, 0.25).unwrap()
}

/// Two selected roots on tensor 1 (group 0 substep 1 and group 1 substep 0);
/// N = 2 whatever their availability.
fn line_b_input(
    direction: crate::line_b_teacher_target_v1::LineBDivergenceV1,
    coefficient: f64,
    targets: [Option<crate::line_b_teacher_target_v1::LineBSoftmaxV1>; 2],
) -> LineBAuxiliaryInputV1 {
    let [first, second] = targets;
    LineBAuxiliaryInputV1 {
        scheduled_count: None,
        direction,
        coefficient,
        roots: vec![
            LineBAuxiliaryRootV1 {
                group_index: 0,
                substep_index: 1,
                target: first,
            },
            LineBAuxiliaryRootV1 {
                group_index: 1,
                substep_index: 0,
                target: second,
            },
        ],
    }
}

const LINE_B_TARGETS: [f32; 2] = [0.3, -0.2];
const LINE_B_ADVANTAGES: [f32; 2] = [0.15, -0.4];

fn line_b_step(
    model: &NativePolicyValueNetV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    input: &LineBAuxiliaryInputV1,
) -> Result<
    (
        NativePolicyValueTrainStateV1,
        NativePolicyTrainStepResultV1,
        LineBAuxiliaryResultV1,
    ),
    NativePolicyTrainErrorV1,
> {
    let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    let config = state.model.feature_transfer_config_v3();
    let (result, auxiliary) = state.train_step_gae_line_b_v1(
        groups,
        &LINE_B_TARGETS,
        &LINE_B_ADVANTAGES,
        VC,
        LR,
        None,
        config,
        input,
    )?;
    Ok((state, result, auxiliary))
}

/// Line (b) with every selected root censored, or with c = 0, is the
/// ordinary GAE update bit for bit (result, gauge record and state).
#[test]
fn line_b_censored_roots_and_zero_coefficient_leave_the_gae_update_unchanged() {
    use crate::line_b_teacher_target_v1::LineBDivergenceV1;
    let model = model();
    let fixture = Fixture::capture(&model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let mut ordinary = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    let expected = ordinary
        .train_step_gae_feature_transfer_v3(&groups, &LINE_B_TARGETS, &LINE_B_ADVANTAGES, VC, LR)
        .unwrap();
    for input in [
        line_b_input(LineBDivergenceV1::Reverse, 0.1, [None, None]),
        line_b_input(
            LineBDivergenceV1::Forward,
            0.0,
            [Some(line_b_target(&fixture)), None],
        ),
    ] {
        let (state, result, auxiliary) = line_b_step(&model, &groups, &input).unwrap();
        assert_eq!(result.gradients, expected.gradients);
        assert_eq!(result.scorer_bias_gauge, expected.scorer_bias_gauge);
        assert_eq!(state_bits(&state), state_bits(&ordinary));
        assert_eq!(auxiliary.auxiliary_head_l2, 0.0);
        assert_eq!(auxiliary.auxiliary_loss, 0.0);
        assert!(auxiliary.ordinary_head_l2 > 0.0);
    }
}

/// The auxiliary gradient (combined minus ordinary) matches central
/// differences of (c/N) KL computed from the model's own forward, for both
/// directions, through the scorer, the trunk and the embeddings; a censored
/// root stays in N; the gauge passes with the auxiliary term present.
#[test]
fn line_b_auxiliary_gradients_match_central_differences_in_both_directions() {
    use crate::line_b_teacher_target_v1::{line_b_divergence_v1, LineBDivergenceV1};
    let model = model();
    let fixture = Fixture::capture(&model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let target = line_b_target(&fixture);
    let mut ordinary = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    let base = ordinary
        .train_step_gae_feature_transfer_v3(&groups, &LINE_B_TARGETS, &LINE_B_ADVANTAGES, VC, LR)
        .unwrap();
    let mut norms = Vec::new();
    for direction in [LineBDivergenceV1::Reverse, LineBDivergenceV1::Forward] {
        let input = line_b_input(direction, 1.0, [Some(target.clone()), None]);
        let (_, result, auxiliary) = line_b_step(&model, &groups, &input).unwrap();
        assert!(auxiliary.divergences_before[0].is_some());
        assert!(auxiliary.divergences_before[1].is_none());
        assert!(auxiliary.auxiliary_head_l2 > 0.0);
        norms.push(auxiliary.auxiliary_head_l2);
        let oracle = |model: &NativePolicyValueNetV1| {
            let NativePolicyForwardInputV1::Encoded(view) = &groups[0].substeps[1].forward else {
                unreachable!()
            };
            let output = model.forward_feature_transfer_v3(**view).unwrap();
            let logits: Vec<f64> = output.logits.iter().map(|&v| f64::from(v)).collect();
            // c / N with c = 1 and N = 2 (the censored root counts).
            0.5 * line_b_divergence_v1(direction, &logits, &target)
                .unwrap()
                .divergence
        };
        let before = oracle(&model);
        assert_eq!(auxiliary.auxiliary_loss.to_bits(), before.to_bits());
        let epsilon = 2e-3f32;
        for name in [
            "scorer.2.weight",
            "scorer.0.weight",
            "card_embedding.weight",
        ] {
            let combined = result.gradients.iter().find(|p| p.name == name).unwrap();
            let plain = base.gradients.iter().find(|p| p.name == name).unwrap();
            let extra: Vec<f32> = combined
                .values
                .iter()
                .zip(&plain.values)
                .map(|(a, b)| a - b)
                .collect();
            let (index, analytic) = extra
                .iter()
                .copied()
                .enumerate()
                .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                .unwrap();
            assert!(
                analytic.abs() > 1e-7,
                "{name} has no auxiliary derivative witness"
            );
            let numerical = (oracle(&perturbed_model(&model, name, index, epsilon))
                - oracle(&perturbed_model(&model, name, index, -epsilon)))
                / (2.0 * f64::from(epsilon));
            let tolerance = 3e-3 + 3e-2 * f64::from(analytic.abs());
            assert!(
                (numerical - f64::from(analytic)).abs() <= tolerance,
                "{direction:?} {name}[{index}]: numerical={numerical}, analytic={analytic}"
            );
        }
        assert!(auxiliary.auxiliary_bias_residual.abs() < 1e-5);
        assert!(
            result.scorer_bias_gauge.substep_bounds.len()
                > base.scorer_bias_gauge.substep_bounds.len()
        );
    }
    assert_ne!(norms[0], norms[1], "the two directions must differ");
}

#[test]
fn line_b_invalid_auxiliary_inputs_reject_before_mutation() {
    use crate::line_b_teacher_target_v1::LineBDivergenceV1;
    let model = model();
    let fixture = Fixture::capture(&model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let target = line_b_target(&fixture);
    let wide = {
        let mut logits: Vec<f64> = fixture.logits[1]
            .iter()
            .map(|bits| f64::from(f32::from_bits(*bits)))
            .collect();
        logits.push(0.0);
        let returns = vec![0.0; logits.len()];
        crate::line_b_teacher_target_v1::line_b_teacher_target_v1(&logits, &returns, 0.25).unwrap()
    };
    let mut duplicate = line_b_input(
        LineBDivergenceV1::Reverse,
        0.1,
        [Some(target.clone()), None],
    );
    duplicate.roots[1].group_index = 0;
    duplicate.roots[1].substep_index = 1;
    let mut outside = line_b_input(LineBDivergenceV1::Reverse, 0.1, [None, None]);
    outside.roots[1].group_index = 7;
    let cases = [
        (
            LineBAuxiliaryInputV1 {
                scheduled_count: None,
                direction: LineBDivergenceV1::Reverse,
                coefficient: 0.1,
                roots: Vec::new(),
            },
            "line-b-auxiliary-no-roots",
        ),
        (
            line_b_input(LineBDivergenceV1::Reverse, -0.1, [None, None]),
            "line-b-auxiliary-coefficient",
        ),
        (
            line_b_input(LineBDivergenceV1::Reverse, f64::NAN, [None, None]),
            "line-b-auxiliary-coefficient",
        ),
        (duplicate, "line-b-auxiliary-duplicate-root"),
        (outside, "line-b-auxiliary-root-outside-batch"),
        (
            line_b_input(LineBDivergenceV1::Forward, 0.1, [Some(wide), None]),
            "line-b-auxiliary-divergence",
        ),
    ];
    let initial = state_bits(&NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap());
    for (input, code) in cases {
        let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let config = state.model.feature_transfer_config_v3();
        let error = state
            .train_step_gae_line_b_v1(
                &groups,
                &LINE_B_TARGETS,
                &LINE_B_ADVANTAGES,
                VC,
                LR,
                None,
                config,
                &input,
            )
            .unwrap_err();
        assert_eq!(error, NativePolicyTrainErrorV1::LineBAuxiliary { code });
        assert_eq!(state_bits(&state), initial, "{code}");
    }
}

/// CODEX 11:23 item 6, the permuted-target control (offline): available
/// roots of equal menu width rotate their targets across roots, a width with
/// one available root rotates its own action coordinates, censored roots stay
/// censored, and on a nondegenerate fixture (two roots with different logits
/// and different targets) the auxiliary gradient responds to target identity.
#[test]
fn line_b_permuted_targets_rotate_and_move_the_auxiliary_gradient() {
    use crate::line_b_teacher_target_v1::{line_b_teacher_target_v1, LineBDivergenceV1};
    let model = model();
    let fixture = Fixture::capture(&model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let target = |tensor: usize, pattern: [f64; 3]| {
        let logits: Vec<f64> = fixture.logits[tensor]
            .iter()
            .map(|bits| f64::from(f32::from_bits(*bits)))
            .collect();
        let returns: Vec<f64> = (0..logits.len()).map(|i| pattern[i % 3]).collect();
        line_b_teacher_target_v1(&logits, &returns, 0.25).unwrap()
    };
    let (a, b) = (target(0, [1.0, 0.0, -1.0]), target(1, [-1.0, 1.0, 0.0]));
    assert_eq!(a.log_probabilities.len(), b.log_probabilities.len());
    let root = |group_index: usize, target| LineBAuxiliaryRootV1 {
        group_index,
        substep_index: 0,
        target,
    };
    let input = LineBAuxiliaryInputV1 {
        scheduled_count: None,
        direction: LineBDivergenceV1::Reverse,
        coefficient: 1.0,
        roots: vec![root(0, Some(a.clone())), root(1, Some(b.clone()))],
    };
    let (permuted, kinds) = line_b_permuted_input_v1(&input);
    assert_eq!(kinds, vec![Some(LineBPermutationKindV1::AcrossRoot); 2]);
    assert_eq!(permuted.roots[0].target.as_ref(), Some(&b));
    assert_eq!(permuted.roots[1].target.as_ref(), Some(&a));
    let single = LineBAuxiliaryInputV1 {
        scheduled_count: None,
        direction: LineBDivergenceV1::Forward,
        coefficient: 1.0,
        roots: vec![root(0, Some(a.clone())), root(1, None)],
    };
    let (within, kinds) = line_b_permuted_input_v1(&single);
    assert_eq!(kinds, vec![Some(LineBPermutationKindV1::WithinRoot), None]);
    assert!(within.roots[1].target.is_none());
    let rotated = within.roots[0].target.as_ref().unwrap();
    let width = a.log_probabilities.len();
    for action in 0..width {
        let source = (action + 1) % width;
        assert_eq!(
            rotated.log_probabilities[action].to_bits(),
            a.log_probabilities[source].to_bits()
        );
        assert_eq!(
            rotated.probabilities[action].to_bits(),
            a.probabilities[source].to_bits()
        );
    }
    let gradients = |input: &LineBAuxiliaryInputV1| {
        let (_, result, auxiliary) = line_b_step(&model, &groups, input).unwrap();
        (result.gradients, auxiliary.auxiliary_loss)
    };
    let (original, original_loss) = gradients(&input);
    let (control, control_loss) = gradients(&permuted);
    assert_ne!(original_loss.to_bits(), control_loss.to_bits());
    assert_ne!(
        original, control,
        "the auxiliary term must respond to target identity"
    );
    let (_, within_loss) = gradients(&within);
    let (_, single_loss) = gradients(&single);
    assert_ne!(within_loss.to_bits(), single_loss.to_bits());
}

#[test]
fn gae_profile_preserves_complete_update_and_records_actual_phases() {
    use crate::native_training_phase_diagnostic_v1::NativeTrainingPhaseProfileV1;
    let base = model();
    let fixture = Fixture::capture(&base);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let mut ordinary = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    let mut profiled = ordinary.clone();
    let expected = ordinary
        .train_step_gae_feature_transfer_v3(&groups, &[0.3, -0.2], &[0.15, -0.4], VC, LR)
        .unwrap();
    let mut profile = NativeTrainingPhaseProfileV1::default();
    let actual = profiled
        .train_step_gae_feature_transfer_profiled_v1(
            crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
            &groups,
            &[0.3, -0.2],
            &[0.15, -0.4],
            VC,
            LR,
            None,
            1,
            &mut NativeTrainingPhaseRecorderV1::enabled_v1(&mut profile),
        )
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(state_bits(&profiled), state_bits(&ordinary));
    assert_eq!(
        profile
            .records_v1()
            .iter()
            .map(|r| r.phase)
            .collect::<Vec<_>>(),
        vec![
            NativeTrainingPhaseV1::SetupValidation,
            NativeTrainingPhaseV1::ForwardLoss,
            NativeTrainingPhaseV1::BackwardGauge,
            NativeTrainingPhaseV1::AdamMath,
            NativeTrainingPhaseV1::FinalizationCloning,
        ]
    );
}

/// Groups of one to three substeps over the fixture's two tensors, each with
/// its own selected action, so any reordering of forward tapes would change
/// the update.
fn many_substeps(fixture: &Fixture, group_count: usize) -> Vec<Vec<NativePolicySubstepV1<'_>>> {
    (0..group_count)
        .map(|group| {
            (0..1 + group % 3)
                .map(|substep| {
                    let tensor = (group + substep) % 2;
                    NativePolicySubstepV1 {
                        forward: NativePolicyForwardInputV1::Encoded(Box::new(
                            encoded_decision_view_v3(&fixture.tensors[tensor]),
                        )),
                        selected_action_index: (group * 7 + substep) % fixture.logits[tensor].len(),
                        expected_raw_action_logit_bits: fixture.logits[tensor].as_slice(),
                        expected_value_bits: fixture.values[tensor],
                    }
                })
                .collect()
        })
        .collect()
}

fn physical_groups<'a>(
    steps: &'a [Vec<NativePolicySubstepV1<'a>>],
) -> Vec<NativePolicyPhysicalDecisionV1<'a>> {
    steps
        .iter()
        .enumerate()
        .map(|(group, substeps)| NativePolicyPhysicalDecisionV1 {
            substeps,
            terminal_return: [1, -1, 0][group % 3],
            baseline_bits: 0,
        })
        .collect()
}

fn profiled_step(
    state: &mut NativePolicyValueTrainStateV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    forward_workers: usize,
) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
    let targets = (0..groups.len())
        .map(|g| 0.25 - 0.01 * g as f32)
        .collect::<Vec<_>>();
    let advantages = (0..groups.len())
        .map(|g| if g % 2 == 0 { 0.5 } else { -0.375 } / (1.0 + g as f32))
        .collect::<Vec<_>>();
    state.train_step_gae_feature_transfer_profiled_v1(
        crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
        groups,
        &targets,
        &advantages,
        VC,
        LR,
        None,
        forward_workers,
        &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
    )
}

#[test]
fn parallel_forward_tapes_preserve_the_complete_update() {
    let base = model();
    let fixture = Fixture::capture(&base);
    // 99 substeps: three forward workers of 33.
    let steps = many_substeps(&fixture, 50);
    let groups = physical_groups(&steps);
    let substeps = steps.iter().map(Vec::len).sum::<usize>() as u64;
    let mut inline = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    let mut parallel = inline.clone();
    let calls = forward_with_tape_call_count_for_test_v1();
    let expected = profiled_step(&mut inline, &groups, 1).unwrap();
    assert_eq!(forward_with_tape_call_count_for_test_v1() - calls, substeps);
    let calls = forward_with_tape_call_count_for_test_v1();
    let actual = profiled_step(&mut parallel, &groups, 4).unwrap();
    assert_eq!(forward_with_tape_call_count_for_test_v1() - calls, substeps);
    assert_eq!(actual, expected);
    assert_eq!(state_bits(&parallel), state_bits(&inline));
    // A second step from the updated states, with outputs recorded by the
    // updated model, stays identical too.
    let fixture = Fixture::capture(&inline.model);
    let steps = many_substeps(&fixture, 50);
    let groups = physical_groups(&steps);
    assert_eq!(
        profiled_step(&mut parallel, &groups, 3).unwrap(),
        profiled_step(&mut inline, &groups, 1).unwrap()
    );
    assert_eq!(state_bits(&parallel), state_bits(&inline));
}

#[test]
fn parallel_forward_tapes_report_the_first_failure_in_order() {
    let base = model();
    let fixture = Fixture::capture(&base);
    let mut wrong = fixture.logits[0].clone();
    wrong[0] ^= 1;
    let mut steps = many_substeps(&fixture, 50);
    // Both are recomputed before the loop reaches either; the earlier one wins.
    for (group, substep) in [(44, 1), (41, 0)] {
        steps[group][substep].expected_raw_action_logit_bits = &wrong;
        steps[group][substep].forward = NativePolicyForwardInputV1::Encoded(Box::new(
            encoded_decision_view_v3(&fixture.tensors[0]),
        ));
    }
    let groups = physical_groups(&steps);
    let mut inline = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    let mut parallel = inline.clone();
    let expected = profiled_step(&mut inline, &groups, 1).unwrap_err();
    let actual = profiled_step(&mut parallel, &groups, 4).unwrap_err();
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    assert!(format!("{expected:?}").contains("41"), "{expected:?}");
    assert_eq!(state_bits(&parallel), state_bits(&inline));
}

fn gradient_bits(result: &NativePolicyTrainStepResultV1) -> Vec<u32> {
    result
        .gradients
        .iter()
        .flat_map(|gradient| gradient.values.iter().map(|value| value.to_bits()))
        .collect()
}

#[test]
fn exact_parallel_backward_preserves_every_bit() {
    use crate::native_policy_train_step_v1::accumulate_transposed_v1::with_reference_sequential_backward_for_test_v1 as with_reference;
    use crate::native_policy_train_step_v1::exact_parallel_backward_v1::{
        with_exact_backward_hooks_for_test_v1 as with_hooks, ExactBackwardHooksForTestV1,
    };
    let base = model();
    let fixture = Fixture::capture(&base);
    // 399 substeps: up to twelve backward workers of 32.
    let steps = many_substeps(&fixture, 200);
    let batch = physical_groups(&steps);
    let start = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    let mut sequential = start.clone();
    // The reference's loops, not the sequential backward's transposed
    // kernels (`the_sequential_backward_keeps_the_reference_bits`).
    let (expected, runs) = with_hooks(ExactBackwardHooksForTestV1::NONE, || {
        with_reference(|| profiled_step(&mut sequential, &batch, 1).unwrap())
    });
    assert_eq!(runs, 0);
    let touched = expected
        .gradients
        .iter()
        .filter(|gradient| gradient.values.iter().any(|value| *value != 0.0))
        .map(|gradient| gradient.name)
        .collect::<Vec<_>>();
    for name in [
        "card_embedding.weight",
        "edge_encoder.0.weight",
        "action_ref_encoder.0.weight",
        "scorer.2.weight",
        "value_head.2.bias",
    ] {
        assert!(touched.contains(&name), "{name} untouched: {touched:?}");
    }
    // Uneven blocks of 37 substeps, one block of all 399, and more workers
    // than this machine has cores.
    for (block_substeps, workers) in [(Some(37), 2), (Some(37), 3), (None, 4), (Some(64), 8)] {
        let hooks = ExactBackwardHooksForTestV1 {
            block_substeps,
            ..ExactBackwardHooksForTestV1::NONE
        };
        let mut parallel = start.clone();
        let (actual, runs) = with_hooks(hooks, || {
            profiled_step(&mut parallel, &batch, workers).unwrap()
        });
        assert_eq!(runs, 1, "{block_substeps:?} {workers}");
        assert_eq!(gradient_bits(&actual), gradient_bits(&expected));
        // Debug prints every float, the gauge's f64 sums included, in
        // shortest round-trip form, so equal text is equal bits.
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        assert_eq!(state_bits(&parallel), state_bits(&sequential));
    }
    // Too few substeps to share keeps the sequential loop.
    let few = fixture.substeps();
    let few = groups(&few);
    let (_, runs) = with_hooks(ExactBackwardHooksForTestV1::NONE, || {
        profiled_step(&mut start.clone(), &few, 4).unwrap()
    });
    assert_eq!(runs, 0);
}

/// The sequential backward accumulates hidden-width gradients transposed
/// and passes over zero inputs (`AccumulateTransposedV1`). It gives the
/// gradients, the telemetry and the state of the reference's loops bit for
/// bit, over 399 substeps and with the recovery regularizer.
#[test]
fn the_sequential_backward_keeps_the_reference_bits() {
    use crate::native_policy_train_step_v1::accumulate_transposed_v1::{
        transposed_layers_for_test_v1 as transposed_layers,
        with_reference_sequential_backward_for_test_v1 as with_reference,
    };
    let base = model();
    let fixture = Fixture::capture(&base);
    let steps = many_substeps(&fixture, 200);
    let batch = physical_groups(&steps);
    let start = NativePolicyValueTrainStateV1::new_v1(base).unwrap();

    let before = transposed_layers();
    let mut reference = start.clone();
    let expected = with_reference(|| profiled_step(&mut reference, &batch, 1).unwrap());
    assert_eq!(transposed_layers(), before);
    let mut transposed = start.clone();
    let actual = profiled_step(&mut transposed, &batch, 1).unwrap();
    let (layers, passing) = transposed_layers();
    // Each substep has ten hidden-width layers at least: the scorer's, the
    // value head's and two in each of four encoders.
    assert!(layers - before.0 >= 399 * 10, "{}", layers - before.0);
    #[cfg(target_arch = "x86_64")]
    assert_eq!(passing - before.1, layers - before.0);
    assert_eq!(gradient_bits(&actual), gradient_bits(&expected));
    // Debug prints every float in shortest round-trip form, so equal text
    // is equal bits.
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    assert_eq!(state_bits(&transposed), state_bits(&reference));

    // The recovery regularizer always takes this backward.
    let few = fixture.substeps();
    let few = groups(&few);
    let recovery = |state: &mut NativePolicyValueTrainStateV1| {
        state
            .train_step_gae_recovery_v1(
                crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
                &few,
                &[0.3, -0.2],
                &[0.15, -0.4],
                VC,
                LR,
                0.01,
                1,
                false,
            )
            .unwrap()
    };
    let mut reference = start.clone();
    let (expected, _) = with_reference(|| recovery(&mut reference));
    let before = transposed_layers();
    let mut transposed = start.clone();
    let (actual, _) = recovery(&mut transposed);
    assert!(transposed_layers().0 > before.0);
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    assert_eq!(state_bits(&transposed), state_bits(&reference));
}

/// Under the portable math (B5) the update replays outputs recorded by the
/// portable forward, keeps every bit across forward and backward workers,
/// and trains other bits than the platform math. The recovery loss, which it
/// does not cover, refuses before any change.
#[test]
fn portable_math_replays_its_own_forward_and_keeps_worker_parity() {
    use crate::native_policy_train_step_v1::exact_parallel_backward_v1::{
        with_exact_backward_hooks_for_test_v1 as with_hooks, ExactBackwardHooksForTestV1,
    };
    let base = model();
    let fixture = Fixture::capture_mode(&base, ForwardActivationModeV1::KernelDeterministicTanh);
    let steps = many_substeps(&fixture, 200);
    let batch = physical_groups(&steps);
    let mut start = NativePolicyValueTrainStateV1::new_v1(base.clone()).unwrap();
    start.set_training_math_v1(TrainingMathV1::PortableV1);
    let mut sequential = start.clone();
    let (expected, runs) = with_hooks(ExactBackwardHooksForTestV1::NONE, || {
        profiled_step(&mut sequential, &batch, 1).unwrap()
    });
    assert_eq!(runs, 0);
    for (block_substeps, workers) in [(None, 4), (Some(37), 3)] {
        let hooks = ExactBackwardHooksForTestV1 {
            block_substeps,
            ..ExactBackwardHooksForTestV1::NONE
        };
        let mut parallel = start.clone();
        let (actual, runs) = with_hooks(hooks, || {
            profiled_step(&mut parallel, &batch, workers).unwrap()
        });
        assert_eq!(runs, 1, "{block_substeps:?} {workers}");
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        assert_eq!(state_bits(&parallel), state_bits(&sequential));
    }
    let platform = Fixture::capture(&base);
    let platform_steps = many_substeps(&platform, 200);
    let mut libm = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    profiled_step(&mut libm, &physical_groups(&platform_steps), 1).unwrap();
    assert_ne!(state_bits(&libm), state_bits(&sequential));
    let mut recovery = start.clone();
    let targets = vec![0.25; batch.len()];
    let advantages = vec![0.5; batch.len()];
    let error = recovery
        .train_step_gae_recovery_v1(
            crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
            &batch,
            &targets,
            &advantages,
            VC,
            LR,
            0.01,
            1,
            false,
        )
        .unwrap_err();
    assert_eq!(
        error,
        NativePolicyTrainErrorV1::PortableMathUnsupported {
            path: "recovery loss"
        }
    );
    assert_eq!(state_bits(&recovery), state_bits(&start));
}

#[test]
fn exact_parallel_backward_reports_the_first_failure_in_visiting_order() {
    use crate::native_policy_train_step_v1::exact_parallel_backward_v1::{
        with_exact_backward_hooks_for_test_v1 as with_hooks, ExactBackwardHooksForTestV1,
    };
    let base = model();
    let fixture = Fixture::capture(&base);
    let steps = many_substeps(&fixture, 200);
    let groups = physical_groups(&steps);
    let start = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    let failure = |gauge_error_at, backward_error_at, backward_panic_at| {
        let hooks = ExactBackwardHooksForTestV1 {
            block_substeps: Some(37),
            gauge_error_at,
            backward_error_at,
            backward_panic_at,
        };
        let mut state = start.clone();
        let (result, runs) = with_hooks(hooks, || profiled_step(&mut state, &groups, 4));
        assert_eq!(runs, 1);
        assert_eq!(state_bits(&state), state_bits(&start));
        format!("{:?}", result.unwrap_err())
    };
    let backward = |index: usize| {
        format!(
            "{:?}",
            NativePolicyTrainErrorV1::NonFinite {
                stage: "injected_exact_backward",
                index,
            }
        )
    };
    let gauge = format!("{:?}", NativePolicyTrainErrorV1::GaugeBoundOverflow);
    // The earlier substep wins, in its own block or an earlier one.
    assert_eq!(failure(None, Some(300), None), backward(300));
    assert_eq!(failure(Some(301), Some(300), None), backward(300));
    assert_eq!(failure(Some(299), Some(300), None), gauge);
    assert_eq!(failure(Some(40), None, None), gauge);
    // A substep's gauge observation comes before its backward.
    assert_eq!(failure(Some(300), Some(300), None), gauge);
    // A panic resumes on the caller when it comes first, and not otherwise.
    let panic = std::panic::catch_unwind(AssertUnwindSafe(|| failure(None, Some(300), Some(100))))
        .unwrap_err();
    assert_eq!(
        panic.downcast_ref::<String>().map(String::as_str),
        Some("injected exact backward panic at substep 100")
    );
    assert_eq!(failure(None, Some(100), Some(300)), backward(100));
}

#[test]
fn e_supported_ce_is_policy_only_combines_once_and_replays() {
    use crate::native_policy_train_step_v1::{ESupportedPolicyInputV1, ESupportedPolicyRowV1};
    use crate::sideboard_play_policy_v1::FreshLineageGenerationV1;
    let mut base = NativePolicyValueTrainStateV1::new_v1(perturbed_model(
        &model(),
        "scorer.0.weight",
        0,
        0.05,
    ))
    .unwrap();
    let fixture = Fixture::capture(base.model_v1());
    let steps = fixture.substeps();
    let batch = groups(&steps);
    base.train_step_gae_feature_transfer_v3(&batch, &[0.3, -0.2], &[0.15, -0.4], VC, LR)
        .unwrap();
    let fixture = Fixture::capture(base.model_v1());
    let steps = fixture.substeps();
    let batch = groups(&steps);
    let input = |treatment, scheduled, valid| ESupportedPolicyInputV1 {
        scheduled,
        treatment,
        rows: if valid {
            vec![ESupportedPolicyRowV1 {
                group_index: 0,
                substep_index: 1,
                legal_width: fixture.logits[1].len(),
                target_index: 0,
            }]
        } else {
            vec![]
        },
    };
    let mut ordinary = base.clone();
    let reference = ordinary
        .train_step_gae_feature_transfer_v3(&batch, &[0.3, -0.2], &[0.15, -0.4], VC, LR)
        .unwrap();
    for (treatment, scheduled, valid) in [(false, 1, true), (true, 0, false), (true, 1, false)] {
        let mut state = base.clone();
        let (result, report) = state
            .train_step_gae_e_supported_v1(
                FreshLineageGenerationV1::V3,
                &batch,
                &[0.3, -0.2],
                &[0.15, -0.4],
                VC,
                LR,
                None,
                &input(treatment, scheduled, valid),
            )
            .unwrap();
        assert_eq!(result.gradients, reference.gradients);
        assert!(report.is_none());
        assert_eq!(state_bits(&state), state_bits(&ordinary));
    }
    let run = || {
        let mut state = base.clone();
        let (result, report) = state
            .train_step_gae_e_supported_v1(
                FreshLineageGenerationV1::V3,
                &batch,
                &[0.3, -0.2],
                &[0.15, -0.4],
                VC,
                LR,
                None,
                &input(true, 2, true),
            )
            .unwrap();
        assert_eq!(state.adam_step_v1(), 2);
        assert!(result.loss.is_finite());
        let report = report.unwrap();
        assert_eq!(report["gradient_components"]["value"]["auxiliary_l2"], 0.0);
        assert!(
            report["gradient_components"]["policy"]["auxiliary_l2"]
                .as_f64()
                .unwrap()
                > 0.0
        );
        assert!(
            report["gradient_components"]["shared"]["auxiliary_l2"]
                .as_f64()
                .unwrap()
                > 0.0
        );
        for (actual, expected) in result.gradients.iter().zip(&reference.gradients) {
            if actual.name.starts_with("value_head.") {
                assert_eq!(actual.values, expected.values);
            }
        }
        // Verify the actual full Adam update from inherited moments and combined gradients.
        let before = base.snapshot_v1().unwrap();
        let gradients: Vec<_> = result.gradients.iter().map(|p| p.values.clone()).collect();
        let (mut parameters, mut first, mut second) = adam_update(
            &before.parameters,
            &gradients,
            &base.first_moments,
            &base.second_moments,
            2,
            LR,
            base.training_math,
        )
        .unwrap();
        parameters[SCORER_SECOND_BIAS].values[0] = f32::from_bits(before.scorer_bias_anchor_bits);
        first[SCORER_SECOND_BIAS][0] = 0.0;
        second[SCORER_SECOND_BIAS][0] = 0.0;
        let after = state.snapshot_v1().unwrap();
        assert_eq!(after.parameters, parameters);
        assert_eq!(state.first_moments, first);
        assert_eq!(state.second_moments, second);
        (
            state.snapshot_v1().unwrap().state_sha256_v1().unwrap(),
            report,
        )
    };
    assert_eq!(run(), run());
    let mut invalid = base.clone();
    let mut input = input(true, 1, true);
    input.rows[0].target_index = usize::MAX;
    assert!(invalid
        .train_step_gae_e_supported_v1(
            FreshLineageGenerationV1::V3,
            &batch,
            &[0.3, -0.2],
            &[0.15, -0.4],
            VC,
            LR,
            None,
            &input
        )
        .is_err());
    assert_eq!(state_bits(&invalid), state_bits(&base));
}

#[test]
fn input_major_forward_preserves_every_tape_bit() {
    let base = model();
    let config = base.feature_transfer_config_v3();
    // Weights unlike the fixture's: every value moved by its own small offset.
    let mut parameters = base.parameter_snapshot_v1();
    let mut seed = 0x2545_f491_u32;
    for parameter in &mut parameters {
        for value in &mut parameter.values {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *value += ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.25;
        }
    }
    let input_major = InputMajorWeightsV1::of_v1(&parameters);
    // Every [hidden, input] weight but the card embedding: both layers of the
    // six encoders, and the first layers of the scorer and the value head.
    assert_eq!(input_major.weights.iter().flatten().count(), 14);
    let first = real_map_training_tensor_v3();
    let mut second = first.clone();
    second.common.state[0] += 0.125;
    let mut third = first.clone();
    for value in third.common.action_features.iter_mut().step_by(7) {
        *value = -*value - 0.5;
    }
    let bits = |tape: &DecisionTapeV1| {
        tape.f32_arena
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>()
    };
    for tensor in [&first, &second, &third] {
        let encoded = encoded_decision_view_v3(tensor);
        let expected =
            forward_with_tape(&parameters, config, encoded, TrainingMathV1::PlatformLibm).unwrap();
        let actual = forward_with_tape_input_major_v1(
            &parameters,
            Some(&input_major),
            config,
            encoded,
            TrainingMathV1::PlatformLibm,
        )
        .unwrap();
        assert_eq!(bits(&actual), bits(&expected));
        assert_eq!(actual.usize_arena, expected.usize_arena);
    }
}

/// TP1 Stage B: off-batch rows give the complete update (result, gauge
/// record, auxiliary telemetry and state) bit for bit that the same rows
/// give as in-batch line (b) roots: they add only their auxiliary term and
/// leave GAE's own terms and group mean alone.
#[test]
fn gae_with_external_rows_equals_gae_with_the_same_in_batch_roots() {
    use crate::line_b_teacher_target_v1::LineBDivergenceV1;
    let model = model();
    let fixture = Fixture::capture(&model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let target = line_b_target(&fixture);
    let input = line_b_input(
        LineBDivergenceV1::Forward,
        0.7,
        [Some(target.clone()), Some(target.clone())],
    );
    let (in_batch_state, in_batch, in_batch_auxiliary) =
        line_b_step(&model, &groups, &input).unwrap();
    let external = archive_distillation_v1::ExternalAuxiliaryInputV1 {
        direction: LineBDivergenceV1::Forward,
        coefficient: 0.7,
        denominator: 2,
        cap: None,
        step_telemetry: false,
        policy_mask: Vec::new(),
        rows: (0..2)
            .map(|_| archive_distillation_v1::ExternalAuxiliaryRowV1 {
                encoded: encoded_decision_view_v3(&fixture.tensors[1]),
                target: &target,
            })
            .collect(),
    };
    let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    let (result, auxiliary) = state
        .train_step_gae_external_auxiliary_v1(
            crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
            &groups,
            &LINE_B_TARGETS,
            &LINE_B_ADVANTAGES,
            VC,
            LR,
            None,
            &external,
        )
        .unwrap();
    assert_eq!(result.gradients, in_batch.gradients);
    assert_eq!(result.scorer_bias_gauge, in_batch.scorer_bias_gauge);
    assert_eq!(result.loss.to_bits(), in_batch.loss.to_bits());
    assert_eq!(auxiliary, in_batch_auxiliary);
    assert_eq!(state_bits(&state), state_bits(&in_batch_state));
    assert!(auxiliary.auxiliary_loss > 0.0 && auxiliary.auxiliary_head_l2 > 0.0);
    // And the ordinary update differs: the rows did train.
    let mut ordinary = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    ordinary
        .train_step_gae_feature_transfer_v3(&groups, &LINE_B_TARGETS, &LINE_B_ADVANTAGES, VC, LR)
        .unwrap();
    assert_ne!(state_bits(&state), state_bits(&ordinary));
}

/// TP1 Stage B: populated off-batch rows at coefficient 0 give the ordinary
/// update bit for bit (parameters, both moments, Adam step, gradients and
/// gauge record) from inherited Adam moments, and the step still advances
/// Adam exactly once.
#[test]
fn gae_with_external_rows_at_zero_coefficient_is_the_ordinary_update() {
    use crate::line_b_teacher_target_v1::LineBDivergenceV1;
    let model = model();
    let first = Fixture::capture(&model);
    let first_steps = first.substeps();
    let first_groups = groups(&first_steps);
    // Both states take the same ordinary step first, so moments are inherited.
    let step_once = || {
        let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        state
            .train_step_gae_feature_transfer_v3(
                &first_groups,
                &LINE_B_TARGETS,
                &LINE_B_ADVANTAGES,
                VC,
                LR,
            )
            .unwrap();
        state
    };
    let mut state = step_once();
    let mut ordinary = step_once();
    assert!(state.first_moments.iter().flatten().any(|m| *m != 0.0));
    assert_eq!(state_bits(&state), state_bits(&ordinary));
    let fixture = Fixture::capture(&state.model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let target = line_b_target(&fixture);
    let external = archive_distillation_v1::ExternalAuxiliaryInputV1 {
        direction: LineBDivergenceV1::Forward,
        coefficient: 0.0,
        denominator: 32,
        cap: None,
        step_telemetry: false,
        policy_mask: Vec::new(),
        rows: (0..3)
            .map(|_| archive_distillation_v1::ExternalAuxiliaryRowV1 {
                encoded: encoded_decision_view_v3(&fixture.tensors[1]),
                target: &target,
            })
            .collect(),
    };
    let before = state.adam_step;
    let (result, auxiliary) = state
        .train_step_gae_external_auxiliary_v1(
            crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
            &groups,
            &LINE_B_TARGETS,
            &LINE_B_ADVANTAGES,
            VC,
            LR,
            None,
            &external,
        )
        .unwrap();
    let expected = ordinary
        .train_step_gae_feature_transfer_v3(&groups, &LINE_B_TARGETS, &LINE_B_ADVANTAGES, VC, LR)
        .unwrap();
    assert_eq!(result.gradients, expected.gradients);
    assert_eq!(result.scorer_bias_gauge, expected.scorer_bias_gauge);
    assert_eq!(state_bits(&state), state_bits(&ordinary));
    assert_eq!(state.adam_step, before + 1);
    assert_eq!(auxiliary.auxiliary_loss, 0.0);
    assert_eq!(auxiliary.auxiliary_head_l2, 0.0);
}

/// STAGE-B2.md section 4 item 4: from inherited moments, a cap that does not
/// bind is the uncapped update bit for bit; a binding cap equals a reference
/// Adam step on `g_ord + fl32(g_aux * fl32(s))` (parameters, both moments,
/// step) with the gauge residual of that sum; the receipt and the Adam-step
/// telemetry are present.
#[test]
fn gae_external_cap_matches_the_uncapped_update_and_a_reference_adam_step() {
    use crate::line_b_teacher_target_v1::LineBDivergenceV1;
    let model = model();
    let first = Fixture::capture(&model);
    let first_steps = first.substeps();
    let first_groups = groups(&first_steps);
    let step_once = || {
        let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        state
            .train_step_gae_feature_transfer_v3(
                &first_groups,
                &LINE_B_TARGETS,
                &LINE_B_ADVANTAGES,
                VC,
                LR,
            )
            .unwrap();
        state
    };
    let inherited = step_once();
    let fixture = Fixture::capture(&inherited.model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let target = line_b_target(&fixture);
    let external =
        |coefficient: f64, cap: Option<f64>| archive_distillation_v1::ExternalAuxiliaryInputV1 {
            direction: LineBDivergenceV1::Forward,
            coefficient,
            denominator: 2,
            cap,
            step_telemetry: true,
            policy_mask: Vec::new(),
            rows: (0..2)
                .map(|_| archive_distillation_v1::ExternalAuxiliaryRowV1 {
                    encoded: encoded_decision_view_v3(&fixture.tensors[1]),
                    target: &target,
                })
                .collect(),
        };
    let run = |input: &archive_distillation_v1::ExternalAuxiliaryInputV1<'_>| {
        let mut state = step_once();
        let (result, auxiliary) = state
            .train_step_gae_external_auxiliary_v1(
                crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
                &groups,
                &LINE_B_TARGETS,
                &LINE_B_ADVANTAGES,
                VC,
                LR,
                None,
                input,
            )
            .unwrap();
        (state, result, auxiliary)
    };
    // Not binding.
    let (free_state, free, free_aux) = run(&external(0.7, Some(1e30)));
    let (plain_state, plain, plain_aux) = run(&external(0.7, None));
    assert_eq!(state_bits(&free_state), state_bits(&plain_state));
    assert_eq!(free.gradients, plain.gradients);
    assert_eq!(free.scorer_bias_gauge, plain.scorer_bias_gauge);
    assert_eq!(free_aux.cap.as_ref().unwrap()["binding"], false);
    let off = plain_aux.cap.as_ref().unwrap();
    assert_eq!(
        (off["mode"].as_str(), off["scale"].as_f64()),
        (Some("off"), Some(1.0))
    );
    let steps_receipt = free_aux.adam_steps.as_ref().unwrap();
    assert!(steps_receipt["difference_l2"].as_f64().unwrap() > 0.0);
    // Binding, against a reference Adam step.
    let kappa = 1e-3;
    let (capped_state, capped, capped_aux) = run(&external(0.7, Some(kappa)));
    let receipt = capped_aux.cap.clone().unwrap();
    assert_eq!(receipt["binding"], true);
    let scale = receipt["scale"].as_f64().unwrap();
    assert!(scale > 0.0 && scale < 1.0);
    assert!((receipt["applied_ratio"].as_f64().unwrap() - kappa).abs() <= 1e-12);
    let (_, ordinary, _) = run(&external(0.0, None));
    let parameters = inherited.model.parameter_snapshot_v1();
    let config = inherited.model.feature_transfer_config_v3();
    let terms = archive_distillation_v1::external_auxiliary_terms_v1(
        &external(0.7, None),
        &parameters,
        None,
        config,
    )
    .unwrap();
    let auxiliary = terms.gradients_for_test_v1();
    let ordinary_values: Vec<Vec<f32>> = ordinary
        .gradients
        .iter()
        .map(|g| g.values.clone())
        .collect();
    let (a, b) = (
        line_b_auxiliary_v1::projected_l2_v1(auxiliary),
        line_b_auxiliary_v1::projected_l2_v1(&ordinary_values),
    );
    assert_eq!(scale.to_bits(), (kappa * b / a).min(1.0).to_bits());
    let single = scale as f32;
    let residual = ordinary.scorer_bias_gauge.raw_gradient_residual
        + auxiliary[SCORER_SECOND_BIAS][0] * single;
    assert_eq!(
        capped.scorer_bias_gauge.raw_gradient_residual.to_bits(),
        residual.to_bits()
    );
    let mut reference: Vec<Vec<f32>> = ordinary
        .gradients
        .iter()
        .zip(auxiliary)
        .map(|(g, a)| {
            g.values
                .iter()
                .zip(a)
                .map(|(&g, &a)| g + a * single)
                .collect()
        })
        .collect();
    reference[SCORER_SECOND_BIAS][0] = 0.0;
    let gradients: Vec<Vec<f32>> = capped.gradients.iter().map(|g| g.values.clone()).collect();
    assert_eq!(gradients, reference);
    let (mut next, mut first_m, mut second_m) = adam_update(
        &parameters,
        &reference,
        &inherited.first_moments,
        &inherited.second_moments,
        inherited.adam_step + 1,
        LR,
        inherited.training_math,
    )
    .unwrap();
    next[SCORER_SECOND_BIAS].values[0] = f32::from_bits(inherited.scorer_bias_anchor_bits);
    first_m[SCORER_SECOND_BIAS][0] = 0.0;
    second_m[SCORER_SECOND_BIAS][0] = 0.0;
    assert_eq!(capped_state.model.parameter_snapshot_v1(), next);
    assert_eq!(capped_state.first_moments, first_m);
    assert_eq!(capped_state.second_moments, second_m);
    assert_eq!(capped_state.adam_step, inherited.adam_step + 1);
}

/// STAGE-B2.md section 4 item 4: a Stage B2 update with no rows (an empty or
/// all-ineligible packet) is the ordinary update bit for bit, from inherited
/// moments, and still records its receipt and Adam-step telemetry; off mode
/// records a receipt with scale 1.
#[test]
fn gae_stage_b2_empty_packets_are_the_ordinary_update_with_receipts() {
    use crate::line_b_teacher_target_v1::LineBDivergenceV1;
    let model = model();
    let first = Fixture::capture(&model);
    let first_steps = first.substeps();
    let first_groups = groups(&first_steps);
    let step_once = || {
        let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        state
            .train_step_gae_feature_transfer_v3(
                &first_groups,
                &LINE_B_TARGETS,
                &LINE_B_ADVANTAGES,
                VC,
                LR,
            )
            .unwrap();
        state
    };
    let inherited = step_once();
    let fixture = Fixture::capture(&inherited.model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    for cap in [Some(1.0), None] {
        let external = archive_distillation_v1::ExternalAuxiliaryInputV1 {
            direction: LineBDivergenceV1::Forward,
            coefficient: 0.7,
            denominator: 32,
            cap,
            step_telemetry: true,
            policy_mask: Vec::new(),
            rows: Vec::new(),
        };
        let mut state = step_once();
        let (result, auxiliary) = state
            .train_step_gae_external_auxiliary_v1(
                crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
                &groups,
                &LINE_B_TARGETS,
                &LINE_B_ADVANTAGES,
                VC,
                LR,
                None,
                &external,
            )
            .unwrap();
        let mut ordinary = step_once();
        let expected = ordinary
            .train_step_gae_feature_transfer_v3(
                &groups,
                &LINE_B_TARGETS,
                &LINE_B_ADVANTAGES,
                VC,
                LR,
            )
            .unwrap();
        assert_eq!(result.gradients, expected.gradients);
        assert_eq!(result.scorer_bias_gauge, expected.scorer_bias_gauge);
        assert_eq!(state_bits(&state), state_bits(&ordinary));
        let receipt = auxiliary.cap.unwrap();
        assert_eq!(receipt["mode"], if cap.is_some() { "ratio" } else { "off" });
        assert_eq!(receipt["scale"].as_f64(), Some(1.0));
        assert_eq!(receipt["raw_ratio"].as_f64(), Some(0.0));
        assert_eq!(
            auxiliary.adam_steps.unwrap()["difference_l2"].as_f64(),
            Some(0.0)
        );
    }
}

/// A net-8 with every parameter random (the padding embedding row stays
/// zero), so no structure hides an order difference.
#[cfg(feature = "gpu-exact-v1")]
fn random_model_v1(seed: u64) -> NativePolicyValueNetV1 {
    let mut net = model();
    let mut rng = crate::state::SplitMix64::seed(seed);
    let mut parameters = net.parameter_snapshot_v1();
    for parameter in &mut parameters {
        for value in &mut parameter.values {
            *value = ((rng.next_u64() >> 40) as f32 / (1u64 << 23) as f32 - 1.0) * 0.3;
        }
        if parameter.name == "card_embedding.weight" {
            parameter.values[..16].fill(0.0);
        }
    }
    net.replace_parameter_snapshot_v1(&parameters).unwrap();
    net
}

/// The fixture's two tensors with the edge cases an order bug would show:
/// signed zeros and subnormals among the features, a self-loop edge (its
/// message added to one node twice) and a repeated card (one embedding row
/// gathering two objects' gradients).
#[cfg(feature = "gpu-exact-v1")]
fn edge_case_fixture_v1(model: &NativePolicyValueNetV1) -> Fixture {
    let mut fixture = Fixture::capture(model);
    for tensor in &mut fixture.tensors {
        let common = &mut tensor.common;
        for (i, value) in common.state.iter_mut().enumerate() {
            if i % 7 == 3 {
                *value = -0.0;
            }
        }
        for (i, value) in common.object_features.iter_mut().enumerate() {
            if i % 11 == 5 {
                *value = 1.0e-40;
            } else if i % 13 == 6 {
                *value = -0.0;
            }
        }
        if let (Some(&source), Some(target)) = (
            common.edge_source_indices.first(),
            common.edge_target_indices.first_mut(),
        ) {
            *target = source;
        }
        if common.object_card_ids.len() > 1 && common.object_card_ids[0] != 0 {
            common.object_card_ids[1] = common.object_card_ids[0];
        }
    }
    // The second tensor has no edges and no action refs: the backward's
    // empty-encoder branches.
    let common = &mut fixture.tensors[1].common;
    common.edge_features.clear();
    common.edge_source_indices.clear();
    common.edge_target_indices.clear();
    common.action_ref_features.clear();
    common.action_ref_card_ids.clear();
    common.action_ref_action_indices.clear();
    common.action_ref_node_indices.clear();
    let outputs = fixture.tensors.each_ref().map(|tensor| {
        model
            .forward_feature_transfer_v3_mode(
                encoded_decision_view_v3(tensor),
                ForwardActivationModeV1::LibmTanh,
            )
            .unwrap()
    });
    fixture.logits = outputs
        .each_ref()
        .map(|o| o.logits.iter().map(|v| v.to_bits()).collect());
    fixture.values = outputs.each_ref().map(|o| o.value.to_bits());
    fixture
}

/// The exact GPU learner (`gpu_exact_v1`) gives every gradient, gauge and
/// state bit of the CPU update, over two consecutive updates.
#[cfg(feature = "gpu-exact-v1")]
#[test]
#[ignore = "needs a CUDA device (MTG_KERNEL_GPU_EXACT_TEST_ORDINAL)"]
fn gpu_exact_learner_preserves_every_bit() {
    let ordinal: usize = std::env::var("MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
        .expect("set MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
        .parse()
        .unwrap();
    let base = model();
    let fixture = Fixture::capture(&base);
    let steps = many_substeps(&fixture, 200);
    let batch = physical_groups(&steps);
    let start = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    // The CPU references first: once installed, the learner serves every
    // train step in this process.
    assert!(
        !crate::gpu_exact_v1::learner_installed_v1(),
        "run this test alone"
    );
    let mut cpu = start.clone();
    let expected = profiled_step(&mut cpu, &batch, 4).unwrap();
    let second_fixture = Fixture::capture(&cpu.model);
    let second_steps = many_substeps(&second_fixture, 120);
    let second_batch = physical_groups(&second_steps);
    let expected_second = profiled_step(&mut cpu, &second_batch, 4).unwrap();
    // A random net on the edge-case inputs, from its own start.
    let random = random_model_v1(77);
    let edge_fixture = edge_case_fixture_v1(&random);
    let edge_steps = many_substeps(&edge_fixture, 150);
    let edge_batch = physical_groups(&edge_steps);
    let edge_start = NativePolicyValueTrainStateV1::new_v1(random).unwrap();
    let mut edge_cpu = edge_start.clone();
    let edge_expected = profiled_step(&mut edge_cpu, &edge_batch, 4).unwrap();
    crate::gpu_exact_v1::install_learner_v1(ordinal).unwrap();
    let mut gpu = start.clone();
    let actual = profiled_step(&mut gpu, &batch, 4).unwrap();
    assert_eq!(gradient_bits(&actual), gradient_bits(&expected));
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    let actual_second = profiled_step(&mut gpu, &second_batch, 4).unwrap();
    assert_eq!(format!("{actual_second:?}"), format!("{expected_second:?}"));
    assert_eq!(state_bits(&gpu), state_bits(&cpu));
    let mut edge_gpu = edge_start.clone();
    let edge_actual = profiled_step(&mut edge_gpu, &edge_batch, 4).unwrap();
    assert_eq!(gradient_bits(&edge_actual), gradient_bits(&edge_expected));
    assert_eq!(format!("{edge_actual:?}"), format!("{edge_expected:?}"));
    assert_eq!(state_bits(&edge_gpu), state_bits(&edge_cpu));
    let receipt = crate::gpu_exact_v1::learner_receipt_v1().unwrap();
    assert_eq!(receipt["updates"], 3, "{receipt}");
    eprintln!("{receipt}");
}

/// A real device fault in the GPU learner's second update (the
/// fault-injection trigger `learner:2` launches a trapping kernel) fails that
/// update closed: the step returns the error, the train state keeps the
/// first update's bits (equal to the CPU's, so a CPU resume from it is the
/// CPU run), and the receipt records the fatal error with no CPU fallback.
/// The segment-level fault and CPU resume run with the RT1 binary in the S3b
/// qualification. Run alone, in its own process (the fault is sticky):
/// `MTG_KERNEL_GPU_EXACT_FAULT=learner:2 MTG_KERNEL_GPU_EXACT_TEST_ORDINAL=N
/// cargo test --release --features gpu-exact-fault-injection-v1 --lib --
/// --exact --ignored
/// native_policy_train_step_v1::gae_v1::tests::gpu_exact_learner_fault_fails_the_update_closed`.
#[cfg(feature = "gpu-exact-fault-injection-v1")]
#[test]
#[ignore = "needs a CUDA device and its own process (MTG_KERNEL_GPU_EXACT_FAULT=learner:2)"]
fn gpu_exact_learner_fault_fails_the_update_closed() {
    if std::env::var("MTG_KERNEL_GPU_EXACT_FAULT").as_deref() != Ok("learner:2") {
        eprintln!("skipped: set MTG_KERNEL_GPU_EXACT_FAULT=learner:2 and run this test alone");
        return;
    }
    let ordinal: usize = std::env::var("MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
        .expect("set MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
        .parse()
        .unwrap();
    let base = model();
    let fixture = Fixture::capture(&base);
    let steps = many_substeps(&fixture, 120);
    let batch = physical_groups(&steps);
    let start = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    assert!(
        !crate::gpu_exact_v1::learner_installed_v1(),
        "run this test alone"
    );
    let mut cpu = start.clone();
    profiled_step(&mut cpu, &batch, 4).unwrap();
    let after_first = state_bits(&cpu);
    let second_fixture = Fixture::capture(&cpu.model);
    let second_steps = many_substeps(&second_fixture, 80);
    let second_batch = physical_groups(&second_steps);
    crate::gpu_exact_v1::install_learner_v1(ordinal).unwrap();
    let mut gpu = start.clone();
    profiled_step(&mut gpu, &batch, 4).unwrap();
    assert_eq!(state_bits(&gpu), after_first);
    let error = profiled_step(&mut gpu, &second_batch, 4).expect_err("the faulted update fails");
    eprintln!("{error:?}");
    assert_eq!(
        state_bits(&gpu),
        after_first,
        "no state from the failed update"
    );
    let receipt = crate::gpu_exact_v1::learner_receipt_v1().unwrap();
    assert_eq!(receipt["updates"], 1, "{receipt}");
    assert_eq!(receipt["cpu_fallbacks"], 0, "{receipt}");
    assert!(receipt["fatal_error"].is_string(), "{receipt}");
    eprintln!("{receipt}");
}

/// W5 (`w5-xact-v1`): a masked substep takes no policy gradient and keeps
/// its value gradient; the policy term is normalized over the groups with an
/// unmasked substep, the value term over every group.
#[test]
fn w5_policy_mask_zeroes_masked_substeps_and_renormalizes_the_policy_term() {
    use crate::line_b_teacher_target_v1::LineBDivergenceV1;
    let model = model();
    let fixture = Fixture::capture(&model);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let step = |mask: Vec<(usize, usize)>| {
        let external = archive_distillation_v1::ExternalAuxiliaryInputV1 {
            direction: LineBDivergenceV1::Forward,
            coefficient: 0.7,
            denominator: 1,
            cap: None,
            step_telemetry: true,
            policy_mask: mask,
            rows: Vec::new(),
        };
        let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let (result, captured) = capture_train_step_for_test_v1(|| {
            state.train_step_gae_external_auxiliary_v1(
                crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
                &groups,
                &LINE_B_TARGETS,
                &LINE_B_ADVANTAGES,
                VC,
                LR,
                None,
                &external,
            )
        });
        (result, captured)
    };
    let [a0, a1] = LINE_B_ADVANTAGES;
    // Visiting order: group 1 substep 0, group 0 substep 1, group 0 substep 0.
    let roots = |captured: &TrainStepCaptureV1| {
        captured
            .roots
            .iter()
            .map(|r| (r.d_joint_log_probability.to_bits(), r.d_value))
            .collect::<Vec<_>>()
    };
    let (unmasked, plain) = step(Vec::new());
    unmasked.unwrap();
    let plain = roots(&plain);
    assert_eq!(
        plain.iter().map(|r| r.0).collect::<Vec<_>>(),
        vec![
            (-a1 / 2.0).to_bits(),
            (-a0 / 2.0).to_bits(),
            (-a0 / 2.0).to_bits()
        ]
    );
    // One substep of group 0: both groups still count.
    let (result, captured) = step(vec![(0, 1)]);
    result.unwrap();
    let masked = roots(&captured);
    assert_eq!(
        masked.iter().map(|r| r.0).collect::<Vec<_>>(),
        vec![
            (-a1 / 2.0).to_bits(),
            0.0_f32.to_bits(),
            (-a0 / 2.0).to_bits()
        ]
    );
    assert_eq!(
        masked.iter().map(|r| r.1).collect::<Vec<_>>(),
        plain.iter().map(|r| r.1).collect::<Vec<_>>()
    );
    // All of group 1: its value gradient stays, the policy term counts one group.
    let (result, captured) = step(vec![(1, 0)]);
    result.unwrap();
    let masked = roots(&captured);
    assert_eq!(
        masked.iter().map(|r| r.0).collect::<Vec<_>>(),
        vec![0.0_f32.to_bits(), (-a0).to_bits(), (-a0).to_bits()]
    );
    assert!(masked[0].1 != 0.0 && masked[0].1 == plain[0].1);
    for bad in [vec![(2, 0)], vec![(0, 2)], vec![(0, 0), (0, 0)]] {
        assert!(step(bad).0.is_err());
    }
}

// London keep offset (`expanded_deck_training_v1::london_keep_offset_v1`).

use crate::expanded_deck_training_v1::london_keep_offset_v1::OffsetVectorV1;

fn gae_inputs(groups: &[NativePolicyPhysicalDecisionV1<'_>]) -> (Vec<f32>, Vec<f32>) {
    let value_targets: Vec<f32> = groups
        .iter()
        .map(|g| f32::from(g.terminal_return))
        .collect();
    let advantages = groups
        .iter()
        .zip(&value_targets)
        .map(|(g, t)| t - f32::from_bits(g.substeps[0].expected_value_bits))
        .collect();
    (value_targets, advantages)
}

/// The fixture with its first tensor made a London announcement: pregame
/// stage set, every action row of kind `london_opening`, row 0 the mulligan
/// row (VALUE flag), the rest keep-like rows. The acting seat has taken no
/// mulligan.
fn announcement_fixture(model: &NativePolicyValueNetV1) -> Fixture {
    announcement_fixture_counts(model, 0, 0)
}

/// [`announcement_fixture`] for an acting seat that has taken `own`
/// mulligans against a seat that has taken `other` (action columns 63 and 66,
/// as the tensorizer writes them).
fn announcement_fixture_counts(model: &NativePolicyValueNetV1, own: u8, other: u8) -> Fixture {
    use crate::expanded_deck_training_v1::london_keep_offset_v1::{
        LONDON_OPENING_ACTION_COLUMN_V1, MULLIGAN_FLAG_ACTION_COLUMN_V1,
        OWN_MULLIGANS_ACTION_COLUMN_V1, PREGAME_STATE_COLUMN_V1,
    };
    let mut fixture = Fixture::capture(model);
    let tensor = &mut fixture.tensors[0].common;
    tensor.state[PREGAME_STATE_COLUMN_V1] = 1.0;
    let rows = fixture.logits[0].len();
    let width = tensor.action_features.len() / rows;
    for row in 0..rows {
        tensor.action_features[row * width + LONDON_OPENING_ACTION_COLUMN_V1] = 1.0;
        tensor.action_features[row * width + MULLIGAN_FLAG_ACTION_COLUMN_V1] =
            if row == 0 { 1.0 } else { 0.0 };
        tensor.action_features[row * width + OWN_MULLIGANS_ACTION_COLUMN_V1] =
            (f64::from(own) / 16.0) as f32;
        tensor.action_features[row * width + 66] = (f64::from(other) / 16.0) as f32;
    }
    refresh_first_group_outputs(model, &mut fixture);
    fixture
}

/// Recomputes the first group's recorded logits and value from its (edited)
/// tensor, as a collection would have recorded them.
fn refresh_first_group_outputs(model: &NativePolicyValueNetV1, fixture: &mut Fixture) {
    let output = model
        .forward_feature_transfer_v3_mode(
            encoded_decision_view_v3(&fixture.tensors[0]),
            ForwardActivationModeV1::LibmTanh,
        )
        .unwrap();
    fixture.logits[0] = output.logits.iter().map(|v| v.to_bits()).collect();
    fixture.values[0] = output.value.to_bits();
}

#[test]
fn london_keep_offset_without_pregame_rows_changes_no_bit() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = Fixture::capture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let mut plain = base.clone();
    let mut offset = base.clone();
    offset.set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(5.0)));
    let a = plain
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    let b = offset
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    assert_eq!(a.selected_outputs, b.selected_outputs);
    assert_eq!(a.gradients, b.gradients);
    assert_eq!(a.loss.to_bits(), b.loss.to_bits());
    offset.set_london_keep_offset_v1(None);
    assert_eq!(state_bits(&plain), state_bits(&offset));
    assert_eq!(
        plain.state_sha256_v1().unwrap(),
        offset.state_sha256_v1().unwrap()
    );
}

#[test]
fn london_keep_offset_trains_on_the_sampled_distribution() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = announcement_fixture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let offset = 2.5f32;
    let mut plain = base.clone();
    let mut shifted = base.clone();
    shifted.set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(offset)));
    let a = plain
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    let b = shifted
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    // The announcement substep (group 0, substep 0, selected row 0 = the
    // mulligan row) uses log-softmax over the offset logits.
    let raw: Vec<f32> = fixture.logits[0]
        .iter()
        .map(|b| f32::from_bits(*b))
        .collect();
    let mut adjusted = raw.clone();
    adjusted[0] -= offset;
    let (expected, _) =
        selected_log_softmax_math_v1(&adjusted, 0, TrainingMathV1::PlatformLibm).unwrap();
    let announce = |r: &NativePolicyTrainStepResultV1| {
        r.selected_outputs
            .iter()
            .find(|o| o.group_index == 0 && o.substep_index == 0)
            .unwrap()
            .clone()
    };
    assert_eq!(
        announce(&b).selected_log_probability.to_bits(),
        expected.to_bits()
    );
    assert_ne!(
        announce(&a).selected_log_probability.to_bits(),
        announce(&b).selected_log_probability.to_bits()
    );
    // Raw outputs stay raw: the selected logit and value are the scorer's.
    assert_eq!(
        announce(&a).selected_logit.to_bits(),
        announce(&b).selected_logit.to_bits()
    );
    assert_ne!(a.gradients, b.gradients);
    // Rows other than the announcement train exactly as without the offset.
    for (x, y) in a.selected_outputs.iter().zip(&b.selected_outputs) {
        if (x.group_index, x.substep_index) != (0, 0) {
            assert_eq!(x, y);
        }
    }
}

#[test]
fn london_keep_offset_vector_trains_on_the_entry_for_the_own_count() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let entries = [9.0f32, 7.5, 0.0, 5.25, 4.0, 3.0, 2.0];
    for (own, other) in [(0u8, 3u8), (1, 0), (2, 5), (3, 3), (6, 1)] {
        let fixture = announcement_fixture_counts(base.model_v1(), own, other);
        let steps = fixture.substeps();
        let groups = groups(&steps);
        let (targets, advantages) = gae_inputs(&groups);
        let mut shifted = base.clone();
        shifted.set_london_keep_offset_v1(Some(OffsetVectorV1::per_count(entries)));
        let result = shifted
            .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
            .unwrap();
        let raw: Vec<f32> = fixture.logits[0]
            .iter()
            .map(|b| f32::from_bits(*b))
            .collect();
        let mut adjusted = raw.clone();
        adjusted[0] -= entries[usize::from(own)];
        let (expected, _) =
            selected_log_softmax_math_v1(&adjusted, 0, TrainingMathV1::PlatformLibm).unwrap();
        let announce = result
            .selected_outputs
            .iter()
            .find(|o| o.group_index == 0 && o.substep_index == 0)
            .unwrap();
        assert_eq!(
            announce.selected_log_probability.to_bits(),
            expected.to_bits(),
            "own {own} other {other}"
        );
        // The same step with a scalar equal to that entry is bit for bit the
        // same update (for a zero entry, the same as no offset at all).
        if entries[usize::from(own)] > 0.0 {
            let mut scalar = base.clone();
            scalar
                .set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(entries[usize::from(own)])));
            scalar
                .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
                .unwrap();
            assert_eq!(state_bits(&scalar), state_bits(&shifted), "own {own}");
        } else {
            let mut plain = base.clone();
            plain
                .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
                .unwrap();
            assert_eq!(state_bits(&plain), state_bits(&shifted), "own {own}");
        }
    }
}

#[test]
fn london_keep_offset_refuses_an_announcement_with_a_malformed_own_count() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let mut fixture = announcement_fixture_counts(base.model_v1(), 1, 1);
    // Rows disagree on the own count.
    let width = fixture.tensors[0].common.action_features.len() / fixture.logits[0].len();
    fixture.tensors[0].common.action_features[width + 63] = 3.0 / 16.0;
    refresh_first_group_outputs(base.model_v1(), &mut fixture);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let mut shifted = base.clone();
    shifted.set_london_keep_offset_v1(Some(OffsetVectorV1::per_count([
        1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0,
    ])));
    assert_eq!(
        shifted
            .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
            .unwrap_err(),
        NativePolicyTrainErrorV1::LondonKeepOffset {
            code: "london-keep-offset-malformed-decision"
        }
    );
    assert_eq!(shifted.london_keep_offset_v1(), None);
    assert_eq!(state_bits(&shifted), state_bits(&base));
}

#[test]
fn london_keep_offset_is_refused_outside_the_plain_gae_loss() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = Fixture::capture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let mut legacy = base.clone();
    legacy.set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(1.0)));
    let error = legacy
        .train_step_feature_transfer_v3(&groups, VC, LR)
        .unwrap_err();
    assert_eq!(
        error,
        NativePolicyTrainErrorV1::LondonKeepOffset {
            code: "london-keep-offset-requires-plain-gae"
        }
    );
    // The refusal also clears the setting, and the state is unchanged.
    assert_eq!(legacy.london_keep_offset_v1(), None);
    assert_eq!(state_bits(&legacy), state_bits(&base));
}

#[test]
fn london_keep_offset_never_outlives_the_step_that_took_it() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = announcement_fixture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    // Ok: the plain GAE step consumes it.
    let mut ok = base.clone();
    ok.set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(2.5)));
    ok.train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    assert_eq!(ok.london_keep_offset_v1(), None);
    // Err on the first early return (a bad learning rate): consumed as well,
    // and the state is untouched.
    let mut early = base.clone();
    early.set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(2.5)));
    assert!(early
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, f32::NAN)
        .is_err());
    assert_eq!(early.london_keep_offset_v1(), None);
    assert_eq!(state_bits(&early), state_bits(&base));
    // Err with mismatched inputs: same.
    let mut mismatched = base.clone();
    mismatched.set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(2.5)));
    assert!(mismatched
        .train_step_gae_feature_transfer_v3(&groups, &targets[..0], &advantages, VC, LR)
        .is_err());
    assert_eq!(mismatched.london_keep_offset_v1(), None);
    assert_eq!(state_bits(&mismatched), state_bits(&base));
}

#[test]
fn london_keep_offset_is_refused_by_the_other_update_entry_points() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = Fixture::capture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let expected = NativePolicyTrainErrorV1::LondonKeepOffset {
        code: "london-keep-offset-requires-plain-gae",
    };
    // The weighted loss.
    let mut weighted = base.clone();
    weighted.set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(1.0)));
    let weights = vec![0.5f32; groups.len()];
    assert_eq!(
        weighted
            .train_step_weighted_feature_transfer_v3(&groups, &weights, VC, LR)
            .unwrap_err(),
        expected
    );
    assert_eq!(weighted.london_keep_offset_v1(), None);
    assert_eq!(state_bits(&weighted), state_bits(&base));
    // The shared helper, as the CUDA, E-supported, soft-target, archive
    // distillation and retention entry points call it.
    let mut helper = base.clone();
    assert_eq!(helper.require_no_london_keep_offset_v1(), Ok(()));
    helper.set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(1.0)));
    assert_eq!(helper.require_no_london_keep_offset_v1(), Err(expected));
    assert_eq!(helper.london_keep_offset_v1(), None);
}

// Pregame announcement step scale (`pregame_announcement_step_v1`).

/// One plain GAE step with the pregame announcement step scale installed (or
/// not), on `workers` forward and backward workers.
fn announcement_step(
    state: &mut NativePolicyValueTrainStateV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    targets: &[f32],
    advantages: &[f32],
    workers: usize,
    scale: Option<f32>,
) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
    state.set_pregame_announcement_step_scale_v1(scale);
    state.train_step_gae_feature_transfer_profiled_v1(
        crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
        groups,
        targets,
        advantages,
        VC,
        LR,
        None,
        workers,
        &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
    )
}

fn gradient_values(result: &NativePolicyTrainStepResultV1) -> Vec<Vec<f32>> {
    result
        .gradients
        .iter()
        .map(|gradient| gradient.values.clone())
        .collect()
}

/// Equal as numbers (a zero of either sign is the same zero).
fn assert_same_numbers(actual: &[Vec<f32>], expected: &[Vec<f32>], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}");
    for (tensor, (a, e)) in actual.iter().zip(expected).enumerate() {
        assert_eq!(a.len(), e.len(), "{what} tensor {tensor}");
        for (index, (x, y)) in a.iter().zip(e).enumerate() {
            assert!(x == y, "{what} tensor {tensor} element {index}: {x} vs {y}");
        }
    }
}

/// A state whose moments and step counter are past their initial values.
fn warmed_state() -> NativePolicyValueTrainStateV1 {
    let mut state = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = Fixture::capture(state.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    state
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    state
}

/// The update with the scale is Adam on two buffers: `r` (everything but the
/// announcement rows' policy term) and `a` (that term), with the first moment
/// from `r + s a` and the second from `(r + a)^2`. Each buffer equals the
/// ordinary backward of the matching part of the loss, and nothing before the
/// optimizer changes.
#[test]
#[allow(
    clippy::needless_range_loop,
    reason = "one index walks the parameters, both moments and both buffers together"
)]
fn pregame_announcement_step_is_a_hand_built_adam_step_from_the_two_buffers() {
    let start = warmed_state();
    let fixture = announcement_fixture(start.model_v1());
    // Twelve groups; a group whose first substep is the announcement tensor
    // (the even ones) is an announcement row.
    let steps = many_substeps(&fixture, 12);
    let batch = physical_groups(&steps);
    let marked = |group: usize| group.is_multiple_of(2);
    let (targets, advantages) = gae_inputs(&batch);
    let scale = 0.25f32;

    let mut scaled = start.clone();
    let (result, capture) = capture_train_step_for_test_v1(|| {
        announcement_step(&mut scaled, &batch, &targets, &advantages, 1, Some(scale)).unwrap()
    });
    assert_eq!(scaled.pregame_announcement_step_scale_v1(), None);
    let record = scaled.take_pregame_announcement_step_record_v1().unwrap();
    assert_eq!(scaled.take_pregame_announcement_step_record_v1(), None);
    assert_eq!(record.scale.to_bits(), scale.to_bits());
    assert_eq!(record.routed_groups, 6);
    assert!(record.announcement_gradient_l2 > 0.0 && record.rest_gradient_l2 > 0.0);

    // The two buffers as Adam saw them (after the gauge projection).
    assert_eq!(capture.projection.len(), 1);
    assert_eq!(capture.announcement_projection.len(), 1);
    let mut rest = capture.projection[0].gradients.clone();
    let mut announcement = capture.announcement_projection[0].gradients.clone();
    rest[SCORER_SECOND_BIAS][0] = 0.0;
    announcement[SCORER_SECOND_BIAS][0] = 0.0;
    // The step's reported gradient is the rest buffer.
    assert_eq!(
        gradient_bits(&result),
        rest.iter()
            .flat_map(|tensor| tensor.iter().map(|value| value.to_bits()))
            .collect::<Vec<_>>()
    );

    // r: the ordinary update of the same batch with the announcement rows'
    // advantage at zero (their value term stays).
    let rest_advantages: Vec<f32> = advantages
        .iter()
        .enumerate()
        .map(|(group, advantage)| if marked(group) { 0.0 } else { *advantage })
        .collect();
    let rest_reference = announcement_step(
        &mut start.clone(),
        &batch,
        &targets,
        &rest_advantages,
        1,
        None,
    )
    .unwrap();
    assert_same_numbers(&rest, &gradient_values(&rest_reference), "rest buffer");
    // a: the ordinary update with every other advantage at zero and every
    // value target at the recorded value (no value error, so no value term).
    let announcement_advantages: Vec<f32> = advantages
        .iter()
        .enumerate()
        .map(|(group, advantage)| if marked(group) { *advantage } else { 0.0 })
        .collect();
    let recorded_values: Vec<f32> = batch
        .iter()
        .map(|group| f32::from_bits(group.substeps[0].expected_value_bits))
        .collect();
    let announcement_reference = announcement_step(
        &mut start.clone(),
        &batch,
        &recorded_values,
        &announcement_advantages,
        1,
        None,
    )
    .unwrap();
    assert_same_numbers(
        &announcement,
        &gradient_values(&announcement_reference),
        "announcement buffer",
    );
    assert!(announcement.iter().flatten().any(|value| *value != 0.0));

    // Adam by hand from the start state and the two buffers.
    let step = start.adam_step + 1;
    assert_eq!(scaled.adam_step, step);
    let math = TrainingMathV1::PlatformLibm;
    let exponent = i32::try_from(step).unwrap();
    let bias1 = 1.0f64 - math.powi_f64_v1(f64::from(ADAM_BETA1_V1), exponent);
    let bias2 = 1.0f64 - math.powi_f64_v1(f64::from(ADAM_BETA2_V1), exponent);
    let step_size = (f64::from(LR) / bias1) as f32;
    let bias2_sqrt = bias2.sqrt() as f32;
    let before = start.model.parameter_snapshot_v1();
    let after = scaled.model.parameter_snapshot_v1();
    let mut moved = 0usize;
    for tensor in 0..before.len() {
        for index in 0..before[tensor].values.len() {
            let (p, m, v) = (
                after[tensor].values[index],
                scaled.first_moments[tensor][index],
                scaled.second_moments[tensor][index],
            );
            if tensor == SCORER_SECOND_BIAS {
                // The gauge: anchored parameter, no moments.
                assert_eq!(p.to_bits(), scaled.scorer_bias_anchor_bits);
                assert_eq!((m.to_bits(), v.to_bits()), (0, 0));
                continue;
            }
            let (r, a) = (rest[tensor][index], announcement[tensor][index]);
            let (p0, m0, v0) = (
                before[tensor].values[index],
                start.first_moments[tensor][index],
                start.second_moments[tensor][index],
            );
            let first = m0 + ((r + scale * a) - m0) * (1.0 - ADAM_BETA1_V1);
            let second = v0 * ADAM_BETA2_V1 + (r + a) * (r + a) * (1.0 - ADAM_BETA2_V1);
            let parameter =
                p0 + (-step_size) * first / (second.sqrt() / bias2_sqrt + ADAM_EPSILON_V1);
            assert_eq!(
                (p.to_bits(), m.to_bits(), v.to_bits()),
                (parameter.to_bits(), first.to_bits(), second.to_bits()),
                "tensor {tensor} element {index}"
            );
            moved += usize::from(p.to_bits() != p0.to_bits());
        }
    }
    assert!(moved > 1000, "{moved}");

    // Nothing before the optimizer changes: the loss, its sums and every
    // selected output are the unscaled update's. The second moment is the
    // unscaled update's too (two buffers summed against one, so to rounding),
    // and the parameters are not.
    let mut plain = start.clone();
    let unscaled = announcement_step(&mut plain, &batch, &targets, &advantages, 1, None).unwrap();
    assert_eq!(plain.take_pregame_announcement_step_record_v1(), None);
    assert_eq!(result.loss.to_bits(), unscaled.loss.to_bits());
    assert_eq!(result.policy_sum.to_bits(), unscaled.policy_sum.to_bits());
    assert_eq!(result.value_sum.to_bits(), unscaled.value_sum.to_bits());
    assert_eq!(result.selected_outputs, unscaled.selected_outputs);
    assert_eq!(result.physical_terms, unscaled.physical_terms);
    // (r + a)^2 against the single buffer's g^2: the two sums differ by the
    // rounding of their many terms, which is relative to the terms (here the
    // tensor's largest gradient entry), not to the sum r + a.
    for tensor in 0..rest.len() {
        let largest = rest[tensor]
            .iter()
            .chain(&announcement[tensor])
            .fold(0.0f32, |largest, value| largest.max(value.abs()));
        let rounding = 1.0e-4 * largest;
        for index in 0..rest[tensor].len() {
            let (x, y) = (
                scaled.second_moments[tensor][index],
                plain.second_moments[tensor][index],
            );
            let (r, a) = (rest[tensor][index], announcement[tensor][index]);
            let bound = (1.0 - ADAM_BETA2_V1)
                * (2.0 * (r + a).abs() * rounding + rounding * rounding)
                + 1.0e-6 * y.abs();
            assert!(
                (x - y).abs() <= bound,
                "second moment tensor {tensor} element {index}: {x} vs {y} (bound {bound})"
            );
        }
    }
    assert_ne!(state_bits(&scaled), state_bits(&plain));
}

/// A batch without an announcement row trains bit for bit as without the
/// scale, on the sequential and on the exact parallel backward.
#[test]
fn pregame_announcement_step_without_announcement_rows_changes_no_bit() {
    let start = warmed_state();
    let fixture = Fixture::capture(start.model_v1());
    for (group_count, workers) in [(12usize, 1usize), (200, 4)] {
        let steps = many_substeps(&fixture, group_count);
        let batch = physical_groups(&steps);
        let (targets, advantages) = gae_inputs(&batch);
        let mut plain = start.clone();
        let mut scaled = start.clone();
        let expected =
            announcement_step(&mut plain, &batch, &targets, &advantages, workers, None).unwrap();
        let actual = announcement_step(
            &mut scaled,
            &batch,
            &targets,
            &advantages,
            workers,
            Some(0.03),
        )
        .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
        let record = scaled.take_pregame_announcement_step_record_v1().unwrap();
        assert_eq!(record.routed_groups, 0);
        assert_eq!(record.announcement_gradient_l2, 0.0);
        assert_eq!(state_bits(&scaled), state_bits(&plain));
        assert_eq!(
            scaled.state_sha256_v1().unwrap(),
            plain.state_sha256_v1().unwrap()
        );
    }
}

/// The scaled update keeps every bit across backward workers: the exact
/// parallel backward routes both buffers exactly as the sequential loop.
#[test]
fn pregame_announcement_step_keeps_every_bit_across_backward_workers() {
    use crate::native_policy_train_step_v1::exact_parallel_backward_v1::{
        with_exact_backward_hooks_for_test_v1 as with_hooks, ExactBackwardHooksForTestV1,
    };
    let start = warmed_state();
    let fixture = announcement_fixture(start.model_v1());
    // 399 substeps, about half of them in announcement rows: both passes are
    // shared by the workers. 99 substeps: the rest pass is shared, the
    // announcement pass (about 50 substeps) stays on the sequential loop.
    for (group_count, cases) in [
        (
            200usize,
            vec![(Some(37), 2usize, 2u64), (None, 4, 2), (Some(64), 8, 2)],
        ),
        (50, vec![(None, 3, 1)]),
    ] {
        let steps = many_substeps(&fixture, group_count);
        let batch = physical_groups(&steps);
        let (targets, advantages) = gae_inputs(&batch);
        let mut sequential = start.clone();
        let (expected, runs) = with_hooks(ExactBackwardHooksForTestV1::NONE, || {
            announcement_step(&mut sequential, &batch, &targets, &advantages, 1, Some(0.1)).unwrap()
        });
        assert_eq!(runs, 0);
        let expected_record = sequential
            .take_pregame_announcement_step_record_v1()
            .unwrap();
        assert_eq!(expected_record.routed_groups, group_count / 2);
        for (block_substeps, workers, parallel_runs) in cases {
            let hooks = ExactBackwardHooksForTestV1 {
                block_substeps,
                ..ExactBackwardHooksForTestV1::NONE
            };
            let mut parallel = start.clone();
            let (actual, runs) = with_hooks(hooks, || {
                announcement_step(
                    &mut parallel,
                    &batch,
                    &targets,
                    &advantages,
                    workers,
                    Some(0.1),
                )
                .unwrap()
            });
            assert_eq!(
                runs, parallel_runs,
                "{group_count} {block_substeps:?} {workers}"
            );
            assert_eq!(gradient_bits(&actual), gradient_bits(&expected));
            assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
            assert_eq!(
                parallel.take_pregame_announcement_step_record_v1().unwrap(),
                expected_record
            );
            assert_eq!(state_bits(&parallel), state_bits(&sequential));
        }
    }
}

/// The fixed-partition backward does not route the second buffer: refused,
/// with the state untouched and the scale cleared.
#[test]
fn pregame_announcement_step_is_refused_on_the_fixed_partition_backward() {
    let base = warmed_state();
    let fixture = announcement_fixture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let mut state = base.clone();
    state.set_pregame_announcement_step_scale_v1(Some(0.1));
    let error = state
        .train_step_gae_feature_transfer_profiled_v1(
            crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
            &groups,
            &targets,
            &advantages,
            VC,
            LR,
            Some(4),
            1,
            &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
        )
        .unwrap_err();
    assert_eq!(
        error,
        NativePolicyTrainErrorV1::PregameAnnouncementStep {
            code: "pregame-announcement-step-requires-sequential-backward"
        }
    );
    assert_eq!(state.pregame_announcement_step_scale_v1(), None);
    assert_eq!(state.take_pregame_announcement_step_record_v1(), None);
    assert_eq!(state_bits(&state), state_bits(&base));
    // Without the scale the same call trains.
    state
        .train_step_gae_feature_transfer_profiled_v1(
            crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
            &groups,
            &targets,
            &advantages,
            VC,
            LR,
            Some(4),
            1,
            &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
        )
        .unwrap();
}

/// Only the plain GAE objective takes the scale: the recovery loss, the
/// terminal loss, the weighted loss and every entry point behind the shared
/// helper refuse it and clear it.
#[test]
fn pregame_announcement_step_is_refused_outside_the_plain_gae_loss() {
    let base = warmed_state();
    let fixture = announcement_fixture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let expected = NativePolicyTrainErrorV1::PregameAnnouncementStep {
        code: "pregame-announcement-step-requires-plain-gae",
    };
    // The recovery loss (the GAE core with the exploration term).
    let mut recovery = base.clone();
    recovery.set_pregame_announcement_step_scale_v1(Some(0.1));
    assert_eq!(
        recovery
            .train_step_gae_recovery_v1(
                crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3,
                &groups,
                &targets,
                &advantages,
                VC,
                LR,
                0.0,
                1,
                false,
            )
            .unwrap_err(),
        expected
    );
    assert_eq!(recovery.pregame_announcement_step_scale_v1(), None);
    assert_eq!(state_bits(&recovery), state_bits(&base));
    // The terminal (v3) loss.
    let mut legacy = base.clone();
    legacy.set_pregame_announcement_step_scale_v1(Some(0.1));
    assert_eq!(
        legacy
            .train_step_feature_transfer_v3(&groups, VC, LR)
            .unwrap_err(),
        expected
    );
    assert_eq!(legacy.pregame_announcement_step_scale_v1(), None);
    assert_eq!(state_bits(&legacy), state_bits(&base));
    // The weighted loss.
    let mut weighted = base.clone();
    weighted.set_pregame_announcement_step_scale_v1(Some(0.1));
    let weights = vec![0.5f32; groups.len()];
    assert_eq!(
        weighted
            .train_step_weighted_feature_transfer_v3(&groups, &weights, VC, LR)
            .unwrap_err(),
        expected
    );
    assert_eq!(weighted.pregame_announcement_step_scale_v1(), None);
    assert_eq!(state_bits(&weighted), state_bits(&base));
    // The shared helper, as the CUDA, E-supported, soft-target, archive
    // distillation and retention entry points call it. A keep offset set at
    // the same time is reported first, and both are cleared.
    let mut helper = base.clone();
    helper.set_pregame_announcement_step_scale_v1(Some(0.1));
    assert_eq!(helper.require_no_london_keep_offset_v1(), Err(expected));
    assert_eq!(helper.pregame_announcement_step_scale_v1(), None);
    assert_eq!(helper.require_no_london_keep_offset_v1(), Ok(()));
    helper.set_pregame_announcement_step_scale_v1(Some(0.1));
    helper.set_london_keep_offset_v1(Some(OffsetVectorV1::scalar(1.0)));
    assert_eq!(
        helper.require_no_london_keep_offset_v1(),
        Err(NativePolicyTrainErrorV1::LondonKeepOffset {
            code: "london-keep-offset-requires-plain-gae"
        })
    );
    assert_eq!(helper.pregame_announcement_step_scale_v1(), None);
    assert_eq!(helper.london_keep_offset_v1(), None);
}

/// The scale covers the pinned net-8 update under the platform math only:
/// the portable math and the no-state-digest contract refuse it.
#[test]
fn pregame_announcement_step_is_refused_outside_the_net8_platform_update() {
    let base = warmed_state();
    let fixture = announcement_fixture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let expected = NativePolicyTrainErrorV1::PregameAnnouncementStep {
        code: "pregame-announcement-step-requires-net8-platform-math",
    };
    let mut portable = base.clone();
    portable.set_training_math_v1(TrainingMathV1::PortableV1);
    let before = state_bits(&portable);
    assert_eq!(
        announcement_step(&mut portable, &groups, &targets, &advantages, 1, Some(0.1)).unwrap_err(),
        expected
    );
    assert_eq!(portable.pregame_announcement_step_scale_v1(), None);
    assert_eq!(state_bits(&portable), before);
}

/// A pregame decision with two mulligan rows is not an announcement the
/// tensorizer writes: the step fails closed.
#[test]
fn pregame_announcement_step_refuses_a_malformed_announcement() {
    use crate::expanded_deck_training_v1::london_keep_offset_v1::MULLIGAN_FLAG_ACTION_COLUMN_V1;
    let base = warmed_state();
    let mut fixture = announcement_fixture(base.model_v1());
    let rows = fixture.logits[0].len();
    assert!(rows >= 2);
    let tensor = &mut fixture.tensors[0].common;
    let width = tensor.action_features.len() / rows;
    tensor.action_features[width + MULLIGAN_FLAG_ACTION_COLUMN_V1] = 1.0;
    refresh_first_group_outputs(base.model_v1(), &mut fixture);
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let mut state = base.clone();
    assert_eq!(
        announcement_step(&mut state, &groups, &targets, &advantages, 1, Some(0.1)).unwrap_err(),
        NativePolicyTrainErrorV1::PregameAnnouncementStep {
            code: "pregame-announcement-step-malformed-decision"
        }
    );
    assert_eq!(state_bits(&state), state_bits(&base));
    // Without the scale the decision is not read for announcement rows.
    announcement_step(&mut state, &groups, &targets, &advantages, 1, None).unwrap();
}

/// The scale lives for one step: consumed by a step that trains and by one
/// that fails early, and the record of a scaled step does not outlive the
/// next step.
#[test]
fn pregame_announcement_step_never_outlives_the_step_that_took_it() {
    let base = warmed_state();
    let fixture = announcement_fixture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let mut early = base.clone();
    early.set_pregame_announcement_step_scale_v1(Some(0.1));
    assert!(early
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, f32::NAN)
        .is_err());
    assert_eq!(early.pregame_announcement_step_scale_v1(), None);
    assert_eq!(early.take_pregame_announcement_step_record_v1(), None);
    assert_eq!(state_bits(&early), state_bits(&base));
    let mut ok = base.clone();
    ok.set_pregame_announcement_step_scale_v1(Some(0.1));
    ok.train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    assert_eq!(ok.pregame_announcement_step_scale_v1(), None);
    // The next step (outputs recorded by the updated model) has no scale and
    // drops the record.
    let next_fixture = announcement_fixture(ok.model_v1());
    let next_steps = next_fixture.substeps();
    let next_groups = physical_groups(&next_steps);
    let (targets, advantages) = gae_inputs(&next_groups);
    ok.train_step_gae_feature_transfer_v3(&next_groups, &targets, &advantages, VC, LR)
        .unwrap();
    assert_eq!(ok.take_pregame_announcement_step_record_v1(), None);
}

/// The exact GPU learner does not route the second buffer: with one installed
/// the scaled step is refused (no CPU fallback under a set scale).
#[cfg(feature = "gpu-exact-v1")]
#[test]
#[ignore = "needs a CUDA device (MTG_KERNEL_GPU_EXACT_TEST_ORDINAL); run alone"]
fn pregame_announcement_step_is_refused_with_an_exact_gpu_learner() {
    let ordinal: usize = std::env::var("MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
        .expect("set MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
        .parse()
        .unwrap();
    let base = warmed_state();
    let fixture = announcement_fixture(base.model_v1());
    let steps = many_substeps(&fixture, 200);
    let batch = physical_groups(&steps);
    let (targets, advantages) = gae_inputs(&batch);
    crate::gpu_exact_v1::install_learner_v1(ordinal).unwrap();
    let mut state = base.clone();
    assert_eq!(
        announcement_step(&mut state, &batch, &targets, &advantages, 4, Some(0.1)).unwrap_err(),
        NativePolicyTrainErrorV1::PregameAnnouncementStep {
            code: "pregame-announcement-step-requires-cpu-backward"
        }
    );
    assert_eq!(state.pregame_announcement_step_scale_v1(), None);
    assert_eq!(state_bits(&state), state_bits(&base));
}

// Priority pass offset (`expanded_deck_training_v1::priority_pass_offset_v1`).

use crate::expanded_deck_training_v1::priority_pass_offset_v1::{
    pass_offset_logits_v1, PassOffsetMarksV1,
};

fn pass_marks(offset: f32, rows: [Option<u32>; 3]) -> Option<PassOffsetMarksV1> {
    Some(PassOffsetMarksV1 {
        offset,
        rows: rows.to_vec(),
    })
}

fn output_at(
    result: &NativePolicyTrainStepResultV1,
    group: usize,
    substep: usize,
) -> NativeSelectedOutputV1 {
    result
        .selected_outputs
        .iter()
        .find(|o| o.group_index == group && o.substep_index == substep)
        .unwrap()
        .clone()
}

/// The marked rows train on the log-softmax of exactly the logits the
/// collector sampled from (`pass_offset_logits_v1`, the same helper);
/// unmarked rows and every raw output stay as they were.
#[test]
fn priority_pass_offset_trains_on_the_sampled_distribution() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = Fixture::capture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let offset = 3.25f32;
    let last = (fixture.logits[1].len() - 1) as u32;
    let mut plain = base.clone();
    let mut shifted = base.clone();
    // Group 0 substep 0 (selected row 0) has its Pass row at 1, so the
    // offset lowers the selected row's probability; group 1's only substep
    // selected its marked row, which the offset raises.
    shifted.set_priority_pass_offset_v1(pass_marks(offset, [Some(1), None, Some(last)]));
    let a = plain
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    let b = shifted
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    assert_eq!(shifted.priority_pass_offset_v1(), None);
    for (group, tensor, pass_row, selected) in
        [(0usize, 0usize, 1u32, 0usize), (1, 1, last, last as usize)]
    {
        let raw: Vec<f32> = fixture.logits[tensor]
            .iter()
            .map(|b| f32::from_bits(*b))
            .collect();
        let sampled = pass_offset_logits_v1(&raw, pass_row, offset).unwrap();
        let (expected, _) =
            selected_log_softmax_math_v1(&sampled, selected, TrainingMathV1::PlatformLibm).unwrap();
        let (with, without) = (output_at(&b, group, 0), output_at(&a, group, 0));
        assert_eq!(
            with.selected_log_probability.to_bits(),
            expected.to_bits(),
            "group {group}"
        );
        assert_ne!(
            with.selected_log_probability.to_bits(),
            without.selected_log_probability.to_bits()
        );
        // Raw outputs stay raw.
        assert_eq!(
            with.selected_logit.to_bits(),
            without.selected_logit.to_bits()
        );
        assert_eq!(with.value.to_bits(), without.value.to_bits());
    }
    let marked_up = output_at(&b, 1, 0).selected_log_probability;
    assert!(marked_up > output_at(&a, 1, 0).selected_log_probability);
    // The unmarked substep trains exactly as without the offset.
    assert_eq!(output_at(&a, 0, 1), output_at(&b, 0, 1));
    assert_ne!(a.gradients, b.gradients);
}

/// Under a nonzero priority pass offset (3.25, and 1e6 where the offset
/// saturates the Pass row), the sequential backward's transposed kernels give
/// the reference loops' gradients, telemetry and state bit for bit.
#[test]
fn priority_pass_offset_keeps_the_reference_bits_in_the_sequential_backward() {
    use crate::native_policy_train_step_v1::accumulate_transposed_v1::{
        transposed_layers_for_test_v1 as transposed_layers,
        with_reference_sequential_backward_for_test_v1 as with_reference,
    };
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = Fixture::capture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let last = (fixture.logits[1].len() - 1) as u32;
    let mut plain = base.clone();
    let unshifted = plain
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    for offset in [3.25f32, 1.0e6] {
        let marks = pass_marks(offset, [Some(1), None, Some(last)]);
        let mut reference = base.clone();
        reference.set_priority_pass_offset_v1(marks.clone());
        let before = transposed_layers();
        let expected = with_reference(|| {
            reference
                .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
                .unwrap()
        });
        assert_eq!(transposed_layers(), before, "offset {offset}");
        let mut transposed = base.clone();
        transposed.set_priority_pass_offset_v1(marks);
        let actual = transposed
            .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
            .unwrap();
        assert!(transposed_layers().0 > before.0, "offset {offset}");
        assert_eq!(
            gradient_bits(&actual),
            gradient_bits(&expected),
            "offset {offset}"
        );
        // Debug prints every finite float in shortest round-trip form, so
        // for finite values equal text is equal bits; it does not show a
        // NaN's payload, which the gradient and state comparisons cover
        // through to_bits.
        assert_eq!(
            format!("{actual:?}"),
            format!("{expected:?}"),
            "offset {offset}"
        );
        assert_eq!(
            state_bits(&transposed),
            state_bits(&reference),
            "offset {offset}"
        );
        // The offset really changes the step.
        assert_ne!(
            gradient_bits(&actual),
            gradient_bits(&unshifted),
            "offset {offset}"
        );
    }
}

/// The same with precomputed forward tapes and the exact parallel backward:
/// 399 substeps with Pass rows marked on two of every three, sequential
/// reference loops against forward and backward workers.
#[test]
fn priority_pass_offset_keeps_every_bit_across_forward_and_backward_workers() {
    use crate::native_policy_train_step_v1::accumulate_transposed_v1::with_reference_sequential_backward_for_test_v1 as with_reference;
    use crate::native_policy_train_step_v1::exact_parallel_backward_v1::{
        with_exact_backward_hooks_for_test_v1 as with_hooks, ExactBackwardHooksForTestV1,
    };
    use crate::native_policy_train_step_v1::take_effective_update_workers_for_test_v1 as take_workers;
    let base = model();
    let fixture = Fixture::capture(&base);
    let steps = many_substeps(&fixture, 200);
    let batch = physical_groups(&steps);
    let start = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    // A Pass row inside each substep's decision on two of every three
    // substeps, the selected row itself on some of them.
    let rows: Vec<Option<u32>> = steps
        .iter()
        .enumerate()
        .flat_map(|(group, substeps)| (0..substeps.len()).map(move |substep| (group, substep)))
        .enumerate()
        .map(|(index, (group, substep))| {
            let tensor = (group + substep) % 2;
            let width = fixture.logits[tensor].len();
            (index % 3 != 2).then(|| ((group * 5 + substep) % width) as u32)
        })
        .collect();
    for offset in [3.25f32, 1.0e6] {
        let marks = Some(PassOffsetMarksV1 {
            offset,
            rows: rows.clone(),
        });
        let mut sequential = start.clone();
        sequential.set_priority_pass_offset_v1(marks.clone());
        take_workers();
        let (expected, runs) = with_hooks(ExactBackwardHooksForTestV1::NONE, || {
            with_reference(|| profiled_step(&mut sequential, &batch, 1).unwrap())
        });
        assert_eq!(runs, 0);
        // One forward worker: the tapes are made inline, not precomputed.
        assert_eq!(take_workers().0, 1, "offset {offset}");
        for (block_substeps, workers) in [(Some(37), 2), (None, 4), (Some(64), 8)] {
            let hooks = ExactBackwardHooksForTestV1 {
                block_substeps,
                ..ExactBackwardHooksForTestV1::NONE
            };
            let mut parallel = start.clone();
            parallel.set_priority_pass_offset_v1(marks.clone());
            take_workers();
            let (actual, runs) = with_hooks(hooks, || {
                profiled_step(&mut parallel, &batch, workers).unwrap()
            });
            assert_eq!(runs, 1, "offset {offset} {block_substeps:?} {workers}");
            // The forward tapes were precomputed on the requested workers
            // (399 substeps are enough for each of them).
            assert_eq!(take_workers().0, workers, "offset {offset} {workers}");
            assert_eq!(
                gradient_bits(&actual),
                gradient_bits(&expected),
                "offset {offset} {workers}"
            );
            assert_eq!(
                format!("{actual:?}"),
                format!("{expected:?}"),
                "offset {offset} {workers}"
            );
            assert_eq!(
                state_bits(&parallel),
                state_bits(&sequential),
                "offset {offset} {workers}"
            );
        }
    }
}

#[test]
fn priority_pass_offset_without_marks_or_at_zero_changes_no_bit() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = Fixture::capture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let mut plain = base.clone();
    let reference = plain
        .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
        .unwrap();
    for marks in [
        pass_marks(5.0, [None, None, None]),
        pass_marks(0.0, [Some(1), Some(0), Some(0)]),
    ] {
        let mut offset = base.clone();
        offset.set_priority_pass_offset_v1(marks);
        let result = offset
            .train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
            .unwrap();
        assert_eq!(result.selected_outputs, reference.selected_outputs);
        assert_eq!(result.gradients, reference.gradients);
        assert_eq!(result.loss.to_bits(), reference.loss.to_bits());
        assert_eq!(state_bits(&offset), state_bits(&plain));
    }
}

#[test]
fn priority_pass_offset_is_refused_off_the_plain_gae_loss_and_with_bad_marks() {
    let base = NativePolicyValueTrainStateV1::new_v1(model()).unwrap();
    let fixture = Fixture::capture(base.model_v1());
    let steps = fixture.substeps();
    let groups = groups(&steps);
    let (targets, advantages) = gae_inputs(&groups);
    let refused = |code| NativePolicyTrainErrorV1::PriorityPassOffset { code };
    // Another loss, through the shared refusal helper.
    let mut legacy = base.clone();
    legacy.set_priority_pass_offset_v1(pass_marks(1.0, [Some(0), None, None]));
    assert_eq!(
        legacy
            .train_step_feature_transfer_v3(&groups, VC, LR)
            .unwrap_err(),
        refused("priority-pass-offset-requires-plain-gae")
    );
    assert_eq!(legacy.priority_pass_offset_v1(), None);
    assert_eq!(state_bits(&legacy), state_bits(&base));
    let mut weighted = base.clone();
    weighted.set_priority_pass_offset_v1(pass_marks(1.0, [Some(0), None, None]));
    let weights = vec![0.5f32; groups.len()];
    assert_eq!(
        weighted
            .train_step_weighted_feature_transfer_v3(&groups, &weights, VC, LR)
            .unwrap_err(),
        refused("priority-pass-offset-requires-plain-gae")
    );
    assert_eq!(weighted.priority_pass_offset_v1(), None);
    let mut helper = base.clone();
    assert_eq!(helper.require_no_london_keep_offset_v1(), Ok(()));
    helper.set_priority_pass_offset_v1(pass_marks(1.0, [None, None, None]));
    assert_eq!(
        helper.require_no_london_keep_offset_v1(),
        Err(refused("priority-pass-offset-requires-plain-gae"))
    );
    assert_eq!(helper.priority_pass_offset_v1(), None);
    // Marks that do not fit the batch, an invalid offset and a row outside
    // the decision are refused before any state change, and cleared.
    for (marks, code) in [
        (
            Some(PassOffsetMarksV1 {
                offset: 1.0,
                rows: vec![None, None],
            }),
            "priority-pass-offset-marks-differ-from-the-batch",
        ),
        (
            pass_marks(-1.0, [None, None, None]),
            "priority-pass-offset-marks-differ-from-the-batch",
        ),
        (
            pass_marks(1.0, [Some(fixture.logits[0].len() as u32), None, None]),
            "priority-pass-offset-malformed-decision",
        ),
    ] {
        let mut bad = base.clone();
        bad.set_priority_pass_offset_v1(marks);
        assert_eq!(
            bad.train_step_gae_feature_transfer_v3(&groups, &targets, &advantages, VC, LR)
                .unwrap_err(),
            refused(code)
        );
        assert_eq!(bad.priority_pass_offset_v1(), None);
        assert_eq!(state_bits(&bad), state_bits(&base));
    }
}

/// `collection_policy_lag_v1`'s gradient point: the step's forward, bit check
/// and backward evaluate at the point, and its Adam step moves the state's own
/// parameters and moments. A batch recorded at the point fails the bit check
/// at the state's own parameters and passes with the point set; the gradient,
/// loss and gauge are those of a plain step taken at the point; the new state
/// is Adam's from the state's own parameters and moments with that gradient; a
/// point equal to the state's own parameters is the plain step bit for bit;
/// the point lives one step; any other learner path refuses it; and a point
/// under another gauge anchor is refused.
#[test]
fn a_gradient_point_differentiates_there_and_steps_the_state() {
    let base = model();
    let targets = [0.25, -0.1];
    let advantages = [0.2, -0.3];
    // The point: the base parameters, which played the batch.
    let behaviour = NativePolicyValueTrainStateV1::new_v1(base.clone()).unwrap();
    let fixture = Fixture::capture(behaviour.model_v1());
    let steps = fixture.substeps();
    let batch = groups(&steps);
    // The state the step moves: one plain step past the point, so its
    // parameters and moments differ from the point's.
    let mut state = behaviour.clone();
    state
        .train_step_gae_feature_transfer_v3(&batch, &[0.3, -0.2], &[0.15, -0.4], VC, LR)
        .unwrap();
    assert_ne!(state_bits(&state), state_bits(&behaviour));

    // Without the point the recorded rows are not the state's own outputs.
    let mut unpointed = state.clone();
    assert!(matches!(
        unpointed.train_step_gae_feature_transfer_v3(&batch, &targets, &advantages, VC, LR),
        Err(NativePolicyTrainErrorV1::RecomputedLogitBitsMismatch { .. })
            | Err(NativePolicyTrainErrorV1::RecomputedValueBitsMismatch { .. })
    ));
    assert_eq!(state_bits(&unpointed), state_bits(&state));

    // With it, the step differentiates at the point ...
    let mut pointed = state.clone();
    pointed.set_gradient_point_v1(Some(behaviour.model_v1().parameter_snapshot_v1()));
    let lagged = pointed
        .train_step_gae_feature_transfer_v3(&batch, &targets, &advantages, VC, LR)
        .unwrap();
    assert!(!pointed.gradient_point_pending_v1());
    let mut at_point = behaviour.clone();
    let reference = at_point
        .train_step_gae_feature_transfer_v3(&batch, &targets, &advantages, VC, LR)
        .unwrap();
    assert_eq!(lagged.gradients, reference.gradients);
    assert_eq!(lagged.loss.to_bits(), reference.loss.to_bits());
    assert_eq!(lagged.policy_sum.to_bits(), reference.policy_sum.to_bits());
    assert_eq!(lagged.value_sum.to_bits(), reference.value_sum.to_bits());
    assert_eq!(lagged.selected_outputs, reference.selected_outputs);
    assert_eq!(
        lagged.scorer_bias_gauge.raw_gradient_residual.to_bits(),
        reference.scorer_bias_gauge.raw_gradient_residual.to_bits()
    );
    assert_eq!(lagged.adam_step, state.adam_step_v1() + 1);
    // ... and Adam moves the state's own parameters and moments.
    let gradients: Vec<Vec<f32>> = reference
        .gradients
        .iter()
        .map(|gradient| gradient.values.clone())
        .collect();
    let (mut parameters, mut first, mut second) = adam_update(
        &state.model_v1().parameter_snapshot_v1(),
        &gradients,
        &state.first_moments,
        &state.second_moments,
        state.adam_step_v1() + 1,
        LR,
        TrainingMathV1::PlatformLibm,
    )
    .unwrap();
    parameters[SCORER_SECOND_BIAS].values[0] = f32::from_bits(state.scorer_bias_anchor_bits);
    first[SCORER_SECOND_BIAS][0] = 0.0;
    second[SCORER_SECOND_BIAS][0] = 0.0;
    let mut expected = Vec::new();
    for parameter in &parameters {
        expected.extend(parameter.values.iter().map(|value| value.to_bits()));
    }
    for values in first.iter().chain(&second) {
        expected.extend(values.iter().map(|value| value.to_bits()));
    }
    assert_eq!(
        state_bits(&pointed),
        (
            state.adam_step_v1() + 1,
            state.scorer_bias_anchor_bits,
            expected
        )
    );
    // The step at the point itself moved the point's state instead.
    assert_ne!(state_bits(&pointed), state_bits(&at_point));

    // A point equal to the state's own parameters is the plain step.
    let own_fixture = Fixture::capture(state.model_v1());
    let own_steps = own_fixture.substeps();
    let own_batch = groups(&own_steps);
    let mut own = state.clone();
    own.set_gradient_point_v1(Some(state.model_v1().parameter_snapshot_v1()));
    let mut plain = state.clone();
    assert_eq!(
        own.train_step_gae_feature_transfer_v3(&own_batch, &targets, &advantages, VC, LR)
            .unwrap(),
        plain
            .train_step_gae_feature_transfer_v3(&own_batch, &targets, &advantages, VC, LR)
            .unwrap()
    );
    assert_eq!(state_bits(&own), state_bits(&plain));

    // Any other learner path refuses a set point and clears it.
    let mut refused = state.clone();
    refused.set_gradient_point_v1(Some(behaviour.model_v1().parameter_snapshot_v1()));
    assert_eq!(
        refused
            .train_step_feature_transfer_v3(&batch, VC, LR)
            .unwrap_err(),
        NativePolicyTrainErrorV1::CollectionPolicyLag {
            code: "collection-policy-lag-requires-plain-gae"
        }
    );
    assert!(!refused.gradient_point_pending_v1());
    assert_eq!(state_bits(&refused), state_bits(&state));

    // A point under another gauge anchor is refused before any work.
    let mut anchored = state.clone();
    let mut point = behaviour.model_v1().parameter_snapshot_v1();
    point[SCORER_SECOND_BIAS].values[0] += 1.0;
    anchored.set_gradient_point_v1(Some(point));
    assert_eq!(
        anchored
            .train_step_gae_feature_transfer_v3(&batch, &targets, &advantages, VC, LR)
            .unwrap_err(),
        NativePolicyTrainErrorV1::CollectionPolicyLag {
            code: "collection-policy-lag-gradient-point-anchor-differs"
        }
    );
    assert!(!anchored.gradient_point_pending_v1());
    assert_eq!(state_bits(&anchored), state_bits(&state));
}

/// CPU placement (L1 partition delta §3.2; review round 1, finding 1): the
/// update's GAE forward workers and the exact backward's helpers register as
/// learner threads before any work. Each family is checked in its own
/// overlap: its first thread registers on the learner set L; the overlap is
/// then closed from another thread once the worker completes its first
/// item. The worker and its expectation move to the granted CPUs G.
#[test]
fn placed_gae_workers_register_and_take_g_when_an_overlap_closes_v1() {
    use crate::cpu_placement_v1::test_support_v1::{platform_controller_v1, with_installed_v1};
    use crate::cpu_placement_v1::{
        attach_run_v1, close_overlap_v1, open_overlap_v1, HookCallV1, HookPointV1, PlacementModeV1,
        RoleV1,
    };
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;
    let controller = platform_controller_v1(PlacementModeV1::Partition, Some(1))
        .expect("a partition needs two granted CPUs");
    let (granted, _, learner) = controller.sets_v1();
    let base = model();
    let fixture = Fixture::capture(&base);
    // 399 substeps: two forward workers and one backward helper.
    let steps = many_substeps(&fixture, 200);
    let batch = physical_groups(&steps);
    // Each family's step starts from this state: the fixture's recorded
    // outputs are the initial model's, which an earlier step would move.
    let start = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                with_installed_v1(controller, || {
                    let run = attach_run_v1(false, std::path::Path::new("/never-written"))
                        .unwrap()
                        .unwrap();
                    let generation = controller.attached_v1().unwrap();
                    for family in ["native-gae-forward-", "native-gae-backward-"] {
                        let guard = open_overlap_v1(1).unwrap().unwrap();
                        let (_, token) = guard.helper_v1();
                        let forced = Arc::new(Mutex::new(None::<i32>));
                        // Give a backward helper its first item even if the
                        // run thread would otherwise drain the queue alone.
                        let (progress_tx, progress_rx) = mpsc::channel();
                        let progress_rx = Mutex::new(Some(progress_rx));
                        controller.set_test_hook_v1(Some(Arc::new({
                            let forced = Arc::clone(&forced);
                            move |call: &HookCallV1| {
                                if family == "native-gae-backward-"
                                    && call.point == HookPointV1::BeforeBackwardMainDrain
                                {
                                    if let Some(progress) = progress_rx.lock().unwrap().take() {
                                        progress
                                            .recv_timeout(Duration::from_secs(30))
                                            .expect("a backward helper must complete an item");
                                    }
                                    return;
                                }
                                if call.point != HookPointV1::WorkerProgress
                                    || !call
                                        .name
                                        .as_deref()
                                        .is_some_and(|name| name.starts_with(family))
                                {
                                    return;
                                }
                                assert_eq!(call.role, RoleV1::Learner);
                                assert_eq!(call.batch, None);
                                assert_eq!(call.generation, generation);
                                let mut forced = forced.lock().unwrap();
                                if forced.is_some() {
                                    return;
                                }
                                let os = controller.os_v1();
                                let tid = os.tid_v1();
                                let expected = || {
                                    controller
                                        .registered_v1()
                                        .into_iter()
                                        .find(|entry| entry.0 == tid)
                                        .map(|entry| (entry.1, entry.3.mask))
                                };
                                assert_eq!(
                                    expected(),
                                    Some((RoleV1::Learner, learner)),
                                    "{family}"
                                );
                                assert_eq!(os.mask_v1(tid).unwrap(), learner, "{family}");
                                std::thread::spawn(move || close_overlap_v1(Some(token)))
                                    .join()
                                    .unwrap();
                                assert_eq!(os.mask_v1(tid).unwrap(), granted, "{family}");
                                assert_eq!(
                                    expected(),
                                    Some((RoleV1::Learner, granted)),
                                    "{family}"
                                );
                                *forced = Some(tid);
                                progress_tx.send(()).unwrap();
                            }
                        })));
                        let step = profiled_step(&mut start.clone(), &batch, 2);
                        controller.set_test_hook_v1(None);
                        step.unwrap();
                        assert!(
                            forced.lock().unwrap().is_some(),
                            "no {family}* thread performed work in the overlap"
                        );
                        drop(guard);
                    }
                    run.finish_v1(Ok(serde_json::json!({}))).unwrap();
                })
            })
            .join()
            .unwrap()
    });
    let degradations: Vec<_> = controller
        .history_v1()
        .into_iter()
        .filter(|event| event.degradation)
        .collect();
    assert!(degradations.is_empty(), "{degradations:?}");
}

/// Delta §3.2, "Generation check": a GAE forward worker refused by its
/// generation does no work, so the step fails instead of running the
/// worker's share unplaced, and the state is unchanged (review round 1,
/// finding 5).
#[test]
fn refused_gae_forward_workers_do_no_work_v1() {
    use crate::cpu_placement_v1::test_support_v1::{on_stale_thread_v1, platform_controller_v1};
    use crate::cpu_placement_v1::{PlacementModeV1, RoleV1};
    let base = model();
    let fixture = Fixture::capture(&base);
    let steps = many_substeps(&fixture, 200);
    let batch = physical_groups(&steps);
    let mut state = NativePolicyValueTrainStateV1::new_v1(base).unwrap();
    let before = state_bits(&state);
    let controller = platform_controller_v1(PlacementModeV1::Shared, None).unwrap();
    let outcome = on_stale_thread_v1(controller, RoleV1::Learner, || {
        profiled_step(&mut state, &batch, 2).map(|_| ())
    });
    let error = outcome.expect_err("a refused forward worker fails the step");
    assert!(format!("{error:?}").contains("CpuPlacement"), "{error:?}");
    assert_eq!(state_bits(&state), before);
}
