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

/// `actor`'s Celestial Colonnade becomes a creature until end of turn, and the
/// opponent casts Swift Reconfiguration on it. It is a Vehicle artifact now and
/// no land, although its card says so. Zuran Orb offers the two other lands.
#[test]
fn issue1738_the_network_reads_the_payments_beside_a_land_that_became_a_vehicle() {
    let is_land = |run: &RunV1, permanent: ObjectId| {
        engine::object_has_type(run.state(), permanent, crate::card_def::CardType::Land)
    };
    for actor in SEATS {
        let opponent = actor.opponent();
        let mut state = ready_v1(actor);
        let orb = put(&mut state, actor, "Zuran Orb", Zone::Battlefield);
        let lands =
            ["Forest", "Island"].map(|name| put(&mut state, actor, name, Zone::Battlefield));
        let colonnade = put(&mut state, actor, "Celestial Colonnade", Zone::Battlefield);
        let mana = [(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 3)];
        add_mana_v1(&mut state, actor, &mana);
        let swift = put(&mut state, opponent, "Swift Reconfiguration", Zone::Hand);
        add_mana_v1(&mut state, opponent, &[(ManaColor::W, 1)]);
        hold_a_response_v1(&mut state, opponent);
        let mut run = RunV1::new(label_v1("land-became-vehicle", actor), actor, state);

        run.take("animate the land", activate_v1(colonnade, Some(0)));
        // It can be enchanted only once it is a creature.
        run.pass_until("Swift Reconfiguration on offer", |menu| {
            menu.iter().any(cast_v1(swift))
        });
        assert!(is_land(&run, colonnade), "{}", run.text());
        run.take("cast Swift Reconfiguration", cast_v1(swift));
        run.take("enchant the land", object_target_v1(colonnade));
        run.finish_if_offered();
        run.settle(|_, _| None);
        let attachments = &run.state().objects.get(colonnade).attachments;
        assert!(attachments.contains(&swift), "{}", run.text());
        assert!(!is_land(&run, colonnade), "{}", run.text());
        assert!(lands.iter().all(|&land| is_land(&run, land)));

        run.take("activate Zuran Orb", activate_v1(orb, Some(0)));
        let menu = run.menu();
        assert_eq!(menu.len(), 2, "{menu:#?}");
        for land in lands {
            assert!(menu.iter().any(pays_with(land)), "{menu:#?}");
        }
        assert_reads_v1(&run, actor);

        run.take("sacrifice the Forest", pays_with(lands[0]));
        assert_eq!(run.state().objects.get(lands[0]).zone, Zone::Graveyard);
        pass_to_v1(&mut run, actor);
        assert_reads_v1(&run, actor);
        pass_to_v1(&mut run, opponent);
        assert_reads_v1(&run, opponent);
        run.settle(|_, _| None);
        for permanent in [lands[1], colonnade] {
            assert_eq!(run.state().objects.get(permanent).zone, Zone::Battlefield);
        }
    }
}

/// Witch-Blessed Meadow, the land side of Witch Enchanter, pays for Baloth
/// Prime's own ability. A land was sacrificed, so Baloth Prime makes a Beast
/// (#1760).
#[test]
fn issue1760_a_land_side_that_pays_sets_off_baloth_prime() {
    for actor in SEATS {
        let opponent = actor.opponent();
        let mut state = ready_v1(actor);
        let baloth = put(&mut state, actor, "Baloth Prime", Zone::Battlefield);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        let meadow = put(&mut state, actor, "Witch Enchanter", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::C, 4)]);
        hold_a_response_v1(&mut state, opponent);
        let mut run = RunV1::new(label_v1("land-side-baloth", actor), actor, state);

        run.take("play the land side", plays_land(meadow));
        assert!(options_of_v1(&run.menu(), meadow, 2), "{}", run.text());
        // Pay 3 life, so that it enters untapped.
        run.answer(1);
        let life = run.state().players[actor.index()].life;
        run.take("use Baloth Prime", activate_v1(baloth, Some(0)));
        let menu = run.menu();
        assert_eq!(menu.len(), 2, "{menu:#?}");
        assert!(menu.iter().any(pays_with(forest)), "{menu:#?}");
        assert_reads_v1(&run, actor);

        run.take("sacrifice the land side", pays_with(meadow));
        assert_eq!(run.state().objects.get(meadow).zone, Zone::Graveyard);
        pass_to_v1(&mut run, actor);
        // The ability, and above it the trigger.
        let stack = &run.state().stack;
        assert_eq!(stack.len(), 2, "{}", run.text());
        assert!(stack.iter().all(|item| item.source == baloth));
        assert_reads_v1(&run, actor);
        pass_to_v1(&mut run, opponent);
        assert_reads_v1(&run, opponent);
        run.settle(|_, _| None);
        let state = run.state();
        let beasts = state.players[actor.index()]
            .battlefield
            .iter()
            .filter(|&&object| {
                let definition = state.objects.get(object).card_def;
                crate::card_def::CARD_DEFS[usize::from(definition)].name == "Baloth Beast Token"
            })
            .count();
        assert_eq!(beasts, 1, "{}", run.text());
        assert_eq!(state.players[actor.index()].life, life + 2);
        assert_eq!(state.objects.get(forest).zone, Zone::Battlefield);
    }
}
