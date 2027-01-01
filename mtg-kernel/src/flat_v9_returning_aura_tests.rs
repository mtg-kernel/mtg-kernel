//! #1864: an Aura that comes back because an "until this leaves" permanent
//! left the battlefield. It enters attached (303.4f), and with nothing to
//! enchant it stays in exile (303.4g).
//!
//! The starting zones and mana are synthetic. Every cast, target, priority
//! pass and exile goes through the engine's driver.

use super::{decision_v1, v9_tensors_v1};
use crate::engine::{self, Action, Decision};
use crate::event::CommittedEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::{advance_to_next_main_for, put, ready_state_for};
use crate::rl::ActionSemanticV1;
use crate::rl_session::FastActorSessionV1;
use crate::state::{GameState, ObjectLinkV4, Target, Zone};

/// One spell: who casts it, once the stack is empty, and the targets it and
/// its entry ability take, in order.
type Play<'a> = (PlayerId, ObjectId, &'a [ObjectId]);

fn ready(actor: PlayerId) -> GameState {
    let mut state = ready_state_for(actor);
    for seat in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..8 {
            put(&mut state, seat, "Forest", Zone::Library);
        }
    }
    crate::flat_v9_history_v1::enable_v1(&mut state);
    state
}

/// Runs `case` for both seats, live and with a reload at every decision.
fn each(case: impl Fn(PlayerId, bool)) {
    for actor in [PlayerId::P0, PlayerId::P1] {
        for reload in [false, true] {
            case(actor, reload);
        }
    }
}

fn add_mana(state: &mut GameState, seat: PlayerId, mana: &[(ManaColor, u8)]) {
    for &(color, amount) in mana {
        state.players[seat.index()].mana_pool[color.pool_index()] += amount;
    }
}

fn link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

fn attach(state: &mut GameState, aura: ObjectId, host: ObjectId) {
    let (aura, host) = (link(state, aura), link(state, host));
    state
        .attach_object_exact(
            aura.object,
            aura.zone_change_count,
            host.object,
            host.zone_change_count,
        )
        .unwrap();
}

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn act(state: &mut GameState, action: Action) {
    engine::issue_and_step_for_test(state, action.clone())
        .unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

fn reloaded(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// Makes each play and lets everything resolve, up to the first priority
/// with an empty stack. With `reload` the game is saved and loaded at each
/// decision outside a payment. Any question except a play's own targets and
/// the order of its triggers fails the test, so the return asks nothing.
fn play(state: &mut GameState, plays: &[Play<'_>], reload: bool) {
    let mut plays = plays.iter();
    let mut next = plays.next();
    let mut targets: Vec<ObjectId> = Vec::new();
    for _ in 0..96 {
        let decision = engine::advance_until_decision(state);
        if reload && state.engine.pending_cast.is_none() {
            *state = reloaded(state);
            let loaded = engine::advance_until_decision(state);
            assert_eq!(loaded, decision, "the loaded game offers the same");
        }
        match decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(!targets.is_empty(), "an unexpected target question");
                let target = Target::Object(targets.remove(0));
                assert!(legal_targets.contains(&target), "{legal_targets:?}");
                act(state, Action::ChooseTarget(target));
            }
            Decision::CastSpellOrPass {
                player,
                castable_spells,
                ..
            } => {
                let due = next.filter(|(seat, _, _)| *seat == player && state.stack.is_empty());
                if let Some(&(_, card, chosen)) = due {
                    assert!(castable_spells.contains(&card), "{castable_spells:?}");
                    targets = chosen.to_vec();
                    next = plays.next();
                    act(state, Action::CastSpell(card));
                } else if next.is_none() && state.stack.is_empty() {
                    return;
                } else {
                    act(state, Action::Pass);
                }
            }
            // Kappa Cannoneer sees the Hole enter as well.
            Decision::OrderTriggers { pending, .. } => {
                act(state, Action::OrderTriggers((0..pending.len()).collect()));
            }
            other => panic!("unexpected question: {other:?}"),
        }
    }
    panic!("the plays never settled");
}

/// Compare each seat's ordered observation and action menu with the same
/// seat after a reload. The other seat sees the game after priority passes.
fn check_input(state: &GameState) {
    let input = |session: &FastActorSessionV1| {
        let decision = decision_v1(session);
        let observation = session.flat_v9_observation_json_v1(decision).unwrap();
        let menu = session.actor_visible_semantics_v9().unwrap();
        let (_, tensor, pairs) = v9_tensors_v1(session).unwrap();
        (decision.acting_player, observation, menu, tensor, pairs)
    };
    let [live, loaded] = [state.clone(), reloaded(state)].map(|state| {
        let mut session = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state);
        let first = decision_v1(&session);
        let before = input(&session);
        let pass = session
            .diagnostic_current_action_semantics()
            .unwrap()
            .iter()
            .position(|row| matches!(row, ActionSemanticV1::Pass { .. }))
            .unwrap();
        session
            .step(first.episode_id, first.step, pass.try_into().unwrap())
            .unwrap();
        assert_ne!(decision_v1(&session).acting_player, first.acting_player);
        [before, input(&session)]
    });
    assert_eq!(live, loaded);
}

