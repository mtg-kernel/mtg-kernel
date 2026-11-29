// Fill the live receiver before the consumer starts. No scheduler or timing
// condition can turn a required group into a set of singletons.
use super::*;

fn exercise(backend: Backend) {
    let model = NativePolicyValueNetWideV1::runner_fixed_wide_v1(
        NativePolicyValueModelConfigV1::contract_wide_v1(),
    )
    .unwrap();
    let executor = Executor::open(backend, &model).unwrap();
    let object = WideEncoder::Object;
    let node = WideEncoder::Node;
    for math in [TrainingMathV1::PortableV1, TrainingMathV1::PlatformLibm] {
        for (stages, expected_groups, expected_max) in [
            (vec![object], 1, 1),
            (vec![object; 3], 1, 3),
            (vec![object; 5], 1, 5),
            (vec![object; 7], 1, 7),
            (vec![object; MAX_REQUESTS], 1, MAX_REQUESTS),
            (vec![object, node, object, node, object], 2, 3),
        ] {
            for reverse in [false, true] {
                let mut order: Vec<_> = (0..stages.len()).collect();
                if reverse {
                    order.reverse();
                }
                let (tx, rx) = mpsc::sync_channel(MAX_REQUESTS);
                let mut replies = Vec::new();
                for i in order {
                    let stage = stages[i];
                    let rows = 1 + i % 4;
                    let encoder = stage.encoder(&model);
                    let input: Vec<_> = (0..rows * encoder.first.input_dim)
                        .map(|k| (((i * 19 + k) % 71) as f32 - 35.0) / 128.0)
                        .collect();
                    let expected = apply_two_layer_tanh_rows_wide_v1(
                        encoder,
                        &input,
                        rows,
                        math.forward_activation_v1(),
                    );
                    let (reply, result) = mpsc::sync_channel(1);
                    tx.send(Request {
                        stage,
                        input,
                        rows,
                        reply,
                    })
                    .unwrap();
                    replies.push((result, expected));
                }
                drop(tx);
                let stats = Stats::default();
                serve(&rx, Duration::ZERO, &model, math, &executor, &stats);
                assert_eq!(stats.groups.load(Relaxed), expected_groups);
                assert_eq!(stats.requests.load(Relaxed), stages.len() as u64);
                assert_eq!(stats.max_group.load(Relaxed), expected_max);
                for (result, expected) in replies {
                    let actual = result.recv().unwrap().unwrap();
                    assert!(actual
                        .iter()
                        .map(|x| x.to_bits())
                        .eq(expected.iter().map(|x| x.to_bits())));
                }
            }
        }
    }
}

#[test]
fn wide_layer_fixed_group_compositions() {
    exercise(Backend::Cpu);
}

#[cfg(feature = "gpu-exact-v1")]
#[test]
#[ignore = "requires physical device admission"]
fn wide_layer_device_group_compositions() {
    let ordinal = std::env::var("MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
        .unwrap()
        .parse()
        .unwrap();
    exercise(Backend::Cuda(ordinal));
}
