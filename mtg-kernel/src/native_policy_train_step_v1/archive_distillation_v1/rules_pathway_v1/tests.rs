use super::*;
use crate::line_b_teacher_target_v1::line_b_softmax_v1;
use crate::native_flat_tensorizer_v3::{encoded_decision_view_v3, NativeFlatDecisionTensorV3};
use crate::native_policy_train_step_v1::tests::real_map_training_tensor_v3;

const LR: f32 = 1e-4;
const WIDTH: usize = 7;

fn model() -> NativePolicyValueNetV1 {
    NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1()).unwrap()
}

fn tensor() -> NativeFlatDecisionTensorV3 {
    real_map_training_tensor_v3()
}

/// Rows covering every card token the fixture reads, some features zero.
fn pathway(tensor: &NativeFlatDecisionTensorV3) -> RulesPathwayV1 {
    let cards = *tensor.common.object_card_ids.iter().max().unwrap() as usize;
    assert!(cards > 0, "the fixture reads at least one card");
    let rows = (0..cards * WIDTH)
        .map(|i| ((i * 7 + 3) % 5) as f32 / 5.0)
        .collect();
    RulesPathwayV1::new_v1(rows, cards, WIDTH).unwrap()
}

fn nonzero_weight(pathway: &mut RulesPathwayV1) {
    let weight = (0..CARD_EMBEDDING_DIM_V1 * WIDTH)
        .map(|i| ((i * 13 % 11) as f32 - 5.0) * 0.05)
        .collect();
    pathway.set_weight_v1(weight);
}

fn config(model: &NativePolicyValueNetV1) -> NativePolicyValueModelConfigV1 {
    input_config_v1(model, FreshLineageGenerationV1::V3)
}

/// A target far from the model: one-hot at its lowest-probability action.
fn far_target(
    model: &NativePolicyValueNetV1,
    tensor: &NativeFlatDecisionTensorV3,
) -> LineBSoftmaxV1 {
    let logits = model
        .forward_feature_transfer_v3(encoded_decision_view_v3(tensor))
        .unwrap()
        .logits;
    let worst = logits
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.total_cmp(b.1))
        .unwrap()
        .0;
    one_hot_target_v1(logits.len(), worst).unwrap()
}

fn input<'a>(
    tensor: &'a NativeFlatDecisionTensorV3,
    target: &'a LineBSoftmaxV1,
) -> ExternalAuxiliaryInputV1<'a> {
    ExternalAuxiliaryInputV1 {
        direction: LineBDivergenceV1::Forward,
        coefficient: 1.0,
        denominator: 1,
        cap: None,
        step_telemetry: false,
        policy_mask: Vec::new(),
        rows: vec![ExternalAuxiliaryRowV1 {
            encoded: encoded_decision_view_v3(tensor),
            target,
        }],
    }
}

/// The term's loss and its full gradient at `parameters`.
fn loss_and_gradient(
    parameters: &[NativeNamedParameterV1],
    config: NativePolicyValueModelConfigV1,
    input: &ExternalAuxiliaryInputV1<'_>,
) -> (f64, Vec<Vec<f32>>) {
    let terms = external_auxiliary_terms_v1(input, parameters, None, config).unwrap();
    let mut gradients: Vec<Vec<f32>> = parameters
        .iter()
        .map(|p| vec![0.0; p.values.len()])
        .collect();
    let mut gauge = ScorerBiasGaugeAccumulatorV1::default();
    let result = terms
        .combine_v1(parameters, &mut gradients, &mut gauge)
        .unwrap();
    (result.auxiliary_loss, gradients)
}

#[test]
fn zero_weight_reads_the_table_bit_for_bit() {
    let model = model();
    let parameters = model.parameter_snapshot_v1();
    let pathway = pathway(&tensor());
    let effective = pathway.effective_parameters_v1(&parameters).unwrap();
    assert_eq!(effective, parameters);
}

