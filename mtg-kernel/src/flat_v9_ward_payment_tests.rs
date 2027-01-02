//! A ward payment after Misdirection or Commandeer changed the spell (#1346).
//! The game goes on there only since that correction, so the network must get an
//! input, for both players, live and after the game was saved and loaded.
//!
//! The starting zones and the mana are synthetic. Every play, choice and
//! priority pass uses the Cube engine-windows session.

use super::*;

/// `actor`'s Lightning Bolt makes the ward of the opponent's `creature`
/// trigger. `actor` turns the Bolt to their own Llanowar Elves with
/// Misdirection, or the opponent does so with Commandeer. `actor` pays, and the
/// Elves die.
fn reads_the_payment(actor: PlayerId, creature: &str, changer: &str) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let warded = put(&mut state, opponent, creature, Zone::Battlefield);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    // Both keep a response, so that no priority is skipped. Floating mana is
    // spent before a land is tapped.
    for seat in SEATS {
        put(&mut state, seat, "Lightning Bolt", Zone::Hand);
        put(&mut state, seat, "Mountain", Zone::Battlefield);
    }
    // Four of it for Kappa Cannoneer's ward.
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1), (ManaColor::C, 4)]);
    let (user, generic) = if changer == "Commandeer" {
        (opponent, 5)
    } else {
        (actor, 3)
    };
    let change = put(&mut state, user, changer, Zone::Hand);
    add_mana_v1(
        &mut state,
        user,
        &[(ManaColor::U, 2), (ManaColor::C, generic)],
    );
    let name = format!("{changer}-{creature}");
    let mut run = RunV1::new(label_v1(&name, actor), actor, state);

    run.take("cast Lightning Bolt", cast_v1(bolt));
    run.take("target the creature", object_target_v1(warded));
    pass_to_v1(&mut run, user);
    run.take("change the spell", cast_v1(change));
    run.take("target the Bolt", object_target_v1(bolt));
    run.finish_if_offered();
    run.pass_until("the new target", |menu| {
        menu.iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseEffectTarget { .. }))
    });
    run.take("turn the Bolt", object_target_v1(elves));
    run.finish_if_offered();
    let waiting: Vec<_> = run.state().stack.iter().map(|row| row.source).collect();
    assert_eq!(waiting, [bolt, warded], "{}", run.text());
    assert_eq!(run.state().stack[0].controller, user, "{}", run.text());

    assert_reads_v1(&run, actor);
    pass_to_v1(&mut run, opponent);
    assert_reads_v1(&run, opponent);
    run.pass_until("the ward payment", |menu| boolean_v1(menu, true).is_some());
    assert_reads_v1(&run, actor);
    run.settle(|_, menu| boolean_v1(menu, true));
    let state = run.state();
    assert_eq!(state.objects.get(elves).zone, Zone::Graveyard);
    assert_eq!(state.objects.get(warded).zone, Zone::Battlefield);
}

/// Sedgemoor Witch asks for life and Kappa Cannoneer for mana.
#[test]
fn issue1346_the_network_reads_the_ward_payment_of_a_changed_spell() {
    for actor in SEATS {
        for creature in ["Sedgemoor Witch", "Kappa Cannoneer"] {
            for changer in ["Misdirection", "Commandeer"] {
                reads_the_payment(actor, creature, changer);
            }
        }
    }
}
