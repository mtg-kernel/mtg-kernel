//! Thespian's Stage copies a land that is itself a copy (#1858, #1609). What the
//! first copy effect added is part of the copiable values (CR 707.2, 707.9), so
//! the Stage has it too.

use super::*;

const STAGE: &str = "Thespian's Stage";
const MAN: &str = "Absorbing Man";
const VOLCANIC: &str = "Volcanic Island";
const ARBOR: &str = "Dryad Arbor";

/// `actor`'s `stage` becomes a copy of `land` through its own ability.
fn stage_copies(state: &mut GameState, actor: PlayerId, stage: ObjectId, land: ObjectId) {
    pool(state, actor, &[], 2);
    activate(state, stage, 0, &[Target::Object(land)]);
    settled(state);
    assert_eq!(
        state.objects.get(stage).card_def,
        state.objects.get(land).card_def
    );
}

/// `object` is a Volcanic Island with all that Absorbing Man's copy adds.
fn is_volcanic_man(state: &GameState, object: ObjectId) {
    assert_eq!(zone(state, object), Zone::Battlefield);
    assert_eq!(state.objects.get(object).card_def, id(VOLCANIC));
    assert_eq!(engine::effective_name(state, object), MAN);
    assert!(has_type(state, object, CardType::Land));
    assert!(has_type(state, object, CardType::Creature));
    assert!(has_subtype(state, object, Subtype::Island));
    assert!(has_subtype(state, object, Subtype::Human));
    assert!(has_subtype(state, object, Subtype::Villain));
    assert_eq!(power_toughness(state, object), (4, 4));
    assert!(keyword(state, object, Keywords::VIGILANCE));
    assert!(engine::effective_supertypes(state, object).contains(&Supertype::Legendary));
}

/// Plays on to `player`'s next first main phase, in which their Absorbing Man
/// copies `land`.
fn man_copies(state: &mut GameState, player: PlayerId, land: ObjectId) {
    pass_until(state, |s| s.active_player != player);
    pass_until(state, |s| {
        s.active_player == player && s.step == Step::Main1
    });
    settle_choosing(state, land);
}

/// `actor`'s main phase. Their Stage has copied the opponent's Absorbing Man,
/// who is a Volcanic Island until the opponent's next turn. Returns the Stage,
/// Absorbing Man and the opponent's plain Volcanic Island.
fn stage_as_volcanic_man(actor: PlayerId) -> (GameState, [ObjectId; 3]) {
    let opponent = actor.opponent();
    let mut state = main_phase_of(opponent);
    let stage = put(&mut state, actor, STAGE, Zone::Battlefield);
    let volcanic = put(&mut state, opponent, VOLCANIC, Zone::Battlefield);
    let man = put(&mut state, opponent, MAN, Zone::Battlefield);
    man_copies(&mut state, opponent, volcanic);
    is_volcanic_man(&state, man);
    to_main_of(&mut state, actor);
    is_volcanic_man(&state, man);
    stage_copies(&mut state, actor, stage, man);
    (state, [stage, man, volcanic])
}

#[test]
fn issue1858_stage_has_what_absorbing_mans_copy_added() {
    for actor in [P0, P1] {
        let (state, [stage, man, volcanic]) = stage_as_volcanic_man(actor);
        live_and_reloaded(state, |state| {
            is_volcanic_man(state, stage);
            // His own copy ends. Stage's has no end.
            pass_until(state, |s| {
                s.active_player != actor && s.step == Step::Upkeep
            });
            assert_eq!(state.objects.get(man).card_def, id(MAN));
            is_volcanic_man(state, stage);
            pass_until(state, |s| s.step == Step::Main1);
            settle_choosing(state, volcanic);
            // Its next copy is the plain land, and nothing of him stays.
            to_main_of(state, actor);
            let kept = def(VOLCANIC).activated_abilities.len();
            pool(state, actor, &[], 2);
            activate(
                state,
                stage,
                u8::try_from(kept).unwrap(),
                &[Target::Object(volcanic)],
            );
            settled(state);
            is_plain_volcanic_island(state, stage);
            assert!(!saves_exceptions(state, stage));
        });
    }
}

