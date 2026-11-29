//! Arm E (`card_semantics_e1`, M2 T8b) on the FlatV9 net: the projection P
//! beside the net's 37 tensors (38 in all). A first update with P at zero
//! changes exactly what the flag-off update changes plus the fold of the
//! moved P into the card table, and P takes one Adam step; a second update
//! keeps folding; the learner admission takes net-8 and FlatV9 and refuses
//! the V8 inclusion net.

use super::*;
use crate::expanded_deck_training_v1::card_semantics_e1::{
    admitted_learner_v1, FLAT_V9_TENSORS_V1, ORDINARY_TENSORS_V1,
};
use crate::native_policy_train_step_v1::card_projection_e1::CardSemanticsV1;

fn step(
    state: &mut NativePolicyValueTrainStateV1,
    semantics: Option<&mut CardSemanticsV1>,
) -> NativePolicyTrainStepResultV1 {
    let decisions = v9_decisions_v1();
    let recorded = v9_recorded_v1(state.model_v1(), &decisions);
    let steps = v9_substeps_v1(&decisions, &recorded);
    let groups = gradient_groups_v1(&steps);
    state
        .train_step_gae_card_projection_e1(
            FreshLineageGenerationV1::V4,
            &groups,
            &GRADIENT_TARGETS_V1,
            &GRADIENT_ADVANTAGES_V1,
            VC,
            LR,
            None,
            1,
            &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
            semantics,
        )
        .unwrap()
}

/// `off` with the fold of `semantics`' P added to the card table.
fn folded_v1(
    off: &NativePolicyValueTrainSnapshotV1,
    semantics: &CardSemanticsV1,
) -> (NativePolicyValueTrainSnapshotV1, bool) {
    let mut expected = off.clone();
    let mut changed = false;
    for token in 1..=semantics.pathway.cards_v1() {
        for (column, delta) in semantics.pathway.delta_v1(token).into_iter().enumerate() {
            if delta != 0.0 {
                expected.parameters[CARD_EMBEDDING].values
                    [token * CARD_EMBEDDING_DIM_V1 + column] += delta;
                changed = true;
            }
        }
    }
    (expected, changed)
}

#[test]
fn v9_first_projection_step_changes_only_the_folded_card_table() {
    let model = v9_model_v1(0x09E1_0001);
    assert_eq!(model.parameter_snapshot_v1().len(), FLAT_V9_TENSORS_V1);
    let mut off = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
    let mut on = off.clone();
    let mut semantics = CardSemanticsV1::fixture_v1();
    let reference = step(&mut off, None);
    let result = step(&mut on, Some(&mut semantics));
    assert_eq!(result, reference);
    let section = semantics.section_v1();
    assert_eq!(section.p_step, 1);
    assert!(section.weight.iter().any(|&b| f32::from_bits(b) != 0.0));
    let (expected, changed) = folded_v1(&off.snapshot_v1().unwrap(), &semantics);
    assert!(changed, "the FlatV9 decisions read cards the table covers");
    let actual = on.snapshot_v1().unwrap();
    assert_eq!(actual.parameters.len(), FLAT_V9_TENSORS_V1);
    assert_eq!(actual, expected);
    assert_eq!(
        on.state_sha256_v1().unwrap(),
        expected.state_sha256_v1().unwrap()
    );
}

#[test]
fn v9_second_projection_step_folds_the_difference_and_ages_p() {
    let mut state = NativePolicyValueTrainStateV1::new_v1(v9_model_v1(0x09E1_0002)).unwrap();
    let mut semantics = CardSemanticsV1::fixture_v1();
    step(&mut state, Some(&mut semantics));
    let first = semantics.clone();
    // The table already holds the first fold, so the second step reads the
    // same forward as a flag-off step from this state: the flag-on state is
    // that step plus the fold of P's change, `delta_new - delta_old`, at
    // every covered row (never `delta_new` again in full).
    let mut off = state.clone();
    let reference = step(&mut off, None);
    let result = step(&mut state, Some(&mut semantics));
    assert_eq!(result, reference);
    assert_eq!(semantics.section_v1().p_step, 2);
    assert_ne!(semantics.section_v1().weight, first.section_v1().weight);
    let mut expected = off.snapshot_v1().unwrap();
    let mut changed = false;
    for token in 1..=semantics.pathway.cards_v1() {
        let old = first.pathway.delta_v1(token);
        let new = semantics.pathway.delta_v1(token);
        for column in 0..CARD_EMBEDDING_DIM_V1 {
            let difference = new[column] - old[column];
            if difference != 0.0 {
                expected.parameters[CARD_EMBEDDING].values
                    [token * CARD_EMBEDDING_DIM_V1 + column] += difference;
                changed = true;
            }
        }
    }
    assert!(changed);
    let actual = state.snapshot_v1().unwrap();
    assert_eq!(actual.parameters.len(), FLAT_V9_TENSORS_V1);
    assert_eq!(actual, expected);
}

#[test]
fn arm_e_admits_net8_and_flat_v9_and_refuses_the_v8_inclusion_net() {
    let net8 = narrow_model_v1();
    assert_eq!(net8.parameter_snapshot_v1().len(), ORDINARY_TENSORS_V1);
    assert!(admitted_learner_v1(&net8));
    assert!(admitted_learner_v1(&v9_model_v1(0x09E1_0003)));
    let v8 = NativePolicyValueNetV1::v8_inclusion_template_v1().unwrap();
    assert_eq!(v8.parameter_snapshot_v1().len(), FLAT_V9_TENSORS_V1);
    assert!(!admitted_learner_v1(&v8));
}
