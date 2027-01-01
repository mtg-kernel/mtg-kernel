//! Repairs since rules 99 that let a Cube game offer something it did not before.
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

fn attack_v1(attacker: ObjectId, attacks: bool) -> impl Fn(&ActionSemanticV1) -> bool {
    move |row| {
        matches!(row, ActionSemanticV1::ChooseAttackerInclusion { attacker: own, include, .. }
            if own.arena_id == attacker.0 && *include == attacks)
    }
}

/// Passes, and attacks with nothing else, until `ready`.
fn play_until(run: &mut RunV1, what: &str, ready: impl Fn(&RunV1) -> bool) {
    for _ in 0..64 {
        if ready(run) {
            return;
        }
        let index = row_of(run, "pass", |row| {
            is_pass_v1(row)
                || matches!(
                    row,
                    ActionSemanticV1::ChooseAttackerInclusion { include: false, .. }
                )
        });
        run.answer(index);
    }
    panic!("{what} never came\n{}", run.text());
}

/// `attacker` is offered as an attacker, attacks alone in the live and in the
/// loaded game, and deals `damage`.
fn attacks_for(run: &mut RunV1, attacker: ObjectId, damage: i32) {
    let turn = run.state().turn_id_v1();
    play_until(run, "the attack", |run| {
        run.menu().iter().any(attack_v1(attacker, true))
    });
    let row = row_of(run, "attack", attack_v1(attacker, true));
    let mut saved = read_live_and_loaded(run, attacker, row);
    let defender = run.actor.opponent().index();
    for run in [run, &mut saved] {
        assert_eq!(run.state().turn_id_v1(), turn, "{}", run.text());
        let before = run.state().players[defender].life;
        run.answer(row);
        play_until(run, "the second main phase", |run| {
            run.state().step == Step::Main2
        });
        let after = run.state().players[defender].life;
        assert_eq!(after, before - damage, "{}", run.text());
    }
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

/// The two Rings have the same name, but only the animated one can attack.
#[test]
fn issue1663_flat_v9_offers_only_the_animated_ring_as_an_attacker() {
    for actor in SEATS {
        let mut state = cube_ready_v1(actor);
        let host = put(&mut state, actor, "Iron Man Armor", Zone::Battlefield);
        let model = put(&mut state, actor, "Sol Ring", Zone::Battlefield);
        let walker = put(&mut state, actor, "Saheeli, Sublime Artificer", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 2), (ManaColor::C, 3)]);
        let mut run = RunV1::cube(label_v1("animated-ring", actor), actor, state);
        run.take("cast the planeswalker", cast_v1(walker));
        run.settle(|_, _| None);
        run.take("make a creature", activate_v1(host, Some(0)));
        run.settle(|_, _| None);
        run.take("copy an artifact", activate_v1(walker, Some(0)));
        for target in [host, model] {
            run.take("choose artifact", object_target_v1(target));
        }
        run.finish_if_offered();
        run.settle(|_, _| None);
        shows(&run, host, "Sol Ring");
        assert!(!engine::object_has_type(
            run.state(),
            model,
            crate::card_def::CardType::Creature
        ));
        attacks_for(&mut run, host, 2);
    }
}

/// `run`'s actor casts Phyrexian Metamorph, and it copies `model`.
fn metamorph_copies(run: &mut RunV1, metamorph: ObjectId, model: ObjectId) {
    run.take("cast Phyrexian Metamorph", cast_v1(metamorph));
    run.pass_until("Metamorph's copy menu", |menu| {
        effect_source_v1(menu) == Some(metamorph)
    });
    run.take("copy it", object_target_v1(model));
    run.finish_if_offered();
}

