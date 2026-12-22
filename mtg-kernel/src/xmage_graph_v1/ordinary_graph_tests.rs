//! Issue #1724: hiding face-down cards must not change any other graph.
//!
//! The digests cover every byte that the paper run reads: the ids, values,
//! edges and labels, the decision type, and the candidates in the order of
//! the legal actions. This test writes them to the log of a run with the
//! encoder before #1724. The fix then compares its graphs with them.

use super::*;
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::policy_surface_v5::CombatDecisionsV1;
use crate::rl::{PlayerSeatV1, TargetRefV1};
use crate::rl_session::{FastActorDecisionKindV1, FastActorResponseV1, FastActorSessionV1};
use sha2::{Digest, Sha256};
use std::io::Write as _;

/// `active` has lands, three creatures, a land drop and two spells. The other
/// player has a creature and an answer.
fn board(active: PlayerId) -> GameState {
    let other = active.opponent();
    let mut state = ready_state_for(active);
    for player in [active, other] {
        for _ in 0..5 {
            put(&mut state, player, "Forest", Zone::Library);
        }
    }
    for name in [
        "Mountain",
        "Forest",
        "Great Furnace",
        "Timberwatch Elf",
        "Quirion Ranger",
        "Voldaren Epicure",
    ] {
        put(&mut state, active, name, Zone::Battlefield);
    }
    for name in ["Lightning Bolt", "Cast into the Fire", "Mountain"] {
        put(&mut state, active, name, Zone::Hand);
    }
    for name in ["Mountain", "Voldaren Epicure"] {
        put(&mut state, other, name, Zone::Battlefield);
    }
    put(&mut state, other, "Lightning Bolt", Zone::Hand);
    state
}

/// The paper run asks combat in the `Xmage` style.
fn session(state: GameState) -> FastActorSessionV1 {
    FastActorSessionV1::from_v3_fixture_state_with_combat_decisions(state, CombatDecisionsV1::Xmage)
}

fn choose(session: &mut FastActorSessionV1, wanted: impl Fn(&ActionSemanticV1) -> bool) {
    let FastActorResponseV1::Decision(decision) = session.current_response() else {
        panic!("the game is over");
    };
    let actions = session.diagnostic_current_action_semantics().unwrap();
    let index = actions
        .iter()
        .position(wanted)
        .unwrap_or_else(|| panic!("not offered: {actions:?}"));
    session
        .step(decision.episode_id, decision.step, index as u32)
        .unwrap();
}

fn cast(session: &mut FastActorSessionV1, active: PlayerId, name: &str) {
    let state = session.game_state();
    let spell = state.players[active.index()]
        .hand
        .iter()
        .copied()
        .find(|&card| state.objects.get(card).name == name)
        .unwrap();
    choose(session, |action| match action {
        ActionSemanticV1::CastSpell { source, .. } => source.arena_id == spell.0,
        _ => false,
    });
}

fn attacks(wanted: bool) -> impl Fn(&ActionSemanticV1) -> bool {
    move |action| match action {
        ActionSemanticV1::ChooseAttackerInclusion { include, .. } => *include == wanted,
        _ => false,
    }
}