/// Under one player the Stage and Absorbing Man are two legendary permanents
/// with the same name.
#[test]
fn issue1858_stage_as_absorbing_man_meets_the_legend_rule() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let stage = put(&mut state, actor, STAGE, Zone::Battlefield);
        let volcanic = put(&mut state, actor, VOLCANIC, Zone::Battlefield);
        let man = put(&mut state, actor, MAN, Zone::Battlefield);
        man_copies(&mut state, actor, volcanic);
        pool(&mut state, actor, &[], 2);
        activate(&mut state, stage, 0, &[Target::Object(man)]);
        live_and_reloaded(state, |state| {
            let mut choices = 0;
            settle_with(state, |_, decision| match decision {
                Decision::ChooseLegendPermanent { candidates, .. } => {
                    assert_eq!(candidates.len(), 2);
                    assert!(candidates.contains(&stage) && candidates.contains(&man));
                    choices += 1;
                    Action::ChooseLegendPermanent(stage)
                }
                other => panic!("unexpected choice: {other:?}"),
            });
            assert_eq!(choices, 1);
            is_volcanic_man(state, stage);
            assert_eq!(zone(state, man), Zone::Graveyard);
            assert_eq!(state.objects.get(man).card_def, id(MAN));
        });
    }
}

/// An Assimilation Aegis makes the Stage a Llanowar Elves, without anything of
/// Absorbing Man. When the Aegis has left, the Stage is what it was before.
#[test]
fn issue1858_newer_copy_hides_what_the_stage_copied() {
    for actor in [P0, P1] {
        let (mut state, [stage, ..]) = stage_as_volcanic_man(actor);
        let elves = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let aegis = aegis_exiling(&mut state, actor, elves);
        equip_aegis(&mut state, actor, aegis, stage, elves);
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(engine::effective_name(state, stage), "Llanowar Elves");
            assert!(!has_type(state, stage, CardType::Land));
            assert!(!has_subtype(state, stage, Subtype::Villain));
            assert!(!keyword(state, stage, Keywords::VIGILANCE));
            let supertypes = engine::effective_supertypes(state, stage);
            assert!(!supertypes.contains(&Supertype::Legendary));
            disenchant_by(state, actor, aegis);
            is_volcanic_man(state, stage);
        });
    }
}

/// The opponent copies such a Stage. The copy has the additions too, and the
/// save loads, also after the Stage has left.
#[test]
fn issue1858_copy_of_such_a_stage_has_the_additions_too() {
    for actor in [P0, P1] {
        for copier in ["Reanimate", "Phantasmal Image"] {
            let opponent = actor.opponent();
            let (mut state, [stage, man, _]) = stage_as_volcanic_man(actor);
            // Or the legend rule would ask about him and the copy.
            event::propose_and_commit(&mut state, ProposedEvent::zone_change(man, Zone::Graveyard));
            to_main_of(&mut state, opponent);
            let copy = copy_with(&mut state, opponent, stage, copier, stage);
            live_and_reloaded(state, |state| {
                next(state);
                is_volcanic_man(state, copy);
                if copier == "Reanimate" {
                    assert!(has_type(state, copy, CardType::Artifact));
                } else {
                    assert!(is_sacrificed_as_a_target(state, copy));
                }
                event::propose_and_commit(
                    state,
                    ProposedEvent::zone_change(stage, Zone::Graveyard),
                );
                assert_eq!(state.objects.get(stage).card_def, id(STAGE));
                let mut loaded = reload(state);
                next(&mut loaded);
                is_volcanic_man(&loaded, copy);
                to_main_of(state, actor);
                is_volcanic_man(state, copy);
            });
        }
    }
}

/// What a copy of Dryad Arbor made by `copier` has besides that card.
fn has_the_addition(state: &GameState, object: ObjectId, copier: &str) -> bool {
    match copier {
        "Phantasmal Image" => is_sacrificed_as_a_target(state, object),
        "Reflection of Kiki-Jiki" => hasty(state, object),
        _ => has_type(state, object, CardType::Artifact),
    }
}

