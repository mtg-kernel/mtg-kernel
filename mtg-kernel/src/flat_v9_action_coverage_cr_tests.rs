//! FlatV9 action coverage, C/R addendum v3 (design
//! `FLAT-V9-ACTION-COVERAGE-ADDENDUM-CR-v3.md`): fail-before-fix fixtures
//! reproducing the T13 diagnostic keys' shapes for families C, R1, R2, R3
//! and IR. Each scenario plays real engine entries in a Cube engine-windows
//! session for both seats and records every visited decision's FlatV9
//! outcome with the coverage harness; the tests pin the refusals these
//! families produce before their fixes.

use super::*;

/// Drives `state` with `answer` until it returns None at a decision.
fn drive_v1(
    state: &mut GameState,
    mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) {
    for _ in 0..64 {
        let decision = engine::advance_until_decision(state);
        match answer(state, &decision) {
            Some(action) => {
                engine::step(state, action).unwrap_or_else(|error| panic!("{decision:?}: {error}"))
            }
            None => return,
        }
    }
    panic!("the setup did not settle");
}

// ---- C: a noncast Phyrexian Metamorph's copy entry (keys u14/j71/s1, u2/j65/s1,
// u76/j49/s1) ---------------------------------------------------------------------

/// Reanimate returns the actor's Phyrexian Metamorph with four public
/// candidates on the battlefields; the actor copies the opponent's Kappa
/// Cannoneer, or declines.
fn reanimate_metamorph_v1(actor: PlayerId, decline: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
    let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Graveyard);
    put(&mut state, actor, "Sol Ring", Zone::Battlefield);
    put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    let kappa = put(&mut state, opponent, "Kappa Cannoneer", Zone::Battlefield);
    put(&mut state, opponent, "Manifold Key", Zone::Battlefield);
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 1)]);
    let name = if decline {
        "cr-c-reanimate-decline"
    } else {
        "cr-c-reanimate-copy"
    };
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    run.take("cast Reanimate", cast_v1(reanimate));
    run.take("target the Metamorph", object_target_v1(metamorph));
    run.pass_until("the copy menu", |menu| {
        effect_source_v1(menu) == Some(metamorph)
    });
    if decline {
        run.take("decline the copy", is_finish_v1);
    } else {
        run.take("copy Kappa Cannoneer", object_target_v1(kappa));
        run.finish_if_offered();
    }
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_cr_c_noncast_metamorph_copy_entry_refuses() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                reanimate_metamorph_v1(actor, false),
                reanimate_metamorph_v1(actor, true),
            ]
        })
        .collect();
    for run in &runs {
        eprintln!("{}", run.text());
    }
    for run in &runs {
        let refusals = run.refusals();
        assert!(
            refusals.iter().any(|(seat, menu, outcome)| *seat == "actor"
                && menu.starts_with("choose_effect_target")
                && *outcome == action_v1(A::CorruptCurrentBinding)),
            "{}",
            run.text()
        );
    }
}

// ---- R1: a departed Shelldock Isle's hideaway link (keys u3/j71/s1, u1/j98/s0) ----

/// The actor plays Shelldock Isle and hides one of the top four cards; the
/// opponent channels Boseiju, Who Endures at the Isle, which leaves while
/// the hidden card stays in exile.
fn shelldock_departed_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let isle = put(&mut state, actor, "Shelldock Isle", Zone::Hand);
    let boseiju = put(&mut state, opponent, "Boseiju, Who Endures", Zone::Hand);
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::G, 1), (ManaColor::C, 1)],
    );
    let mut run = RunV1::new(label_v1("cr-r1-shelldock-departed", actor), actor, state);
    run.take(
        "play Shelldock Isle",
        |row| matches!(row, ActionSemanticV1::PlayLand { source, .. } if source.arena_id == isle.0),
    );
    run.settle(|_, menu| {
        menu.iter()
            .position(|row| matches!(row, ActionSemanticV1::ChooseEffectTarget { .. }))
    });
    run.take("pass", is_pass_v1);
    run.pass_until("the channel", |menu| {
        menu.iter().any(activate_v1(boseiju, None))
    });
    run.take("channel Boseiju", activate_v1(boseiju, None));
    run.take("destroy the Isle", object_target_v1(isle));
    run.settle(|_, _| None);
    assert_eq!(
        run.state().objects.get(isle).zone,
        Zone::Graveyard,
        "{}",
        run.text()
    );
    run
}