/// The five positions, and who decides in each.
fn positions(active: PlayerId) -> [(&'static str, PlayerId, FastActorSessionV1); 5] {
    let other = active.opponent();
    let priority = session(board(active));
    let actions = priority.diagnostic_current_action_semantics().unwrap();
    let offered: Vec<(&str, &str)> = actions
        .iter()
        .filter_map(|action| {
            let (kind, source) = match action {
                ActionSemanticV1::PlayLand { source, .. } => ("play", source),
                ActionSemanticV1::CastSpell { source, .. } => ("cast", source),
                ActionSemanticV1::ActivateManaAbility { source, .. } => ("mana", source),
                ActionSemanticV1::ActivateAbility { source, .. } => ("activate", source),
                _ => return None,
            };
            let objects = &priority.game_state().objects;
            Some((kind, objects.get(ObjectId(source.arena_id)).name.as_str()))
        })
        .collect();
    for wanted in [
        ("play", "Mountain"),
        ("cast", "Lightning Bolt"),
        ("cast", "Cast into the Fire"),
        ("mana", "Mountain"),
        ("mana", "Forest"),
        ("mana", "Great Furnace"),
        ("activate", "Timberwatch Elf"),
        ("activate", "Quirion Ranger"),
    ] {
        assert!(offered.contains(&wanted), "no {wanted:?} in {offered:?}");
    }

    let mut targeted = session(board(active));
    let creature = *targeted.game_state().players[other.index()]
        .battlefield
        .last()
        .unwrap();
    cast(&mut targeted, active, "Lightning Bolt");
    choose(&mut targeted, |action| {
        matches!(
            action,
            ActionSemanticV1::ChooseTarget {
                target: TargetRefV1::Object { object },
                ..
            } if object.arena_id == creature.0
        )
    });
    assert_eq!(targeted.game_state().stack.len(), 1);
    assert_eq!(targeted.game_state().stack[0].targets.len(), 1);

    let mut state = board(active);
    state.step = Step::DeclareAttackers;
    state.engine.combat.attackers_declared = false;
    let mut attack = session(state);
    choose(&mut attack, attacks(true));
    let mut block = attack.clone();
    for _ in 0..8 {
        let FastActorResponseV1::Decision(decision) = block.current_response() else {
            panic!("the game is over");
        };
        match decision.decision_kind {
            FastActorDecisionKindV1::AttackerInclusion => choose(&mut block, attacks(false)),
            FastActorDecisionKindV1::BlockerInclusion => break,
            _ => choose(&mut block, |action| {
                matches!(action, ActionSemanticV1::Pass { .. })
            }),
        }
    }
    for (combat, kind) in [
        (&attack, FastActorDecisionKindV1::AttackerInclusion),
        (&block, FastActorDecisionKindV1::BlockerInclusion),
    ] {
        let FastActorResponseV1::Decision(decision) = combat.current_response() else {
            panic!("the game is over");
        };
        assert_eq!(decision.decision_kind, kind);
    }

    let mut mode = session(board(active));
    cast(&mut mode, active, "Cast into the Fire");
    let actions = mode.diagnostic_current_action_semantics().unwrap();
    assert!(
        actions.len() == 2
            && actions
                .iter()
                .all(|a| matches!(a, ActionSemanticV1::ChooseSpellMode { .. })),
        "{actions:?}"
    );

    [
        ("priority with mana", active, priority),
        ("a targeted spell on the stack", other, targeted),
        ("the second attacker", active, attack),
        ("a blocker", other, block),
        ("the mode of a spell", active, mode),
    ]
}

/// The digest of the graph as the paper run reads it, without debug names.
fn digest(what: &str, decider: PlayerId, session: &FastActorSessionV1) -> String {
    let FastActorResponseV1::Decision(decision) = session.current_response() else {
        panic!("{what}: the game is over");
    };
    assert_eq!(
        decision.acting_player,
        PlayerSeatV1::from(decider),
        "{what}"
    );
    let graph = session.xmage_graph_v1(false).expect(what);
    assert!(graph.debug.is_none(), "{what}");
    assert!(!graph.ids.is_empty() && !graph.edge_child.is_empty());
    assert!(graph.candidates.len() > 1, "{what}");
    assert_eq!(
        graph.candidates.len(),
        decision.legal_action_count as usize,
        "{what}"
    );
    let candidates: Vec<i32> = graph
        .candidates
        .iter()
        .map(|candidate| match *candidate {
            CandidateV1::Node(node) => {
                assert!((node as usize) < graph.ids.len(), "{what}");
                node as i32
            }
            CandidateV1::UseFalse => -1,
            CandidateV1::UseTrue => -2,
        })
        .collect();
    let mut hash = Sha256::new();
    for part in [
        graph.ids.as_slice(),
        &graph.values,
        &graph.edge_child,
        &graph.edge_parent,
        &graph.edge_label,
        &[graph.decision_type as i32],
        &candidates,
    ] {
        hash.update((part.len() as u32).to_le_bytes());
        for value in part {
            hash.update(value.to_le_bytes());
        }
    }
    format!("{:x}", hash.finalize())
}

#[test]
fn issue1724_ordinary_graphs_are_the_same_cold_and_warm() {
    let played: Vec<_> = [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(|active| positions(active).map(|(what, decider, s)| (what, active, decider, s)))
        .collect();
    assert_eq!(played.len(), 10);
    // Cold: no card's template is known.
    let mut cold = Vec::new();
    for (what, _, decider, session) in &played {
        TEMPLATES.with(|known| known.borrow_mut().clear());
        cold.push(digest(what, *decider, session));
        assert!(TEMPLATES.with(|known| !known.borrow().is_empty()));
    }
    // Once through all positions without clearing. Then every template is
    // known, and the same graphs are read in the reverse order.
    for ((what, _, decider, session), cold) in played.iter().zip(&cold) {
        assert_eq!(*cold, digest(what, *decider, session), "{what}: filling");
    }
    for ((what, _, decider, session), cold) in played.iter().zip(&cold).rev() {
        assert_eq!(*cold, digest(what, *decider, session), "{what}: warm");
    }
    // Straight to stderr, because the test harness hides what a passing test
    // prints.
    let lines: String = played
        .iter()
        .zip(&cold)
        .map(|((what, active, ..), digest)| {
            format!(
                "issue1724 digest: {what}, seat {}: {digest}\n",
                active.index()
            )
        })
        .collect();
    let mut log = std::io::stderr().lock();
    log.write_all(lines.as_bytes()).unwrap();
    log.flush().unwrap();
}