/// `actor`'s main phase. `copier` has made a copy of their Dryad Arbor, and
/// their Stage has copied that. Returns the Stage and the Arbor.
fn stage_as_an_arbor_copy(actor: PlayerId, copier: &str) -> (GameState, [ObjectId; 2]) {
    let (mut state, saheeli) = with_saheeli(actor);
    let stage = put(&mut state, actor, STAGE, Zone::Battlefield);
    let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
    let copy = if copier == "Reflection of Kiki-Jiki" {
        reflection_copies(&mut state, actor, arbor, 1)[0]
    } else {
        copy_with(&mut state, actor, saheeli, copier, arbor)
    };
    assert!(has_the_addition(&state, copy, copier));
    if copier == "Phantasmal Image" {
        // Or Image would be sacrificed as the target of Stage's ability.
        under_dress_down(&mut state, actor, |state| {
            stage_copies(state, actor, stage, copy);
        });
    } else {
        stage_copies(&mut state, actor, stage, copy);
    }
    (state, [stage, arbor])
}

fn stage_has_the_addition_of(copier: &str) {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let (state, [stage, arbor]) = stage_as_an_arbor_copy(actor, copier);
        assert!(!has_the_addition(&state, arbor, copier));
        live_and_reloaded(state, |state| {
            // Also when Saheeli's copy and Reflection's token are gone.
            to_main_of(state, opponent);
            assert_eq!(state.objects.get(stage).card_def, id(ARBOR));
            assert_eq!(engine::effective_name(state, stage), ARBOR);
            assert!(has_the_addition(state, stage, copier));
            // The opponent's Metamorph copies it, and the save loads.
            let metamorph = metamorph_returns_as(state, opponent, stage);
            assert!(has_the_addition(state, metamorph, copier));
            next(&mut reload(state));
            to_main_of(state, actor);
            assert!(has_the_addition(state, stage, copier));
        });
    }
}

#[test]
fn issue1858_stage_copies_what_metamorph_added() {
    stage_has_the_addition_of("Phyrexian Metamorph");
}

#[test]
fn issue1858_stage_copies_what_saheeli_added() {
    stage_has_the_addition_of("Saheeli");
}

#[test]
fn issue1609_stage_copies_the_haste_of_a_reflection_token() {
    stage_has_the_addition_of("Reflection of Kiki-Jiki");
}

/// The opponent's Stage targets the Stage that is an Illusion, which is
/// sacrificed, and their Stage stays itself.
#[test]
fn issue1858_stage_as_an_image_is_sacrificed_as_a_target() {
    stage_has_the_addition_of("Phantasmal Image");
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let (mut state, [stage, _]) = stage_as_an_arbor_copy(actor, "Phantasmal Image");
        to_main_of(&mut state, opponent);
        let other = put(&mut state, opponent, STAGE, Zone::Battlefield);
        live_and_reloaded(state, |state| {
            pool(state, opponent, &[], 2);
            activate(state, other, 0, &[Target::Object(stage)]);
            settled(state);
            assert_eq!(zone(state, stage), Zone::Graveyard);
            assert_eq!(state.objects.get(stage).card_def, id(STAGE));
            assert_eq!(state.objects.get(other).card_def, id(STAGE));
        });
    }
}

/// A land that nothing was added to gives the Stage no more than before.
#[test]
fn issue1858_plain_land_adds_nothing_to_the_stage() {
    for actor in [P0, P1] {
        let mut state = main_phase_of(actor);
        let stage = put(&mut state, actor, STAGE, Zone::Battlefield);
        let arbor = put(&mut state, actor.opponent(), ARBOR, Zone::Battlefield);
        stage_copies(&mut state, actor, stage, arbor);
        assert!(!saves_exceptions(&state, stage));
        live_and_reloaded(state, |state| {
            next(state);
            assert_eq!(engine::effective_name(state, stage), ARBOR);
            assert_eq!(power_toughness(state, stage), (1, 1));
            for copier in [
                "Phantasmal Image",
                "Phyrexian Metamorph",
                "Reflection of Kiki-Jiki",
            ] {
                assert!(!has_the_addition(state, stage, copier), "{copier}");
            }
        });
    }
}
