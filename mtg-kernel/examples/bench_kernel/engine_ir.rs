//! Fixed-work Burn mirror. The audit pass is separate from both cost passes.
use super::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[cfg(feature = "engine-ir-counters")]
#[global_allocator]
static METER: mtg_kernel::engine_ir_counters::AllocationMeter =
    mtg_kernel::engine_ir_counters::AllocationMeter;

// Only decisions supported by this raw Burn fixture; fail if the deck changes.
fn singleton(d: &Decision) -> bool {
    use Decision::*;
    match d {
        CastSpellOrPass {
            castable_spells,
            mana_abilities,
            land_drops,
            activatable_abilities,
            plot_actions,
            ..
        } => {
            castable_spells.is_empty()
                && mana_abilities.is_empty()
                && land_drops.is_empty()
                && activatable_abilities.is_empty()
                && plot_actions.is_empty()
        }
        DeclareAttackers { eligible, .. } => eligible.is_empty(),
        DeclareBlockers { legal_blockers, .. } => legal_blockers.iter().all(|(_, b)| b.is_empty()),
        ChooseTargets {
            legal_targets,
            can_finish,
            ..
        }
        | ChooseEffectTargets {
            legal_targets,
            can_finish,
            ..
        } => legal_targets.len() + usize::from(*can_finish) == 1,
        ChooseCostTargets { candidates, .. } | ChooseLegendPermanent { candidates, .. } => {
            candidates.len() == 1
        }
        ChooseCastMode { options, .. } => options.len() == 1,
        ChooseEffectOption { option_count, .. } => *option_count == 1,
        ChooseSpellMode { legal_modes, .. } | ChooseTriggerMode { legal_modes, .. } => {
            legal_modes.len() == 1
        }
        Discard { choices, count, .. } => *count == 0 || *count as usize == choices.len(),
        OrderTriggers { pending, .. } => pending.len() < 2,
        ChooseOptionalCost {
            discard_payable,
            sacrifice_payable,
            return_permanent_payable,
            ..
        } => !(*discard_payable || *sacrifice_payable || *return_permanent_payable),
        ChooseMadnessCast { .. } | ChooseEffectBoolean { .. } | ChooseKicker { .. } => false,
        _ => panic!("unclassified Burn decision {d:?}"),
    }
}

fn raw(games: u32, audit: bool) -> Value {
    let mut decisions = 0u64;
    let mut forced = 0u64;
    let mut hashes = Vec::new();
    for i in 0..games {
        let seed = 2_026_091_601 + u64::from(i);
        let mut state = build_mirror_state(seed);
        let mut rng = SplitMix64::seed(seed ^ 0x5EED_1234_ABCD_0001);
        let mut trace = Sha256::new();
        let mut steps = 0;
        loop {
            let d = engine::advance_until_decision(&mut state);
            if let Decision::GameOver { winner } = d {
                if audit {
                    let bytes = serde_json::to_vec(&state).unwrap();
                    hashes.push(json!({"seed":seed,"winner":winner,"steps":steps,
                        "rng":rng,"canonical":format!("{:016x}",state.diagnostic_state_hash()),"state_sha256":format!("{:x}",Sha256::digest(bytes)),
                        "trajectory_sha256":format!("{:x}",trace.finalize())}));
                }
                break;
            }
            assert!(steps < DECISION_SAFETY_CAP);
            forced += u64::from(singleton(&d));
            let action = random_action_for_decision(&d, &state, &mut rng);
            if audit {
                // Include ordered options as posed, selected action and both RNG streams
                // (engine randomness is in the state). Frame every record explicitly.
                serde_json::to_writer(
                    &mut trace,
                    &(format!("{d:?}"), &action, &rng, state.state_hash()),
                )
                .unwrap();
                trace.update(b"\n");
            }
            engine::step(&mut state, action).unwrap();
            steps += 1;
        }
        decisions += steps;
    }
    json!({"games":games,"posed":decisions,"forced":forced,"audit":hashes})
}

pub(super) fn run(args: &[String]) {
    // The legacy allocator instruments the entire process, including a nominally clean run.
    if cfg!(all(
        feature = "count_allocs",
        not(feature = "engine-ir-counters")
    )) {
        panic!("--engine-ir requires engine-ir-counters when count_allocs is enabled");
    }
    #[cfg(feature = "engine-ir-counters")]
    mtg_kernel::engine_ir_counters::enable();
    assert!(
        matches!(args.len(), 2 | 3),
        "--engine-ir raw|collector GAMES [audit]"
    );
    let audit = args.get(2).is_some_and(|s| {
        assert_eq!(s, "audit");
        true
    });
    let games = args[1].parse().unwrap();
    assert!(games > 0);
    #[cfg(feature = "engine-ir-counters")]
    let before = mtg_kernel::engine_ir_counters::allocations();
    let start = Instant::now();
    let result = match args[0].as_str() {
        "raw" => raw(games, audit),
        "collector" => {
            mtg_kernel::expanded_deck_training_v1::engine_ir_fixture::collect(games, audit)
        }
        _ => panic!("expected raw or collector"),
    };
    let ns = start.elapsed().as_nanos();
    #[cfg(feature = "engine-ir-counters")]
    let metrics = {
        let after = mtg_kernel::engine_ir_counters::allocations();
        let alloc: [u64; 4] = std::array::from_fn(|i| after[i] - before[i]);
        json!({"allocation":alloc,"attribution":mtg_kernel::engine_ir_counters::report()})
    };
    #[cfg(not(feature = "engine-ir-counters"))]
    let metrics = Value::Null;
    println!(
        "{}",
        json!({"result":result,"wall_ns":ns,"metrics":metrics})
    );
}

#[cfg(all(test, feature = "count_allocs", not(feature = "engine-ir-counters")))]
#[test]
#[should_panic(expected = "--engine-ir requires engine-ir-counters")]
fn legacy_allocator_cannot_emit_clean_receipts() {
    // Reject the build before parsing arguments or running a workload.
    run(&[]);
}