#[test]
fn tokens_read_their_card_row_and_padding_reads_nothing() {
    let mut pathway = pathway(&tensor());
    nonzero_weight(&mut pathway);
    assert_eq!(pathway.delta_v1(0), [0.0; CARD_EMBEDDING_DIM_V1]);
    assert_eq!(
        pathway.delta_v1(pathway.cards_v1() + 1),
        [0.0; CARD_EMBEDDING_DIM_V1]
    );
    // Token 1 reads row 0 exactly.
    let x: Vec<f32> = (0..WIDTH).map(|i| ((i * 7 + 3) % 5) as f32 / 5.0).collect();
    let w = pathway.weight_v1();
    let expected: Vec<f32> = (0..CARD_EMBEDDING_DIM_V1)
        .map(|k| {
            let mut sum = 0.0f32;
            for f in 0..WIDTH {
                if x[f] != 0.0 {
                    sum += w[k * WIDTH + f] * x[f];
                }
            }
            sum
        })
        .collect();
    assert_eq!(pathway.delta_v1(1).to_vec(), expected);
    // Padding stays zero in the effective table.
    let effective = pathway
        .effective_parameters_v1(&model().parameter_snapshot_v1())
        .unwrap();
    assert!(effective[CARD_EMBEDDING].values[..CARD_EMBEDDING_DIM_V1]
        .iter()
        .all(|v| v.to_bits() == 0));
}

#[test]
fn nonzero_weight_training_forward_matches_the_model_forward() {
    let model = model();
    let tensor = tensor();
    let mut pathway = pathway(&tensor);
    nonzero_weight(&mut pathway);
    let effective = pathway
        .effective_parameters_v1(&model.parameter_snapshot_v1())
        .unwrap();
    assert_ne!(effective, model.parameter_snapshot_v1());
    let tape = forward_with_tape(
        &effective,
        config(&model),
        encoded_decision_view_v3(&tensor),
        TrainingMathV1::PlatformLibm,
    )
    .unwrap();
    let mut scored = model.clone();
    scored.replace_parameter_snapshot_v1(&effective).unwrap();
    let output = scored
        .forward_feature_transfer_v3(encoded_decision_view_v3(&tensor))
        .unwrap();
    let base = model
        .forward_feature_transfer_v3(encoded_decision_view_v3(&tensor))
        .unwrap();
    assert_eq!(bits_of(tape.logits_v1()), bits_of(&output.logits));
    assert_eq!(tape.value_v1().to_bits(), output.value.to_bits());
    assert_ne!(bits_of(&output.logits), bits_of(&base.logits));
}

#[test]
fn weight_gradient_matches_finite_differences() {
    let model = model();
    let tensor = tensor();
    let config = config(&model);
    let target = far_target(&model, &tensor);
    let input = input(&tensor, &target);
    let mut pathway = pathway(&tensor);
    nonzero_weight(&mut pathway);
    let parameters = model.parameter_snapshot_v1();
    let (_, gradients) = loss_and_gradient(
        &pathway.effective_parameters_v1(&parameters).unwrap(),
        config,
        &input,
    );
    let analytic = pathway
        .weight_gradient_v1(&gradients[CARD_EMBEDDING])
        .unwrap();
    let norm = analytic
        .iter()
        .map(|&g| f64::from(g) * f64::from(g))
        .sum::<f64>()
        .sqrt();
    assert!(norm > 0.0, "the pathway has no gradient");
    // Along the unit gradient direction d the directional derivative is |g|;
    // a central difference over the whole weight pools every entry's signal.
    let at = |h: f64| {
        let mut p = pathway.clone();
        let w: Vec<f32> = p
            .weight_v1()
            .iter()
            .zip(&analytic)
            .map(|(&w, &g)| (f64::from(w) + h * f64::from(g) / norm) as f32)
            .collect();
        p.set_weight_v1(w);
        loss_and_gradient(
            &p.effective_parameters_v1(&parameters).unwrap(),
            config,
            &input,
        )
        .0
    };
    for h in [1e-2, 3e-2] {
        let numeric = (at(h) - at(-h)) / (2.0 * h);
        assert!(
            (numeric - norm).abs() <= 0.05 * norm,
            "h {h}: analytic {norm}, numeric {numeric}"
        );
    }
}

