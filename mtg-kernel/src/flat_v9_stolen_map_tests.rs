//! The explore question of a Map that its user had taken from the opponent. A
//! Vintage Cube game reaches it only since the correction for #1771. The network
//! must get an input there, for both players, live and after the game was saved
//! and loaded.
//!
//! The starting zones and the mana are synthetic. Every play, choice and
//! priority pass uses the Cube engine-windows session.

use super::*;

/// Get Lost gives the controller of the destroyed creature two Maps. `actor`
/// takes one from the opponent with Dack Fayden, or uses one of their own, and
/// their creature explores: they see a nonland card and choose where it goes.
#[test]
fn issue1771_the_network_reads_the_question_of_a_stolen_map() {
    for (actor, stolen) in SEATS
        .into_iter()
        .flat_map(|actor| [true, false].map(|stolen| (actor, stolen)))
    {
        let opponent = actor.opponent();
        let owner = if stolen { opponent } else { actor };
        let mut state = ready_state_for(actor);
        let top = put(&mut state, actor, "Ancestral Recall", Zone::Library);
        for seat in SEATS {
            for _ in 0..8 {
                put(&mut state, seat, "Forest", Zone::Library);
            }
        }
        crate::flat_v9_history_v1::enable_v1(&mut state);
        let explorer = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        put(&mut state, actor, "Birds of Paradise", Zone::Battlefield);
        let victim = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
        let get_lost = put(&mut state, actor, "Get Lost", Zone::Hand);
        // One for Get Lost and one for the Map.
        let mana = [(ManaColor::W, 1), (ManaColor::C, 2)];
        add_mana_v1(&mut state, actor, &mana);
        hold_a_response_v1(&mut state, opponent);
        let dack = put(&mut state, actor, "Dack Fayden", Zone::Hand);
        let entry = ProposedEvent::zone_change(dack, Zone::Battlefield);
        propose_and_commit(&mut state, entry);
        state.engine.event_log.clear();
        let name = if stolen { "stolen-map" } else { "own-map" };
        let mut run = RunV1::new(label_v1(name, actor), actor, state);

        run.take("cast Get Lost", cast_v1(get_lost));
        run.take("destroy the creature", object_target_v1(victim));
        run.finish_if_offered();
        run.settle(|_, _| None);
        let state = run.state();
        let map = *state.players[owner.index()]
            .battlefield
            .iter()
            .find(|&&object| state.objects.get(object).name == "Map Token")
            .expect("Get Lost makes Maps");
        if stolen {
            run.take("use Dack Fayden's -2", activate_v1(dack, Some(1)));
            run.take("take the Map", object_target_v1(map));
            run.finish_if_offered();
            run.settle(|_, _| None);
        }
        assert_eq!(run.state().objects.get(map).controller, actor);

        run.take("use the Map", activate_v1(map, None));
        run.take("choose the creature", object_target_v1(explorer));
        run.finish_if_offered();
        assert_ne!(run.state().objects.get(map).zone, Zone::Battlefield);
        pass_to_v1(&mut run, opponent);
        assert_reads_v1(&run, opponent);
        run.pass_until("the explore question", |menu| options_of_v1(menu, map, 2));
        assert_reads_v1(&run, actor);
        // Put the card into the graveyard.
        run.answer(1);
        run.settle(|_, _| None);
        let state = run.state();
        assert_eq!(state.objects.get(top).zone, Zone::Graveyard);
        assert_eq!(state.objects.get(explorer).counters.plus1_plus1, 1);
        assert_eq!(state.players[opponent.index()].library.len(), 8);
    }
}