/// Superior Spider-Man is a copy of Ragavan. A Metamorph of him has his name
/// too, so the legend rule asks which one stays.
#[test]
fn issue1669_flat_v9_reads_the_legend_choice_of_a_copied_spider_man_live_and_loaded() {
    for actor in SEATS {
        let mut state = cube_ready_v1(actor);
        let ragavan = "Ragavan, Nimble Pilferer";
        let ragavan = put(&mut state, actor, ragavan, Zone::Graveyard);
        let spider = put(&mut state, actor, "Superior Spider-Man", Zone::Hand);
        let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
        let mana = [(ManaColor::U, 2), (ManaColor::B, 1), (ManaColor::C, 5)];
        add_mana_v1(&mut state, actor, &mana);
        let mut run = RunV1::cube(label_v1("metamorph-spider-man", actor), actor, state);
        run.take("cast Superior Spider-Man", cast_v1(spider));
        run.pass_until("Spider-Man's copy menu", |menu| {
            effect_source_v1(menu) == Some(spider)
        });
        copy_donor_v1(&mut run, ragavan);
        run.settle(|_, _| None);
        shows(&run, spider, "Superior Spider-Man");

        metamorph_copies(&mut run, metamorph, spider);
        assert!(legend_menu_v1(&run.menu(), 2), "{}", run.text());
        for card in [spider, metamorph] {
            shows(&run, card, "Superior Spider-Man");
        }
        let row = row_of(&run, "Metamorph to keep", keep_v1(metamorph));
        let mut saved = read_live_and_loaded(&mut run, metamorph, row);
        for run in [&mut run, &mut saved] {
            run.answer(row);
            run.settle(|_, _| None);
            shows(run, metamorph, "Superior Spider-Man");
            assert_eq!(run.state().objects.get(spider).zone, Zone::Graveyard);
        }
    }
}

/// `actor`'s main phase with Reflection of Kiki-Jiki, Llanowar Elves, a
/// Metamorph and mana for casting it and activating Reflection.
fn with_reflection(actor: PlayerId, zone: Zone) -> (GameState, ObjectId, ObjectId, ObjectId) {
    let mut state = cube_ready_v1(actor);
    let fable = "Fable of the Mirror-Breaker";
    let fable = put(&mut state, actor, fable, Zone::Battlefield);
    propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
    let metamorph = put(&mut state, actor, "Phyrexian Metamorph", zone);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 1), (ManaColor::C, 4)]);
    (state, fable, elves, metamorph)
}

/// The actor's tokens that are copies of `elves`.
fn elf_tokens(run: &RunV1, elves: ObjectId) -> Vec<ObjectId> {
    let state = run.state();
    let elf = state.objects.get(elves).card_def;
    let mut tokens = state.players[run.actor.index()].battlefield.clone();
    tokens.retain(|&object| {
        let live = state.objects.get(object);
        live.v4.is_token && live.card_def == elf
    });
    tokens
}

/// A Metamorph of Reflection of Kiki-Jiki is that creature and not the Saga, so
/// it offers the ability that copies a creature.
#[test]
fn issue1669_flat_v9_reads_a_copied_reflections_ability_live_and_loaded() {
    for actor in SEATS {
        let (state, fable, elves, metamorph) = with_reflection(actor, Zone::Hand);
        let mut run = RunV1::cube(label_v1("metamorph-reflection", actor), actor, state);
        metamorph_copies(&mut run, metamorph, fable);
        run.settle(|_, _| None);
        shows(&run, metamorph, "Reflection of Kiki-Jiki");

        // As if it had been there since the turn began.
        let mut state = run.state().clone();
        state.objects.get_mut(metamorph).summoning_sick = false;
        let label = label_v1("metamorph-reflection-ready", actor);
        let mut run = RunV1::cube(label, actor, state);
        let row = row_of(&run, "Metamorph ability", activate_v1(metamorph, None));
        let mut saved = read_live_and_loaded(&mut run, metamorph, row);
        for run in [&mut run, &mut saved] {
            run.answer(row);
        }

        let row = row_of(&run, "Elves target", object_target_v1(elves));
        let targeting = read_live_and_loaded(&mut run, elves, row);
        for mut run in [run, saved, targeting] {
            run.take("copy the Elves", object_target_v1(elves));
            run.finish_if_offered();
            run.settle(|_, _| None);
            assert_eq!(elf_tokens(&run, elves).len(), 1, "{}", run.text());
        }
    }
}

fn reflection_token(run: &mut RunV1, fable: ObjectId, elves: ObjectId) -> ObjectId {
    run.take("use Reflection", activate_v1(fable, None));
    run.take("copy the Elves", object_target_v1(elves));
    run.finish_if_offered();
    run.settle(|_, _| None);
    let tokens = elf_tokens(run, elves);
    assert_eq!(tokens.len(), 1, "{}", run.text());
    tokens[0]
}