#[track_caller]
fn assert_attached(state: &GameState, aura: ObjectId, host: ObjectId) {
    assert_eq!(zone(state, aura), Zone::Battlefield);
    let live = state.objects.get(aura);
    assert_eq!(live.controller, live.owner, "610.3c");
    assert_eq!(live.v4.attached_to, Some(link(state, host)));
    assert_eq!(state.objects.get(host).attachments, [aura]);
}

/// The Aura kept its exile incarnation, and nothing holds it any more.
#[track_caller]
fn assert_stays_in_exile(state: &GameState, aura: ObjectId) {
    assert_eq!(zone(state, aura), Zone::Exile);
    assert!(state.exile.contains(&aura));
    assert_eq!(state.objects.get(aura).v4.exiled_by, None);
    assert!(state
        .engine
        .linked_exile_records
        .iter()
        .all(|record| record.exiled != aura));
}

/// A Portable Hole for `actor` and a Disenchant for the opponent, with the
/// mana for both.
fn hole_and_disenchant(state: &mut GameState, actor: PlayerId) -> (ObjectId, ObjectId) {
    let opponent = actor.opponent();
    let hole = put(state, actor, "Portable Hole", Zone::Hand);
    let disenchant = put(state, opponent, "Disenchant", Zone::Hand);
    add_mana(state, actor, &[(ManaColor::W, 1)]);
    add_mana(state, opponent, &[(ManaColor::W, 2)]);
    (hole, disenchant)
}

/// The opponent's Swift Reconfiguration on `host` goes under a Portable
/// Hole, and the opponent destroys the Hole.
fn swift_returns(state: &mut GameState, actor: PlayerId, host: ObjectId, reload: bool) -> ObjectId {
    let opponent = actor.opponent();
    let swift = put(state, opponent, "Swift Reconfiguration", Zone::Battlefield);
    attach(state, swift, host);
    let (hole, disenchant) = hole_and_disenchant(state, actor);
    play(state, &[(actor, hole, &[swift])], reload);
    assert_eq!(zone(state, swift), Zone::Exile);
    play(state, &[(opponent, disenchant, &[hole])], reload);
    assert_eq!(zone(state, hole), Zone::Graveyard);
    swift
}

/// Today the Aura enters attached to nothing and goes to the graveyard.
#[test]
fn issue1864_a_returned_aura_enters_attached_to_the_only_creature() {
    each(|actor, reload| {
        let mut state = ready(actor);
        let elves = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let swift = swift_returns(&mut state, actor, elves, reload);
        assert_attached(&state, swift, elves);
        check_input(&state);
    });
}

/// The Aura targets nothing as it comes back (303.4f): the opponent's
/// hexproof Bogle is a legal host for an Aura its opponent owns.
#[test]
fn issue1864_a_returned_aura_can_enchant_a_hexproof_creature() {
    each(|actor, reload| {
        let mut state = ready(actor);
        let bogle = put(&mut state, actor, "Slippery Bogle", Zone::Battlefield);
        let swift = swift_returns(&mut state, actor, bogle, reload);
        assert_attached(&state, swift, bogle);
    });
}

/// Ward sees no target either, so the Aura isn't stopped by a cost its
/// owner can't pay.
#[test]
fn issue1864_a_returned_aura_sets_off_no_ward() {
    each(|actor, reload| {
        let mut state = ready(actor);
        let kappa = put(&mut state, actor, "Kappa Cannoneer", Zone::Battlefield);
        let swift = swift_returns(&mut state, actor, kappa, reload);
        assert_attached(&state, swift, kappa);
        check_input(&state);
    });
}

