//! Bind the filtered rows before the dealer partitions them by slot.

use super::*;

const WUBRG_NAMES: [&str; 5] = ["Plains", "Island", "Swamp", "Mountain", "Forest"];
const EXTRA_LAND: &str = "Urza's Power Plant";
const EXTRA_SPELL: &str = "Dispel";

#[derive(Clone)]
struct Fixture {
    cube: Value,
    gaps: Value,
    complement: Value,
    expected: Vec<CubeCardV1>,
    basics: [u16; 5],
}

fn fixture() -> Fixture {
    let mut rows: Vec<_> = NAMES
        .iter()
        .map(|name| json!({"name": name, "group": "Izzet"}))
        .collect();
    for (name, land) in [(EXTRA_LAND, true), (EXTRA_SPELL, false)] {
        assert_eq!(build_lookup(name).unwrap().1, land);
        rows.push(json!({"name": name, "group": "Multicolor"}));
    }

    // Hold the expected projection independently of the input rows and filter.
    let id = |name: &str| crate::card_def::card_id_by_name(name).unwrap();
    let expected = NAMES
        .into_iter()
        .enumerate()
        .map(|(i, name)| CubeCardV1 {
            name: name.to_owned(),
            id: id(name),
            colours: 0b01010,
            land: i >= 46,
        })
        .collect();
    Fixture {
        cube: json!({"schema": "cube_list/v1", "cards": rows}),
        gaps: empty_gaps(),
        complement: json!([EXTRA_LAND, EXTRA_SPELL]),
        expected,
        basics: WUBRG_NAMES.map(id),
    }
}

fn bind(input: &Fixture) -> Result<CubePoolV1, String> {
    ensure(input.gaps == empty_gaps(), "gaps")?;
    let mut names = string_list(&input.complement, "complement")?;
    names.sort_unstable();
    ensure(names.windows(2).all(|w| w[0] != w[1]), "duplicate")?;
    let fence: BTreeSet<_> = names.into_iter().collect();
    for card in &input.expected {
        ensure(!fence.contains(&card.name), "overlap")?;
    }
    let pool = cube_pool_v1(&input.cube, &input.gaps, &fence, &build_lookup)?;
    ensure(pool.cards == input.expected, "projection")?;
    ensure(pool.basics == input.basics, "basics")?;
    let mut ids = BTreeSet::from(pool.basics);
    ensure(
        ids.len() == 5 && pool.cards.iter().all(|card| ids.insert(card.id)),
        "basic overlap",
    )?;

    // Both Multicolor rows disappear even when the complement is missing.
    if fence.is_empty() {
        assert_eq!(pool.report["multicolor_group_left_out"], 2);
        assert_eq!(pool.report["removed_by_fence"], 0);
    }
    // Every original name belongs to exactly one side of the partition.
    let mut unmatched = fence;
    unmatched.extend(input.expected.iter().map(|card| card.name.clone()));
    ensure(
        WUBRG_NAMES.iter().all(|&name| !unmatched.contains(name)),
        "basic overlap",
    )?;
    for row in input.cube["cards"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        ensure(unmatched.remove(name), "complement")?;
    }
    ensure(unmatched.is_empty(), "complement")?;
    assert_eq!(pool.report["multicolor_group_left_out"], 0);
    assert_eq!(pool.report["removed_by_fence"], 2);
    Ok(pool)
}

#[test]
fn issue1342_bind_filtered_pool_before_reset() {
    let policy = flat_v9_policy();
    let check = |input: &Fixture, substitute: bool, refusal: Option<&str>| {
        let mut attempts = 0;
        let result = bind(input).and_then(|pool| {
            let mut cases = predeal(&pool);
            if substitute {
                // Keep both lists identical, sorted and legal, with the same label.
                let last = &mut cases[1]["episode"];
                let mut board: Vec<u16> =
                    serde_json::from_value(last["registered"][1]["mainboard"].clone()).unwrap();
                let slot = board
                    .iter()
                    .position(|&id| pool.cards.iter().any(|c| c.id == id && !c.land))
                    .unwrap();
                board[slot] = build_lookup(EXTRA_SPELL).unwrap().0;
                board.sort_unstable();
                for field in ["registered", "selected"] {
                    last[field][1]["mainboard"] = json!(board);
                }
            }
            prepare_counted(&pool, &cases, &policy, &mut attempts)
        });
        assert_eq!(result.err().as_deref(), refusal);
        assert_eq!(attempts, if refusal.is_some() { 0 } else { 2 });
    };

    let good = fixture();
    check(&good, false, None);
    check(&good, true, Some("deal"));
    let mut changed = good.clone();
    changed.complement = json!([]);
    check(&changed, false, Some("complement"));
    changed.complement = json!([EXTRA_LAND, "Absent"]);
    check(&changed, false, Some("complement"));
    changed.complement = json!([EXTRA_LAND, EXTRA_SPELL, "Absent"]);
    check(&changed, false, Some("complement"));
    changed.complement = json!([EXTRA_LAND, EXTRA_SPELL, EXTRA_LAND]);
    check(&changed, false, Some("duplicate"));
    changed.complement = json!([EXTRA_LAND, EXTRA_SPELL, NAMES[0]]);
    check(&changed, false, Some("overlap"));
    changed.complement = json!([EXTRA_LAND, 1]);
    check(
        &changed,
        false,
        Some("complement must be a list of card names"),
    );
    let mut changed = good.clone();
    changed.gaps["partial"] = json!([EXTRA_SPELL]);
    check(&changed, false, Some("gaps"));
    let mut changed = good.clone();
    changed.cube["cards"][50]["name"] = json!("Plains");
    changed.complement = json!(["Plains", EXTRA_SPELL]);
    check(&changed, false, Some("basic overlap"));
    let mut changed = good.clone();
    changed.cube["cards"][46]["name"] = json!("Plains");
    changed.expected[46].name = "Plains".into();
    changed.expected[46].id = changed.basics[0];
    check(&changed, false, Some("basic overlap"));

    // The dealer sees the same UR candidates, slot order and used basics.
    let mut changed = good.clone();
    changed.cube["cards"][46]["group"] = json!("Colorless");
    check(&changed, false, Some("projection"));
    let mut changed = good.clone();
    changed.cube["cards"].as_array_mut().unwrap().swap(45, 46);
    check(&changed, false, Some("projection"));
    let mut changed = good.clone();
    changed.basics.swap(0, 4);
    check(&changed, false, Some("basics"));
    let mut changed = good.clone();
    let (first, rest) = changed.expected.split_first_mut().unwrap();
    std::mem::swap(&mut first.id, &mut rest[0].id);
    check(&changed, false, Some("projection"));
    let mut changed = good.clone();
    let (first, rest) = changed.expected.split_first_mut().unwrap();
    std::mem::swap(&mut first.name, &mut rest[0].name);
    check(&changed, false, Some("projection"));
    let mut changed = good;
    changed.expected[45].land = true;
    changed.expected[46].land = false;
    check(&changed, false, Some("projection"));
}
