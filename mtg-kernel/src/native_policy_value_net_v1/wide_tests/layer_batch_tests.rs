use super::*;
use crate::native_policy_value_net_v1::wide_layer_batch::{Backend, WideLayerScorer};
use crate::training_math_v1::TrainingMathV1;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn bits(output: NativePolicyValueOutputV1) -> Vec<u32> {
    output
        .logits
        .into_iter()
        .chain([output.value])
        .map(f32::to_bits)
        .collect()
}

// Exercise both the empty-edge/ref case and the connected case. The third
// input keeps the latter's graph but adds unseen action rows with no refs.
fn fixed_group(math: TrainingMathV1, backend: Backend) {
    let model = Arc::new(
        NativePolicyValueNetWideV1::runner_fixed_wide_v1(
            NativePolicyValueModelConfigV1::contract_wide_v1(),
        )
        .unwrap(),
    );
    let model_hash = model.parameter_manifest_sha256_wide_v1();
    let mut inputs = fixture().cases;
    let mut held_out = fixture().cases.pop().unwrap();
    let extra = held_out.action_features.clone();
    held_out.action_features.extend_from_slice(&extra);
    inputs.push(held_out);
    let config = model.feature_transfer_config_v4_wide_v1();
    let views: Vec<_> = inputs
        .iter()
        .map(|case| relabeled_v1(view(case), config))
        .collect();
    let reference = |view: NativeEncodedDecisionViewV1<'_>| {
        let activation = math.forward_activation_v1();
        bits(
            model
                .forward_wide_rows_with_v1(
                    view,
                    view.validate(config).unwrap(),
                    activation,
                    |stage, input, rows| {
                        Ok(apply_two_layer_tanh_rows_wide_v1(
                            stage.encoder(&model),
                            &input,
                            rows,
                            activation,
                        ))
                    },
                )
                .unwrap(),
        )
    };
    let actor_group = |score: &(dyn Fn(NativeEncodedDecisionViewV1<'_>) -> Vec<u32> + Sync)| {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|slot| {
                    let views = &views;
                    scope.spawn(move || {
                        (0..6)
                            .map(|step| score(views[(slot + step) % views.len()]))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        })
    };
    let measure = |score: &(dyn Fn(NativeEncodedDecisionViewV1<'_>) -> Vec<u32> + Sync)| {
        let cpu = crate::regret_census_v1::stage4a::process_cpu::seconds;
        let cpu_start = cpu().ok();
        let start = Instant::now();
        let output = actor_group(score);
        let wall = start.elapsed().as_secs_f64();
        let used = cpu_start.zip(cpu().ok()).map(|(a, b)| b - a);
        (
            output,
            serde_json::json!({"wall_s":wall, "process_cpu_s":used}),
        )
    };
    let (baseline, direct) = measure(&reference);
    let service =
        WideLayerScorer::start(model.clone(), math, backend, Duration::from_micros(200)).unwrap();
    assert!(service.score(view(&inputs[0])).is_err());
    let (candidate, queued) = measure(&|v| bits(service.score(v).unwrap()));
    assert_eq!(candidate, baseline);
    // A fresh request after the group drains must reproduce the same reply.
    assert_eq!(bits(service.score(views[2]).unwrap()), baseline[0][2]);
    let sha = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&baseline).unwrap())
    );
    eprintln!(
        "{}",
        serde_json::json!({"math":math, "model":model_hash, "fixed_group_sha256":sha,
        "actors":4, "decisions_per_actor":6, "direct":direct, "queued":queued,
        "counters_including_retry":service.counters()})
    );
}

#[test]
fn portable_wide_layer_cpu_group() {
    fixed_group(TrainingMathV1::PortableV1, Backend::Cpu);
}

#[test]
fn platform_wide_layer_cpu_group() {
    fixed_group(TrainingMathV1::PlatformLibm, Backend::Cpu);
}

#[cfg(feature = "gpu-exact-v1")]
#[test]
#[ignore = "requires the physical device admission and ordinal"]
fn wide_layer_admitted_device() {
    let ordinal = std::env::var("MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
        .unwrap()
        .parse()
        .unwrap();
    for math in [TrainingMathV1::PortableV1, TrainingMathV1::PlatformLibm] {
        fixed_group(math, Backend::Cuda(ordinal));
    }
}