/// With no creature and no Vehicle the Aura stays in exile (303.4g). Today
/// it goes to the graveyard. The network's input still builds: the card
/// names no permanent that exiled it.
#[test]
fn issue1864_a_returned_aura_without_a_host_stays_in_exile() {
    each(|actor, reload| {
        let opponent = actor.opponent();
        let mut state = ready(actor);
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let swift = put(
            &mut state,
            opponent,
            "Swift Reconfiguration",
            Zone::Battlefield,
        );
        attach(&mut state, swift, elves);
        let (hole, disenchant) = hole_and_disenchant(&mut state, actor);
        let swords = put(&mut state, actor, "Swords to Plowshares", Zone::Hand);
        add_mana(&mut state, actor, &[(ManaColor::W, 1)]);
        play(
            &mut state,
            &[(actor, hole, &[swift]), (actor, swords, &[elves])],
            reload,
        );
        let exiled = link(&state, swift);
        play(&mut state, &[(opponent, disenchant, &[hole])], reload);
        assert_stays_in_exile(&state, swift);
        assert_eq!(link(&state, swift), exiled, "it never moved");
        check_input(&state);
    });
}

/// The opponent's `name` on their `host` goes under a Portable Hole, and they
/// destroy the Hole. With `host_leaves` the host is gone by then. Returns the
/// Aura and its host.
fn aura_returns(
    actor: PlayerId,
    reload: bool,
    [name, host]: [&str; 2],
    color: Option<ManaColor>,
    host_leaves: bool,
) -> (GameState, ObjectId, ObjectId) {
    let opponent = actor.opponent();
    let mut state = ready(actor);
    let host = put(&mut state, opponent, host, Zone::Battlefield);
    let aura = put(&mut state, opponent, name, Zone::Battlefield);
    attach(&mut state, aura, host);
    state.objects.get_mut(aura).v4.chosen_color = color;
    let (hole, disenchant) = hole_and_disenchant(&mut state, actor);
    play(&mut state, &[(actor, hole, &[aura])], reload);
    assert_eq!(zone(&state, aura), Zone::Exile);
    if host_leaves {
        let leaves = crate::event::ProposedEvent::zone_change(host, Zone::Graveyard);
        crate::event::propose_and_commit(&mut state, leaves);
    }
    play(&mut state, &[(opponent, disenchant, &[hole])], reload);
    assert_eq!(zone(&state, hole), Zone::Graveyard);
    (state, aura, host)
}

/// The Auras whose owner chooses a color as they enter, and what they enchant.
const WITH_A_COLOR: [[&str; 2]; 2] = [
    ["Utopia Sprawl", "Forest"],
    ["Benevolent Blessing", "Llanowar Elves"],
];

/// Nobody is asked for the color yet. An Aura that stayed without one would do
/// nothing for the rest of the game, so it goes to the graveyard as before.
#[test]
fn issue1864_a_returned_aura_that_needs_a_color_is_unchanged() {
    for names in WITH_A_COLOR {
        each(|actor, reload| {
            let red = Some(ManaColor::R);
            let (state, aura, host) = aura_returns(actor, reload, names, red, false);
            assert_eq!(zone(&state, aura), Zone::Graveyard, "{names:?}");
            assert_eq!(zone(&state, host), Zone::Battlefield);
            assert!(state.objects.get(host).attachments.is_empty());
            check_input(&state);
        });
    }
}

/// With nothing to enchant there is no color to choose either, and the card
/// stays in exile (303.4g).
#[test]
fn issue1864_a_returned_aura_that_needs_a_color_stays_in_exile_without_a_host() {
    for names in WITH_A_COLOR {
        each(|actor, reload| {
            let red = Some(ManaColor::R);
            let (state, aura, _) = aura_returns(actor, reload, names, red, true);
            assert_stays_in_exile(&state, aura);
        });
    }
}

/// Auras that ask for nothing come back attached, on a land too.
#[test]
fn issue1864_a_returned_aura_without_a_choice_comes_back_attached() {
    for names in [["Rancor", "Llanowar Elves"], ["Wild Growth", "Forest"]] {
        each(|actor, reload| {
            let (state, aura, host) = aura_returns(actor, reload, names, None, false);
            assert_attached(&state, aura, host);
            check_input(&state);
        });
    }
}

/// Two creatures leave a choice that this part doesn't ask yet, so the
/// result stays as it was.
#[test]
fn issue1864_a_returned_aura_with_two_hosts_is_unchanged() {
    each(|actor, reload| {
        let mut state = ready(actor);
        let opponent = actor.opponent();
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let swift = swift_returns(&mut state, actor, elves, reload);
        assert_eq!(zone(&state, swift), Zone::Graveyard);
        assert!(state.objects.get(elves).attachments.is_empty());
    });
}

