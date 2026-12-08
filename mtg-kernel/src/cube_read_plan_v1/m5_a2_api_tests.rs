//! M5 PR4 round A2 tests of interfaces new in this round (so they have no run
//! at 0551219ed): the dose-m5 receipt layout without a platform (advisory) and
//! the one M5 standing rule that launch reporting uses (finding 3).

use super::m5_tests::{aa_plan, pool, supervise, write_set, FixturePilot, JournalWorker, Scratch};
use super::*;

#[test]
fn a_dose_m5_receipt_names_no_platform_and_reads_back() {
    let receipt = PlanExecutionReceipt {
        execution: 0,
        plan_set_sha256: "ab".repeat(32),
        binary: "cd".repeat(32),
        platform: String::new(),
        ended: PlanExecutionEnded::Complete,
        records: vec![ExecutionRecordEntry {
            pod_index: 0,
            sha256: "ef".repeat(32),
            status: PodStatus::Complete,
        }],
    };
    let text = plan_execution_receipt_text(&receipt, true).unwrap();
    assert!(!text.contains("platform"), "{text}");
    assert_eq!(
        parse_and_validate_plan_execution_receipt_json(&text).unwrap(),
        receipt
    );
    assert!(receipt_platform_ok("", "x86_64-windows", true));
    assert!(!receipt_platform_ok(
        "x86_64-windows",
        "x86_64-windows",
        true
    ));
    assert!(receipt_platform_ok(
        "x86_64-windows",
        "x86_64-windows",
        false
    ));
    // A D8 receipt keeps its platform.
    let d8 = PlanExecutionReceipt {
        platform: "x86_64-windows".to_owned(),
        ..receipt
    };
    let text = plan_execution_receipt_text(&d8, false).unwrap();
    assert!(text.contains("platform"), "{text}");
    assert_eq!(
        parse_and_validate_plan_execution_receipt_json(&text).unwrap(),
        d8
    );
}

#[test]
fn the_m5_standing_is_the_reporting_rule() {
    // Finding 3: a complete execution 0 stands; one with a watchdog halt is
    // pending its rerun; an interrupted one is void.
    let scratch = Scratch::new("a2-standing");
    let pool = pool();
    let plans = [aa_plan(0, 0), aa_plan(0, 1)];
    let natural = FixturePilot::natural();
    let expiring = FixturePilot {
        watchdog_episode: Some(plans[0].games[1].episode),
        ..FixturePilot::natural()
    };
    for (name, pilot, die_after, want) in [
        ("stands", &natural, BTreeMap::new(), "read"),
        ("pending", &expiring, BTreeMap::new(), "pending"),
        ("void", &natural, BTreeMap::from([(1, 3)]), "void"),
    ] {
        let set_dir = scratch.0.join(name).join("test/v1/fixed");
        write_set(&set_dir, &plans);
        let worker = JournalWorker {
            pool: &pool,
            pilot,
            die_after,
            drop_sidecar: None,
        };
        supervise(&set_dir, &pool, &worker, None).unwrap();
        let status = m5_read_status(&set_dir).unwrap();
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(value["standing"], want, "{name}: {value}");
        if let M5ReadStatus::Pending {
            execution,
            expired_games,
        } = status
        {
            // Round A3 item 1: the rerun is the next execution.
            assert_eq!((execution, expired_games.len()), (1, 4), "{name}");
        }
    }
}