#[test]
fn zero_weight_step_matches_the_plain_step_and_moves_the_weight() {
    let model = model();
    let tensor = tensor();
    let target = far_target(&model, &tensor);
    let input = input(&tensor, &target);
    let mut plain = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    let mut with = plain.clone();
    let mut pathway = pathway(&tensor);
    plain
        .train_step_auxiliary_only_v1(FreshLineageGenerationV1::V3, LR, &[&input])
        .unwrap();
    with.auxiliary_only_step_v1(
        FreshLineageGenerationV1::V3,
        LR,
        &[&input],
        ArchiveDistillationUpdateScopeV1::FullNetwork,
        Some(&mut pathway),
    )
    .unwrap();
    assert_eq!(
        plain.model_v1().parameter_snapshot_v1(),
        with.model_v1().parameter_snapshot_v1()
    );
    assert_eq!(plain.adam_step_v1(), with.adam_step_v1());
    assert!(pathway.weight_norm_v1() > 0.0);
    assert!(pathway.last_gradient_norm_v1() > 0.0);
    // A second step reads the moved weight, so the networks now differ.
    plain
        .train_step_auxiliary_only_v1(FreshLineageGenerationV1::V3, LR, &[&input])
        .unwrap();
    with.auxiliary_only_step_v1(
        FreshLineageGenerationV1::V3,
        LR,
        &[&input],
        ArchiveDistillationUpdateScopeV1::FullNetwork,
        Some(&mut pathway),
    )
    .unwrap();
    assert_ne!(
        plain.model_v1().parameter_snapshot_v1(),
        with.model_v1().parameter_snapshot_v1()
    );
}

#[test]
fn parent_targets_leave_a_zero_weight_at_zero() {
    let model = model();
    let tensor = tensor();
    let logits: Vec<f64> = model
        .forward_feature_transfer_v3(encoded_decision_view_v3(&tensor))
        .unwrap()
        .logits
        .iter()
        .map(|&z| f64::from(z))
        .collect();
    let target = line_b_softmax_v1(&logits).unwrap();
    let input = input(&tensor, &target);
    let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
    let mut pathway = pathway(&tensor);
    let before = pathway.clone();
    state
        .auxiliary_only_step_v1(
            FreshLineageGenerationV1::V3,
            LR,
            &[&input],
            ArchiveDistillationUpdateScopeV1::FullNetwork,
            Some(&mut pathway),
        )
        .unwrap();
    assert_eq!(pathway.state_bits_v1(), before.state_bits_v1());
    assert_eq!(
        model.parameter_snapshot_v1(),
        state.model_v1().parameter_snapshot_v1()
    );
}

#[test]
fn the_pathway_trains_the_full_network_only() {
    let model = model();
    let tensor = tensor();
    let target = far_target(&model, &tensor);
    let input = input(&tensor, &target);
    let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
    let mut pathway = pathway(&tensor);
    assert!(state
        .auxiliary_only_step_v1(
            FreshLineageGenerationV1::V3,
            LR,
            &[&input],
            ArchiveDistillationUpdateScopeV1::ScorerOnly,
            Some(&mut pathway),
        )
        .is_err());
}

#[test]
fn rows_must_be_finite_and_sized() {
    assert!(RulesPathwayV1::new_v1(vec![0.0; 6], 2, 3).is_ok());
    assert!(RulesPathwayV1::new_v1(vec![0.0; 5], 2, 3).is_err());
    assert!(RulesPathwayV1::new_v1(vec![f32::NAN; 6], 2, 3).is_err());
    assert!(RulesPathwayV1::new_v1(Vec::new(), 0, 3).is_err());
}