/// Animate Dead enchants a creature card in a graveyard until its entry
/// ability returns the card.
fn animate_dead_returns(actor: PlayerId, reload: bool, in_graveyard: bool) {
    let opponent = actor.opponent();
    let mut state = ready(opponent);
    let animate = put(&mut state, opponent, "Animate Dead", Zone::Hand);
    let elves = put(&mut state, actor, "Llanowar Elves", Zone::Graveyard);
    add_mana(&mut state, opponent, &[(ManaColor::B, 2)]);
    play(&mut state, &[(opponent, animate, &[elves])], reload);
    assert_attached(&state, animate, elves);
    assert_eq!(state.objects.get(elves).controller, opponent);

    advance_to_next_main_for(&mut state, actor);
    let (hole, disenchant) = hole_and_disenchant(&mut state, actor);
    play(&mut state, &[(actor, hole, &[animate])], reload);
    assert_eq!(zone(&state, animate), Zone::Exile);
    // The leave trigger sacrifices the Elves before the Hole is destroyed.
    assert!(state.engine.event_history.iter().any(|event| {
        matches!(event, CommittedEvent::Sacrificed { object, controller_before, .. }
            if *object == elves && *controller_before == opponent)
    }));
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    assert_eq!(state.players[actor.index()].graveyard, [elves]);
    if !in_graveyard {
        let exile = crate::event::ProposedEvent::zone_change(elves, Zone::Exile);
        crate::event::propose_and_commit(&mut state, exile);
        assert_eq!(zone(&state, elves), Zone::Exile);
    }
    play(&mut state, &[(opponent, disenchant, &[hole])], reload);
    assert_eq!(zone(&state, hole), Zone::Graveyard);
    if in_graveyard {
        assert_attached(&state, animate, elves);
        assert_eq!(state.objects.get(elves).controller, opponent);
    } else {
        assert_stays_in_exile(&state, animate);
        assert_eq!(zone(&state, elves), Zone::Exile);
    }
    check_input(&state);
}

/// Today Animate Dead goes to the graveyard and the creature card stays.
#[test]
fn issue1864_a_returned_animate_dead_returns_the_only_creature_card() {
    each(|actor, reload| animate_dead_returns(actor, reload, true));
}

/// Exiling the sacrificed Elves leaves no creature card for Animate Dead.
#[test]
fn issue1864_a_returned_animate_dead_without_a_creature_card_stays_in_exile() {
    each(|actor, reload| animate_dead_returns(actor, reload, false));
}

/// Temporary Lockdown returns its cards at the same time, so the Elves that
/// come back with the Aura are no host for it, in whichever order the two
/// return. A creature that never left is one.
fn lockdown_returns(actor: PlayerId, reload: bool, aura_first: bool, other_host: bool) {
    let opponent = actor.opponent();
    let mut state = ready(actor);
    let [elves, swift] = if aura_first {
        let swift = put(
            &mut state,
            opponent,
            "Swift Reconfiguration",
            Zone::Battlefield,
        );
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        [elves, swift]
    } else {
        ["Llanowar Elves", "Swift Reconfiguration"]
            .map(|name| put(&mut state, opponent, name, Zone::Battlefield))
    };
    attach(&mut state, swift, elves);
    let angler = other_host.then(|| put(&mut state, actor, "Gurmag Angler", Zone::Battlefield));
    let lockdown = put(&mut state, actor, "Temporary Lockdown", Zone::Hand);
    let disenchant = put(&mut state, opponent, "Disenchant", Zone::Hand);
    add_mana(&mut state, actor, &[(ManaColor::W, 3)]);
    add_mana(&mut state, opponent, &[(ManaColor::W, 2)]);
    play(&mut state, &[(actor, lockdown, &[])], reload);
    assert_eq!(zone(&state, elves), Zone::Exile);
    assert_eq!(zone(&state, swift), Zone::Exile);
    play(&mut state, &[(opponent, disenchant, &[lockdown])], reload);
    assert_eq!(zone(&state, elves), Zone::Battlefield);
    assert!(state.objects.get(elves).attachments.is_empty());
    match angler {
        Some(angler) => assert_attached(&state, swift, angler),
        None => assert_stays_in_exile(&state, swift),
    }
}

