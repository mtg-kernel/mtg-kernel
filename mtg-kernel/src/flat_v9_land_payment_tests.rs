//! What can pay for "Sacrifice a land" since the correction for #1738: every
//! permanent that is a land now, whatever its card says. The network must get an
//! input at the cost question and after it, for both players, live and after the
//! game was saved and loaded.
//!
//! The starting zones and the mana are synthetic. Every play, choice and
//! priority pass uses the Cube engine-windows session.

use super::*;

/// A row that plays `card` as a land.
fn plays_land(card: ObjectId) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| matches!(row, ActionSemanticV1::PlayLand { source, .. } if source.arena_id == card.0)
}

/// A row that pays with `card`.
fn pays_with(card: ObjectId) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| {
        matches!(row, ActionSemanticV1::ChooseCostTarget { candidate, .. }
            if candidate.arena_id == card.0)
    }
}

/// Witch-Blessed Meadow, the land side of Witch Enchanter, is played and stands
/// beside a Forest. Zuran Orb and Crop Rotation offer both lands, and the
/// Meadow pays.
#[test]
fn issue1738_the_network_reads_a_land_side_among_the_payments() {
    for (actor, name) in SEATS
        .into_iter()
        .flat_map(|actor| ["Zuran Orb", "Crop Rotation"].map(|name| (actor, name)))
    {
        let opponent = actor.opponent();
        let mut state = ready_v1(actor);
        let spell = name == "Crop Rotation";
        let zone = if spell { Zone::Hand } else { Zone::Battlefield };
        let source = put(&mut state, actor, name, zone);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        let meadow = put(&mut state, actor, "Witch Enchanter", Zone::Hand);
        if spell {
            add_mana_v1(&mut state, actor, &[(ManaColor::G, 1)]);
        }
        hold_a_response_v1(&mut state, opponent);
        let mut run = RunV1::new(label_v1(name, actor), actor, state);

        run.take("play the land side", plays_land(meadow));
        assert!(options_of_v1(&run.menu(), meadow, 2), "{}", run.text());
        // Pay 3 life, so that it enters untapped.
        run.answer(1);
        if spell {
            run.take("cast it", cast_v1(source));
        } else {
            run.take("activate it", activate_v1(source, Some(0)));
        }
        let menu = run.menu();
        assert_eq!(menu.len(), 2, "{menu:#?}");
        assert!(menu.iter().any(pays_with(forest)), "{menu:#?}");
        assert_reads_v1(&run, actor);

        run.take("sacrifice the land side", pays_with(meadow));
        assert_eq!(run.state().objects.get(meadow).zone, Zone::Graveyard);
        pass_to_v1(&mut run, actor);
        assert_reads_v1(&run, actor);
        pass_to_v1(&mut run, opponent);
        assert_reads_v1(&run, opponent);
        run.settle(|_, _| None);
        assert_eq!(run.state().objects.get(forest).zone, Zone::Battlefield);
    }
}
