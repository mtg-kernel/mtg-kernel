//! #1827: "untap up to three lands" offers the land side of a double-faced
//! card, also as the only choice, where a Cube game asked nothing before.
//! FlatV9 reads these menus for either player, live and after a load.
//!
//! The starting zones, mana and tapped Islands are synthetic. The land side
//! is played and Frantic Search is cast in the Cube engine-windows session.

use super::*;

/// `run`'s game saved and loaded at its live decision.
fn loaded(run: &RunV1) -> RunV1 {
    let bytes = serde_json::to_vec(run.state()).unwrap();
    let saved: GameState = serde_json::from_slice(&bytes).unwrap();
    crate::effect::validate_pending_effect_choice(&saved).unwrap();
    RunV1::with_session_kind(
        format!("{}-loaded", run.label),
        run.actor,
        rebuilt_at_v1(&run.session, saved, &[], &[]).unwrap(),
        run.session_kind,
    )
}

/// Asserts that the actor may untap exactly `lands`, given in the order of
/// their ids, or finish, and that FlatV9 encodes the menu with a reference
/// from each land's row to that land. Returns the digest of the input.
fn untap_input(run: &mut RunV1, search: ObjectId, lands: &[ObjectId], picked: u16) -> String {
    let outcome = run.visit();
    assert_eq!(outcome, OutcomeV1::Encodes, "{}", run.text());
    let menu = run.menu();
    let mut rows = Vec::new();
    let mut finishes = 0;
    for (index, row) in menu.iter().enumerate() {
        match row {
            ActionSemanticV1::ChooseEffectTarget {
                actor,
                source,
                target: TargetRefV1::Object { object },
                selected_count,
                min_targets: 0,
                ..
            } => {
                assert_eq!(*actor, PlayerSeatV1::from(run.actor));
                assert_eq!((source.arena_id, *selected_count), (search.0, picked));
                rows.push((ObjectId(object.arena_id), index));
            }
            ActionSemanticV1::FinishEffectSelection { .. } => finishes += 1,
            _ => panic!("not the untap choice: {menu:#?}\n{}", run.text()),
        }
    }
    rows.sort_by_key(|(land, _)| land.0);
    let offered: Vec<_> = rows.iter().map(|(land, _)| *land).collect();
    assert_eq!((offered.as_slice(), finishes), (lands, 1), "{}", run.text());

    let (tensor, pairs) = encode_v1(&run.session).unwrap();
    for (land, index) in rows {
        let card = i64::from(run.state().objects.get(land).card_def) + 1;
        let row = i64::try_from(index).unwrap();
        let named = (0..tensor.action_ref_card_ids.len()).any(|reference| {
            let node = usize::try_from(tensor.action_ref_node_indices[reference]).unwrap();
            tensor.action_ref_action_indices[reference] == row
                && tensor.action_ref_card_ids[reference] == card
                && tensor.object_card_ids[node] == card
        });
        assert!(named, "row {index} doesn't name {land:?}\n{}", run.text());
    }
    tensor_digest_v1(&tensor, &pairs)
}

/// `actor` plays the land side of `name` tapped beside `count` tapped Islands
/// and resolves Frantic Search up to its untap choice.
fn at_untap_choice(
    actor: PlayerId,
    name: &str,
    count: usize,
) -> (RunV1, ObjectId, ObjectId, Vec<ObjectId>) {
    let mut state = cube_ready_v1(actor);
    let search = put(&mut state, actor, "Frantic Search", Zone::Hand);
    let side = put(&mut state, actor, name, Zone::Hand);
    let islands: Vec<_> = (0..count)
        .map(|_| {
            let island = put(&mut state, actor, "Island", Zone::Battlefield);
            state.objects.get_mut(island).tapped = true;
            island
        })
        .collect();
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
    let label = label_v1(&format!("untap-{name}-{count}"), actor);
    let mut run = RunV1::cube(label, actor, state);
    run.take(
        "play the land side",
        |row| matches!(row, ActionSemanticV1::PlayLand { source, .. } if source.arena_id == side.0),
    );
    run.take(
        "let it enter tapped",
        |row| matches!(row, ActionSemanticV1::ChooseEffectOption { source, option_index: 0, .. } if source.arena_id == side.0),
    );
    let live = run.state().objects.get(side);
    assert_eq!((live.v4.face_index, live.tapped), (1, true));
    run.take("cast Frantic Search", cast_v1(search));
    run.pass_until("the untap choice", |menu| {
        menu.iter().any(object_target_v1(side))
    });
    (run, search, side, islands)
}

#[test]
fn issue1827_flat_v9_reads_a_land_side_in_the_untap_choice_live_and_loaded() {
    for actor in SEATS {
        for name in ["Witch Enchanter", "Sink into Stupor"] {
            // Alone, the land side is why the game asks at all.
            for count in [0, 2] {
                let (mut live, search, side, islands) = at_untap_choice(actor, name, count);
                let mut lands = vec![side];
                lands.extend(&islands);
                let mut saved = loaded(&live);
                assert_eq!(live.menu(), saved.menu());
                assert_eq!(
                    untap_input(&mut live, search, &lands, 0),
                    untap_input(&mut saved, search, &lands, 0),
                    "{}",
                    live.text()
                );

                for run in [&mut live, &mut saved] {
                    run.take("untap the land side", object_target_v1(side));
                }
                if count > 0 {
                    // The second pick, also from a save made between the two.
                    let mut between = loaded(&live);
                    let input = untap_input(&mut live, search, &islands, 1);
                    for run in [&mut saved, &mut between] {
                        assert_eq!(live.menu(), run.menu());
                        assert_eq!(input, untap_input(run, search, &islands, 1));
                    }
                }
                for run in [&mut live, &mut saved] {
                    run.settle(|_, menu| menu.iter().position(is_finish_v1));
                    let objects = &run.state().objects;
                    assert!(!objects.get(side).tapped, "{}", run.text());
                    assert!(islands.iter().all(|&island| objects.get(island).tapped));
                    assert_eq!(objects.get(search).zone, Zone::Graveyard);
                }
            }
        }
    }
}