#[test]
fn issue1864_a_card_that_returns_with_the_aura_is_no_host() {
    for (aura_first, other_host) in [(false, false), (true, false), (false, true), (true, true)] {
        each(|actor, reload| lockdown_returns(actor, reload, aura_first, other_host));
    }
}

/// Upheaval returns two exiling permanents and a creature to their owners'
/// hands at once. The Aura under one is not attached to the creature that
/// is about to leave, nor to the one that comes back with it.
#[test]
fn issue1864_two_exiling_permanents_that_leave_together_keep_the_aura_apart() {
    for binding_first in [false, true] {
        each(|actor, reload| {
            let opponent = actor.opponent();
            let mut state = ready(actor);
            let host = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
            let angler = put(&mut state, opponent, "Gurmag Angler", Zone::Battlefield);
            let swift = put(
                &mut state,
                opponent,
                "Swift Reconfiguration",
                Zone::Battlefield,
            );
            attach(&mut state, swift, host);
            let hole = put(&mut state, actor, "Portable Hole", Zone::Hand);
            let binding = put(&mut state, actor, "Leyline Binding", Zone::Hand);
            let upheaval = put(&mut state, actor, "Upheaval", Zone::Hand);
            add_mana(&mut state, actor, &[(ManaColor::W, 7)]);
            let mut exiles: [Play<'_>; 2] = [(actor, hole, &[swift]), (actor, binding, &[angler])];
            if binding_first {
                exiles.reverse();
            }
            play(&mut state, &exiles, reload);
            assert_eq!(zone(&state, swift), Zone::Exile);
            assert_eq!(zone(&state, angler), Zone::Exile);
            // Reserve both blue mana until Binding's generic cost is paid.
            add_mana(&mut state, actor, &[(ManaColor::U, 6)]);
            play(&mut state, &[(actor, upheaval, &[])], reload);
            for card in [hole, binding, host] {
                assert_eq!(zone(&state, card), Zone::Hand);
            }
            assert_eq!(zone(&state, angler), Zone::Battlefield);
            assert!(state.objects.get(angler).attachments.is_empty());
            assert_stays_in_exile(&state, swift);
        });
    }
}

/// Akroma's Vengeance destroys the Hole and a creature at once. The creature
/// card is in the graveyard when Animate Dead comes back, whichever of the
/// two the batch moves first.
#[test]
fn issue1864_animate_dead_returns_a_creature_that_died_with_the_hole() {
    for creature_first in [false, true] {
        each(|actor, reload| {
            let opponent = actor.opponent();
            let mut state = ready(actor);
            let animate = put(&mut state, opponent, "Animate Dead", Zone::Battlefield);
            let enchanted = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
            attach(&mut state, animate, enchanted);
            let hole = put(&mut state, actor, "Portable Hole", Zone::Hand);
            let swords = put(&mut state, actor, "Swords to Plowshares", Zone::Hand);
            let vengeance = put(&mut state, actor, "Akroma's Vengeance", Zone::Hand);
            add_mana(&mut state, actor, &[(ManaColor::W, 8)]);
            // The batch follows the battlefield lists: the Angler stands
            // before the Hole in its controller's, or after it.
            let before =
                creature_first.then(|| put(&mut state, actor, "Gurmag Angler", Zone::Battlefield));
            play(
                &mut state,
                &[(actor, hole, &[animate]), (actor, swords, &[enchanted])],
                reload,
            );
            let angler = before
                .unwrap_or_else(|| put(&mut state, actor, "Gurmag Angler", Zone::Battlefield));
            play(&mut state, &[(actor, vengeance, &[])], reload);
            assert_eq!(zone(&state, hole), Zone::Graveyard);
            assert_attached(&state, animate, angler);
            assert_eq!(state.objects.get(angler).controller, opponent);
        });
    }
}

/// A creature comes back as before.
#[test]
fn issue1864_a_creature_under_a_portable_hole_returns_as_before() {
    each(|actor, reload| {
        let opponent = actor.opponent();
        let mut state = ready(actor);
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
        let (hole, disenchant) = hole_and_disenchant(&mut state, actor);
        play(&mut state, &[(actor, hole, &[elves])], reload);
        assert_eq!(zone(&state, elves), Zone::Exile);
        play(&mut state, &[(opponent, disenchant, &[hole])], reload);
        assert_eq!(zone(&state, elves), Zone::Battlefield);
        assert_eq!(state.objects.get(elves).controller, opponent);
        assert!(state.engine.linked_exile_records.is_empty());
        check_input(&state);
    });
}
