//! #1557: Absorbing Man copies a Thespian's Stage that is already a Volcanic
//! Island, and his menu offers the ability that Stage's copy kept. The
//! network's input must build at each question that follows from it, for both
//! players, in the game and in the same game loaded from a save.

use super::*;
use crate::state::Target;

/// `actor`'s first main phase with {2} to spend. Their Absorbing Man is a copy
/// of their Stage, which is a Volcanic Island. Returns him and the opponent's
/// Underground Sea.
fn man_with_the_kept_ability(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let volcanic = put(&mut state, opponent, "Volcanic Island", Zone::Battlefield);
    let sea = put(&mut state, opponent, "Underground Sea", Zone::Battlefield);
    let stage = put(&mut state, actor, "Thespian's Stage", Zone::Battlefield);
    let man = put(&mut state, actor, "Absorbing Man", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::C, 2)]);
    answer_standing_v1(&mut state, Action::ActivateAbility(stage, 0));
    let shown = |state: &GameState, object: ObjectId| state.objects.get(object).card_def;
    for _ in 0..200 {
        let decision = engine::advance_until_decision(&mut state);
        if state.active_player == actor
            && state.step == Step::Main1
            && state.stack.is_empty()
            && shown(&state, man) == shown(&state, volcanic)
        {
            assert_eq!(shown(&state, stage), shown(&state, volcanic));
            add_mana_v1(&mut state, actor, &[(ManaColor::C, 2)]);
            return (state, man, sea);
        }
        let action = match decision {
            // First Stage's ability, then Absorbing Man's trigger.
            Decision::ChooseTargets { legal_targets, .. } => {
                let land = if shown(&state, stage) == shown(&state, volcanic) {
                    stage
                } else {
                    volcanic
                };
                assert!(legal_targets.contains(&Target::Object(land)));
                Action::ChooseTarget(Target::Object(land))
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            other => panic!("unexpected decision {other:?}"),
        };
        engine::step(&mut state, action).unwrap();
    }
    panic!("Absorbing Man never copied the Stage");
}

#[test]
fn flat_v9_coverage_p_kept_stage_ability_of_absorbing_man_encodes() {
    for actor in SEATS {
        let (live, man, sea) = man_with_the_kept_ability(actor);
        let loaded: GameState =
            serde_json::from_slice(&serde_json::to_vec(&live).unwrap()).unwrap();
        for (name, mut state) in [("live", live), ("loaded", loaded)] {
            // The opponent gets to answer with the ability on the stack.
            put(&mut state, actor.opponent(), "Ancestral Recall", Zone::Hand);
            add_mana_v1(&mut state, actor.opponent(), &[(ManaColor::U, 1)]);
            let shown = &crate::card_def::CARD_DEFS[usize::from(state.objects.get(man).card_def)];
            let kept = u8::try_from(shown.activated_abilities.len()).unwrap();
            let mut run = RunV1::new(
                label_v1(&format!("p-kept-stage-{name}"), actor),
                actor,
                state,
            );
            run.take("the kept ability", activate_v1(man, Some(kept)));
            run.take("the Sea", object_target_v1(sea));
            run.settle(|_, _| None);
            let state = run.state();
            assert_eq!(
                state.objects.get(man).card_def,
                state.objects.get(sea).card_def
            );
            assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
            assert!(
                run.visits.iter().any(|visit| visit.seat == "opponent"),
                "{}",
                run.text()
            );
        }
    }
}