#[test]
fn flat_v9_cr_r1_departed_hideaway_link_refuses() {
    let runs: Vec<_> = SEATS.into_iter().map(shelldock_departed_v1).collect();
    for run in &runs {
        eprintln!("{}", run.text());
    }
    for run in &runs {
        assert!(
            run.refusals().iter().any(|(_, _, outcome)| *outcome
                == OutcomeV1::Refuses(FlatDecisionErrorV2::InvalidReference)),
            "{}",
            run.text()
        );
    }
}

// ---- R2 and R3: a face-down manifested creature (keys u1/j58/s0, u58/j70/s0) ------

/// The opponent's Abhorrent Oculus manifests dread at the actor's upkeep: a
/// face-down 2/2 joins the opponent's battlefield. Returns the state at the
/// actor's first main phase, and the manifested permanent.
fn manifested_state_v1(actor: PlayerId) -> (GameState, ObjectId) {
    let opponent = actor.opponent();
    let mut state = ready_v1(opponent);
    for _ in 0..6 {
        put(&mut state, opponent, "Island", Zone::Graveyard);
    }
    let oculus = put(&mut state, opponent, "Abhorrent Oculus", Zone::Hand);
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::U, 1), (ManaColor::C, 2)],
    );
    let mut cast = false;
    drive_v1(&mut state, |state, decision| match decision {
        _ if state.active_player == actor
            && state.step == Step::Main1
            && matches!(decision, Decision::CastSpellOrPass { .. }) =>
        {
            None
        }
        Decision::CastSpellOrPass { player, .. } if *player == opponent && !cast => {
            cast = true;
            Some(Action::CastSpell(oculus))
        }
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        Decision::ChooseCostTargets { candidates, .. } => {
            Some(Action::ChooseCostTarget(candidates[0]))
        }
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            Some(Action::ChooseEffectTarget(legal_targets[0]))
        }
        Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(0)),
        Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(Vec::new())),
        Decision::DeclareBlockers { .. } => Some(Action::DeclareBlockers(Vec::new())),
        Decision::OrderTriggers { pending, .. } => {
            Some(Action::OrderTriggers((0..pending.len()).collect()))
        }
        other => panic!("the manifest setup: {other:?}"),
    });
    let manifested = state.players[opponent.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&object| state.objects.get(object).v4.face_down_v1.is_some())
        .expect("Oculus manifested a card");
    (state, manifested)
}

/// R2: the actor's Firebolt targets the opponent's manifested creature.
fn firebolt_manifest_v1(actor: PlayerId) -> RunV1 {
    let (mut state, manifested) = manifested_state_v1(actor);
    let firebolt = put(&mut state, actor, "Firebolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    let mut run = RunV1::new(label_v1("cr-r2-firebolt-manifest", actor), actor, state);
    run.take("cast Firebolt", cast_v1(firebolt));
    run.take(
        "target the manifested creature",
        object_target_v1(manifested),
    );
    run.settle(|_, _| None);
    run
}

#[test]
fn flat_v9_cr_r2_face_down_target_refuses_for_the_non_looker() {
    let runs: Vec<_> = SEATS.into_iter().map(firebolt_manifest_v1).collect();
    for run in &runs {
        eprintln!("{}", run.text());
    }
    for run in &runs {
        assert!(
            run.refusals()
                .iter()
                .any(|(seat, _, outcome)| *seat == "actor"
                    && *outcome == OutcomeV1::Refuses(FlatDecisionErrorV2::InvalidReference)),
            "{}",
            run.text()
        );
    }
}

/// R3 (addendum B41, conditional on the capture): the opponent attacks with
/// its manifested creature and the actor, holding a Myr Enforcer, decides
/// whether to block it.
fn manifest_attacker_v1(actor: PlayerId) -> RunV1 {
    let (mut state, manifested) = manifested_state_v1(actor);
    put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    let mut run = RunV1::new(label_v1("cr-r3-manifest-attacker", actor), actor, state);
    // The actor's turn passes without an attack; on the opponent's turn the
    // manifested creature attacks alone and the actor blocks it.
    let mut blocked = false;
    for _ in 0..128 {
        let menu = run.menu();
        if blocked && run.state().step == Step::Main2 && menu.iter().any(is_pass_v1) {
            run.visit();
            break;
        }
        if menu
            .iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseBlockerInclusion { .. }))
        {
            blocked = true;
        }
        let index = menu
            .iter()
            .position(|row| match row {
                ActionSemanticV1::ChooseAttackerInclusion {
                    attacker, include, ..
                } => (attacker.arena_id == manifested.0) == *include,
                ActionSemanticV1::ChooseBlockerInclusion { include, .. } => *include,
                _ => false,
            })
            .or_else(|| menu.iter().position(is_pass_v1))
            .unwrap_or(0);
        run.answer(index);
    }
    assert!(
        run.visits
            .iter()
            .any(|visit| visit.menu.starts_with("choose_blocker_inclusion")),
        "{}",
        run.text()
    );
    run
}