/// The sums over the entries that are not zero give the bits of the loops
/// over whole rows that they replaced, written out here.
#[test]
fn sums_over_nonzero_entries_give_the_bits_of_whole_row_sums() {
    const WIDE: usize = 23;
    // The last listed card is the largest one the vocabulary admits.
    let cards = CARD_VOCAB_SIZE_V1 - 1;
    // Values whose sum depends on the order of its terms.
    let value = |seed: usize| {
        let mixed = (seed as u32).wrapping_mul(2_654_435_761).rotate_left(9) | 256;
        ((mixed >> 8) as f32 / 16_777_216.0) * [1.0, -300.0, 0.004, 7.0][(mixed % 4) as usize]
    };
    let mut rows = vec![0.0f32; cards * WIDE];
    for (card, row) in rows.chunks_exact_mut(WIDE).enumerate() {
        for (column, x) in row.iter_mut().enumerate() {
            let seed = card * WIDE + column + 1;
            *x = match card {
                0 => [value(seed), -0.0, 0.0][column % 3],
                1 => 0.0,
                2 => value(seed),
                3 => -0.0,
                _ if card == cards - 1 => [value(seed), -0.0][column % 2],
                _ if card % 5 == 0 && column % 4 == card % 4 => value(seed),
                _ => 0.0,
            };
        }
    }
    assert!(rows[2 * WIDE..3 * WIDE].iter().all(|&x| x != 0.0));
    let mut pathway = RulesPathwayV1::new_v1(rows.clone(), cards, WIDE).unwrap();
    let mut weight: Vec<f32> = (0..CARD_EMBEDDING_DIM_V1 * WIDE)
        .map(|i| value(i + 77_777))
        .collect();
    weight[5] = -0.0;
    weight[WIDE..2 * WIDE].fill(0.0);
    pathway.set_weight_v1(weight.clone());

    fn whole_row_sum<'a>(terms: impl Iterator<Item = (&'a f32, &'a f32)>) -> f32 {
        let mut sum = 0.0f32;
        for (&wf, &xf) in terms {
            if xf != 0.0 {
                sum += wf * xf;
            }
        }
        sum
    }
    let mut order_matters = false;
    for token in 0..=cards + 1 {
        let mut expected = [0.0f32; CARD_EMBEDDING_DIM_V1];
        if (1..=cards).contains(&token) {
            let x = &rows[(token - 1) * WIDE..token * WIDE];
            for (k, out) in expected.iter_mut().enumerate() {
                let w = &weight[k * WIDE..(k + 1) * WIDE];
                *out = whole_row_sum(w.iter().zip(x));
                let backwards = whole_row_sum(w.iter().zip(x).rev());
                order_matters |= out.to_bits() != backwards.to_bits();
            }
        }
        assert_eq!(
            pathway.delta_v1(token).map(f32::to_bits),
            expected.map(f32::to_bits),
            "token {token}"
        );
    }
    assert!(order_matters, "the values must tell the orders apart");

    let table_gradient: Vec<f32> = (0..CARD_VOCAB_SIZE_V1 * CARD_EMBEDDING_DIM_V1)
        .map(|i| if i % 4 == 0 { 0.0 } else { value(i + 99_991) })
        .collect();
    let mut expected = vec![0.0f32; weight.len()];
    for token in 1..=cards {
        let g = &table_gradient[token * CARD_EMBEDDING_DIM_V1..(token + 1) * CARD_EMBEDDING_DIM_V1];
        let x = &rows[(token - 1) * WIDE..token * WIDE];
        for (k, &gk) in g.iter().enumerate() {
            if gk == 0.0 {
                continue;
            }
            let out = &mut expected[k * WIDE..(k + 1) * WIDE];
            for (o, &xf) in out.iter_mut().zip(x) {
                if xf != 0.0 {
                    *o += gk * xf;
                }
            }
        }
    }
    assert_eq!(
        bits_of(&pathway.weight_gradient_v1(&table_gradient).unwrap()),
        bits_of(&expected)
    );
}
