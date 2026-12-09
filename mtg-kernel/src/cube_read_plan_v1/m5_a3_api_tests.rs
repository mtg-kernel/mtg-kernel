//! M5 PR4 round A3 tests of an interface new in this round (so they have no
//! run at 1d76a310d): each plan reads its own unit's accepted prep output, by
//! digest and by content (item 4).

use super::m5_tests::{aa_plan, pin_hex, pool};
use super::*;

/// A real prep result of `unit` with one candidate build by chair 0, and its
/// digest.
fn prep_output(unit: u64) -> (String, PrepResult) {
    let seeds = PodSeeds::for_read(
        seed(&[SeedPart::Str("a3-prep"), SeedPart::Int(unit)]).unwrap(),
        seed(&[SeedPart::Str("a3-pod"), SeedPart::Int(unit)]).unwrap(),
        None,
        "test",
        "test",
    );
    let request = PrepRequest {
        schema: READ_PLAN_SCHEMA.to_owned(),
        kind: "prep_request".to_owned(),
        family: PrepFamily::Dose,
        namespace: "test".to_owned(),
        run: "v1".to_owned(),
        unit,
        seeds,
        pins: PodPins {
            binary: Some(pin_hex(1)),
            cube_list: Some(pin_hex(2)),
            fence_record: Some(pin_hex(3)),
            card_index: Some(pin_hex(4)),
            cube_table: Some(pin_hex(5)),
        },
        chairs: (0..8)
            .map(|chair| PlanChair {
                chair,
                role: ChairRole::Fixture,
                picker: SeatRef::uniform(),
            })
            .collect(),
        builds: vec![PrepBuildSpec {
            chair: 0,
            build: 0,
            builder: BuilderRef::uniform(),
            row: DeckRow::Candidate,
        }],
    };
    let request_sha = sha256_hex(to_canonical_pretty_json(&request).unwrap().as_bytes());
    let result = run_prep_request(&pool(), &request, &request_sha, &UniformSeatFactory).unwrap();
    let sha = sha256_hex(to_canonical_pretty_json(&result).unwrap().as_bytes());
    (sha, result)
}

/// A plan of `unit` built from `output`: its digest, draft seed, pools and
/// chair 0's candidate deck.
fn plan_from(unit: u64, (sha, result): &(String, PrepResult)) -> ReadPlanV1 {
    let mut plan = aa_plan(unit, 0);
    plan.prep_sha256 = Some(sha.clone());
    plan.seeds.draft_seed = Some(result.draft.draft_seed);
    plan.pools = Some(result.draft.pools.clone());
    plan.decks = vec![PlanDeck {
        deck: 0,
        source: DeckSource::Build,
        chair: Some(0),
        build: Some(0),
        builder: BuilderRef::uniform(),
        cards: Some(result.builds[0].cards.clone()),
        dealt: None,
        row: DeckRow::Candidate,
    }];
    plan
}

#[test]
fn a3_a_plan_reads_its_own_units_prep_output() {
    // Item 4 (review item 5): digest membership in the set is never enough.
    let outputs: AcceptedPrepOutputs = (0..2).map(|unit| (unit, prep_output(unit))).collect();
    check_plan_against_its_prep_unit(&plan_from(0, &outputs[&0]), &outputs).unwrap();
    check_plan_against_its_prep_unit(&plan_from(1, &outputs[&1]), &outputs).unwrap();
    // Unit 0's plan naming unit 1's output (a swapped reference), whole.
    let swapped = ReadPlanV1 {
        unit: 0,
        ..plan_from(1, &outputs[&1])
    };
    assert!(check_plan_against_its_prep_unit(&swapped, &outputs).is_err());
    // Its own digest, but another unit's content.
    let mut pools = plan_from(0, &outputs[&0]);
    pools.pools = outputs[&1].1.draft.pools.clone().into();
    assert!(check_plan_against_its_prep_unit(&pools, &outputs).is_err());
    let mut cards = plan_from(0, &outputs[&0]);
    cards.decks[0].cards = Some(outputs[&1].1.builds[0].cards.clone());
    assert!(check_plan_against_its_prep_unit(&cards, &outputs).is_err());
    let mut draft = plan_from(0, &outputs[&0]);
    draft.seeds.draft_seed = Some(outputs[&1].1.draft.draft_seed);
    assert!(check_plan_against_its_prep_unit(&draft, &outputs).is_err());
    // A unit without an accepted output.
    assert!(check_plan_against_its_prep_unit(&plan_from(2, &outputs[&0]), &outputs).is_err());
}