#[test]
fn flat_v9_cr_r3_face_down_attacker_refuses_for_the_defender() {
    let runs: Vec<_> = SEATS.into_iter().map(manifest_attacker_v1).collect();
    for run in &runs {
        eprintln!("{}", run.text());
    }
    for run in &runs {
        assert!(
            run.refusals()
                .iter()
                .any(|(seat, menu, outcome)| *seat == "actor"
                    && menu.starts_with("choose_blocker_inclusion")
                    && *outcome == OutcomeV1::Refuses(FlatDecisionErrorV2::InvalidReference)),
            "{}",
            run.text()
        );
    }
}

// ---- IR: an inherited copy target whose controller changed (key u66/j12/s0) -------

/// The actor holds Dack Fayden's emblem (from a real -6) and casts Chain
/// Lightning at the opponent's Myr Enforcer: the emblem's trigger takes it,
/// and as Chain Lightning resolves its new controller, the actor, may pay to
/// copy it, with the inherited target captured under the old controller.
fn dack_chain_lightning_v1(actor: PlayerId, pay: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let dack = put(&mut state, actor, "Dack Fayden", Zone::Hand);
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(dack, Zone::Battlefield),
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, dack, 3);
    let mut activated = false;
    drive_v1(&mut state, |state, decision| match decision {
        Decision::CastSpellOrPass {
            player,
            activatable_abilities,
            ..
        } if *player == actor && !activated => {
            activated = true;
            let (source, index) = activatable_abilities
                .iter()
                .copied()
                .filter(|(source, _)| *source == dack)
                .last()
                .expect("Dack's -6");
            Some(Action::ActivateAbility(source, index))
        }
        Decision::CastSpellOrPass { player, .. }
            if *player == actor && activated && state.stack.is_empty() =>
        {
            None
        }
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        other => panic!("Dack's emblem: {other:?}"),
    });
    let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
    let bolt = put(&mut state, actor, "Chain Lightning", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 3)]);
    let name = if pay {
        "cr-ir-dack-chain-pay"
    } else {
        "cr-ir-dack-chain-decline"
    };
    let mut run = RunV1::new(label_v1(name, actor), actor, state);
    run.take("cast Chain Lightning", cast_v1(bolt));
    run.take("target the Enforcer", object_target_v1(enforcer));
    run.settle(|_, menu| {
        menu.iter().position(|row| {
            matches!(row, ActionSemanticV1::ChooseSpellCopyPayment { pay: own, .. } if *own == pay)
        })
    });
    run
}

#[test]
fn flat_v9_cr_ir_inherited_copy_target_refuses() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                dack_chain_lightning_v1(actor, true),
                dack_chain_lightning_v1(actor, false),
            ]
        })
        .collect();
    for run in &runs {
        eprintln!("{}", run.text());
    }
    for run in &runs {
        assert!(
            run.refusals().iter().any(|(_, _, outcome)| *outcome
                == OutcomeV1::Refuses(FlatDecisionErrorV2::InconsistentReference)),
            "{}",
            run.text()
        );
    }
}
