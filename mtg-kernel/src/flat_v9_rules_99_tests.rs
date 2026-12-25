//! Repairs of rules 99 that let a Cube game offer something it did not before.
//! FlatV9 reads each of these menus for either player, live and after a load.
//!
//! The starting zones and mana are synthetic. The cards are played in the Cube
//! engine-windows session.

use super::*;

/// `run`'s game saved and loaded at its live decision.
fn loaded(run: &RunV1) -> RunV1 {
    let bytes = serde_json::to_vec(run.state()).unwrap();
    let saved: GameState = serde_json::from_slice(&bytes).unwrap();
    let substeps = &run.visits.last().expect("a visited decision").substeps;
    let mut loaded = RunV1::with_session_kind(
        format!("{}-loaded", run.label),
        run.actor,
        rebuilt_at_v1(&run.session, saved, &[], substeps).unwrap(),
        run.session_kind,
    );
    loaded.answers = run.answers.clone();
    loaded
}

/// Asserts that FlatV9 encodes the live menu, with row `row` naming `card`, and
/// that it reads the same after a load. Returns the loaded game.
fn read_live_and_loaded(run: &mut RunV1, card: ObjectId, row: usize) -> RunV1 {
    assert_eq!(run.visit(), OutcomeV1::Encodes, "{}", run.text());
    let mut saved = loaded(run);
    assert_eq!(saved.visit(), OutcomeV1::Encodes, "{}", saved.text());
    assert_eq!(run.menu(), saved.menu());

    let inputs = [&*run, &saved].map(|run| {
        let (tensor, pairs) = encode_v1(&run.session).unwrap();
        let shown = i64::from(run.state().objects.get(card).card_def) + 1;
        let row = i64::try_from(row).unwrap();
        let named = (0..tensor.action_ref_card_ids.len()).any(|reference| {
            let node = usize::try_from(tensor.action_ref_node_indices[reference]).unwrap();
            tensor.action_ref_action_indices[reference] == row
                && tensor.action_ref_card_ids[reference] == shown
                && tensor.object_card_ids[node] == shown
        });
        assert!(named, "row {row} doesn't name {card:?}\n{}", run.text());
        tensor_digest_v1(&tensor, &pairs)
    });
    assert_eq!(inputs[0], inputs[1], "{}", run.text());
    saved
}

/// The index of the live menu's row that `pick` accepts.
fn row_of(run: &RunV1, what: &str, pick: impl Fn(&ActionSemanticV1) -> bool) -> usize {
    let menu = run.menu();
    menu.iter()
        .position(pick)
        .unwrap_or_else(|| panic!("no {what} in {menu:#?}\n{}", run.text()))
}

fn shows(run: &RunV1, object: ObjectId, name: &str) {
    let state = run.state();
    assert_eq!(state.objects.get(object).zone, Zone::Battlefield);
    let shown = engine::effective_name(state, object);
    assert_eq!(shown, name, "{}", run.text());
}

/// An Eldrazi Scion can be sacrificed for {C}, also when it is tapped. Before
/// #1651 it made no mana, and no menu offered it.
#[test]
fn issue1651_flat_v9_reads_a_scions_mana_live_and_loaded() {
    for actor in SEATS {
        let mut state = cube_ready_v1(actor);
        let scion = put(&mut state, actor, "Eldrazi Scion Token", Zone::Battlefield);
        let token = state.objects.get_mut(scion);
        let definition = &crate::card_def::CARD_DEFS[usize::from(token.card_def)];
        token.name = definition.object_name.into();
        token.v4.is_token = true;
        token.tapped = true;
        let ring = put(&mut state, actor, "Sol Ring", Zone::Hand);
        let mut run = RunV1::cube(label_v1("scion-mana", actor), actor, state);
        let mana = |row: &ActionSemanticV1| {
            matches!(row, ActionSemanticV1::ActivateManaAbility { source, .. }
                if source.arena_id == scion.0)
        };
        let row = row_of(&run, "Scion's mana", mana);
        let mut saved = read_live_and_loaded(&mut run, scion, row);
        for run in [&mut run, &mut saved] {
            assert!(!run.menu().iter().any(cast_v1(ring)), "{}", run.text());
            run.answer(row);
            let battlefield = &run.state().players[actor.index()].battlefield;
            assert!(!battlefield.contains(&scion), "{}", run.text());
            // Its mana pays for the Ring.
            run.take("cast Sol Ring", cast_v1(ring));
            run.settle(|_, _| None);
            assert_eq!(run.state().objects.get(ring).zone, Zone::Battlefield);
        }
    }
}

/// The Wondrous Wasp takes the abilities of a Walking Ballista, phases out and
/// comes back. That ended its effect, so the Ballista's ability is offered.
#[test]
fn issue1502_flat_v9_reads_the_ability_after_the_wasp_returns_live_and_loaded() {
    use crate::eternal_e5a_v1::phasing;
    for actor in SEATS {
        let opponent = actor.opponent();
        let mut state = cube_ready_v1(actor);
        let ballista = put(&mut state, actor, "Walking Ballista", Zone::Battlefield);
        state.objects.get_mut(ballista).counters.plus1_plus1 = 2;
        let wasp = put(&mut state, opponent, "The Wondrous Wasp", Zone::Hand);
        let mana = [(ManaColor::U, 1), (ManaColor::C, 1)];
        add_mana_v1(&mut state, opponent, &mana);
        let mut run = RunV1::cube(label_v1("wasp-stings", actor), actor, state);
        run.pass_until("the Wasp's cast", |menu| menu.iter().any(cast_v1(wasp)));
        run.take("cast The Wondrous Wasp", cast_v1(wasp));
        run.settle(|_, menu| menu.iter().position(object_target_v1(ballista)));
        shows(&run, wasp, "The Wondrous Wasp");
        let ability = activate_v1(ballista, None);
        assert!(!run.menu().iter().any(&ability), "{}", run.text());

        let mut state = run.state().clone();
        phasing::phase_out(&mut state, wasp);
        phasing::phase_in(&mut state, opponent);
        let mut run = RunV1::cube(label_v1("wasp-returned", actor), actor, state);
        shows(&run, wasp, "The Wondrous Wasp");
        let row = row_of(&run, "Ballista ability", &ability);
        let mut saved = read_live_and_loaded(&mut run, ballista, row);
        for run in [&mut run, &mut saved] {
            let before = run.state().players[opponent.index()].life;
            run.answer(row);
            run.take("target the opponent", player_target_v1(opponent));
            run.settle(|_, _| None);
            let after = run.state().players[opponent.index()].life;
            assert_eq!(after, before - 1, "{}", run.text());
        }
    }
}