/// A cast Metamorph already copied the haste of Reflection's token.
#[test]
fn issue1669_flat_v9_reads_a_hasty_metamorphs_attack_live_and_loaded() {
    for actor in SEATS {
        let (state, fable, elves, metamorph) = with_reflection(actor, Zone::Hand);
        let mut run = RunV1::cube(label_v1("metamorph-haste", actor), actor, state);
        let token = reflection_token(&mut run, fable, elves);
        metamorph_copies(&mut run, metamorph, token);
        run.settle(|_, _| None);
        shows(&run, metamorph, "Llanowar Elves");
        assert!(run.state().objects.get(metamorph).summoning_sick);
        attacks_for(&mut run, metamorph, 1);
    }
}

/// Fanatic used to return a Metamorph with just the token's card definition,
/// losing the haste that Reflection added as part of the copy (707.9a).
#[test]
fn issue1669_flat_v9_reads_a_hasty_metamorph_returned_by_fanatic_live_and_loaded() {
    for actor in SEATS {
        let (mut state, fable, elves, metamorph) = with_reflection(actor, Zone::Graveyard);
        let fanatic = put(&mut state, actor, "Metamorphosis Fanatic", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::B, 2)]);
        let mut run = RunV1::cube(label_v1("fanatic-metamorph-haste", actor), actor, state);
        let token = reflection_token(&mut run, fable, elves);
        run.take("cast Metamorphosis Fanatic", cast_v1(fanatic));
        run.pass_until("Fanatic's target", |menu| {
            menu.iter().any(object_target_v1(metamorph))
        });
        run.take("return Metamorph", object_target_v1(metamorph));
        run.finish_if_offered();
        run.pass_until("Metamorph's copy menu", |menu| {
            menu.iter().any(object_target_v1(token))
        });
        run.take("copy the token", object_target_v1(token));
        run.finish_if_offered();
        run.settle(|_, _| None);
        shows(&run, metamorph, "Llanowar Elves");
        let returned = run.state().objects.get(metamorph);
        assert_eq!(returned.v4.lifelink_keyword_counters, 1);
        assert!(returned.summoning_sick);
        attacks_for(&mut run, metamorph, 1);
    }
}

/// Absorbing Man is a Volcanic Island in his controller's main phase, and
/// Thespian's Stage copies him. The Stage has his name and is a creature too, so
/// the legend rule asks which one stays, and the Stage can attack.
#[test]
fn issue1858_flat_v9_reads_a_stage_as_absorbing_man_live_and_loaded() {
    for actor in SEATS {
        let mut state = cube_ready_v1(actor);
        let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
        let island = put(&mut state, actor, "Volcanic Island", Zone::Battlefield);
        let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
        // His ability triggers as the main phase begins.
        state.step = Step::Upkeep;
        let mut run = RunV1::cube(label_v1("absorbing-man", actor), actor, state);
        run.pass_until("Absorbing Man's target", |menu| {
            menu.iter().any(object_target_v1(island))
        });
        run.take("copy the island", object_target_v1(island));
        run.finish_if_offered();
        run.settle(|_, _| None);
        shows(&run, man, "Absorbing Man");
        let land = run.state().objects.get(island).card_def;
        assert_eq!(run.state().objects.get(man).card_def, land);
        assert_eq!(run.state().step, Step::Main1);

        let mut state = run.state().clone();
        add_mana_v1(&mut state, actor, &[(ManaColor::C, 2)]);
        let mut run = RunV1::cube(label_v1("stage-as-man", actor), actor, state);
        run.take("use the Stage", activate_v1(stage, Some(0)));
        run.take("copy Absorbing Man", object_target_v1(man));
        run.finish_if_offered();
        run.pass_until("the legend rule", |menu| legend_menu_v1(menu, 2));
        for card in [stage, man] {
            shows(&run, card, "Absorbing Man");
        }
        let row = row_of(&run, "Stage to keep", keep_v1(stage));
        let mut saved = read_live_and_loaded(&mut run, stage, row);
        for run in [&mut run, &mut saved] {
            run.answer(row);
            run.settle(|_, _| None);
            shows(run, stage, "Absorbing Man");
            assert_eq!(run.state().objects.get(man).zone, Zone::Graveyard);
        }

        // As if something had untapped it.
        let mut state = run.state().clone();
        state.objects.get_mut(stage).tapped = false;
        let label = label_v1("stage-as-man-attacks", actor);
        let mut run = RunV1::cube(label, actor, state);
        attacks_for(&mut run, stage, 4);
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
