//! Issue #1735: Subterranean Schooner. "Whenever Subterranean Schooner
//! attacks, target creature that crewed it this turn explores. Crew 1."
#![cfg(feature = "standard-magezero-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision, UnsupportedMechanic};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::state::{
    GameObject, GameState, ObjectStateV4, StackTargetContractV4, Step, Target, Zone,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const SCHOONER: &str = "Subterranean Schooner";
/// A 1/1 artifact creature: exactly enough for Crew 1.
const CREW: &str = "Gingerbrute";

/// `player`'s first main phase, both libraries full of `library` cards.
fn game(player: PlayerId, library: &str) -> GameState {
    let card = card_id_by_name(library).unwrap();
    let mut state = GameState::new_from_libraries(
        &[card; 20],
        &[card; 20],
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x1735,
    );
    state.active_player = player;
    state.priority_player = player;
    state.step = Step::Main1;
    state
}

/// Puts `name` into `player`'s hand.
fn hold(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let card_def = card_id_by_name(name).unwrap_or_else(|| panic!("{name}"));
    let object = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[card_def as usize].object_name.into(),
        owner: player,
        controller: player,
        zone: Zone::Hand,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Default::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    state.players[player.index()].hand.push(object);
    object
}

/// Puts `name` onto the battlefield, ready to attack.
fn put(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let object = hold(state, player, name);
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Battlefield));
    state.objects.get_mut(object).summoning_sick = false;
    object
}

/// Exiles `object` and returns it: a new object, which has just entered.
fn blink(state: &mut GameState, object: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Exile));
    event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Battlefield));
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(!matches!(decision, Decision::Halted { .. }), "{decision:?}");
    decision
}

fn act(state: &mut GameState, action: Action) {
    crate::issue_v1::step(state, action.clone()).unwrap_or_else(|err| panic!("{action:?}: {err}"));
}

/// Saves and loads the game when `saved`.
fn reload(state: &mut GameState, saved: bool) {
    if saved {
        *state = serde_json::from_str(&serde_json::to_string(state).unwrap()).unwrap();
    }
}

/// Crews `vehicle` by tapping exactly `members`, and lets it resolve.
fn crew(state: &mut GameState, vehicle: ObjectId, members: &[ObjectId]) {
    act(state, Action::ActivateAbility(vehicle, 0));
    for &member in members {
        act(state, Action::ChooseEffectTarget(Target::Object(member)));
    }
    act(state, Action::FinishEffectSelection);
    loop {
        match next(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => panic!("unexpected decision while crewing: {other:?}"),
        }
    }
    for &member in members {
        assert!(state.objects.get(member).tapped);
    }
}

/// Moves to combat and attacks with exactly `attackers`.
fn attack(state: &mut GameState, attackers: &[ObjectId]) {
    loop {
        match next(state) {
            Decision::DeclareAttackers { eligible, .. } => {
                assert!(attackers.iter().all(|attacker| eligible.contains(attacker)));
                act(state, Action::DeclareAttackers(attackers.to_vec()));
                return;
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => panic!("unexpected decision before attacks: {other:?}"),
        }
    }
}

/// The attack trigger's question: its controller, the Vehicle and the menu.
fn target_choice(state: &mut GameState) -> (PlayerId, ObjectId, Vec<Target>) {
    match next(state) {
        Decision::ChooseTargets {
            player,
            spell,
            remaining: 1,
            legal_targets,
            can_finish: false,
        } => (player, spell, legal_targets),
        other => panic!("expected the Schooner's target choice, got {other:?}"),
    }
}

/// Passes until the stack is empty, answering an explore's graveyard question
/// with `option`. Returns how many such questions were asked.
fn resolve_stack(state: &mut GameState, option: u16) -> usize {
    let mut asked = 0;
    loop {
        match next(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return asked,
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            Decision::ChooseEffectOption {
                option_count: 2, ..
            } => {
                asked += 1;
                act(state, Action::ChooseEffectOption(option));
            }
            other => panic!("unexpected decision: {other:?}"),
        }
    }
}

/// Declares no blockers and stops after combat damage.
fn finish_combat(state: &mut GameState) {
    loop {
        match next(state) {
            Decision::DeclareBlockers { .. } => act(state, Action::DeclareBlockers(Vec::new())),
            Decision::CastSpellOrPass { .. }
                if matches!(state.step, Step::EndCombat | Step::Main2) =>
            {
                return
            }
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            other => panic!("unexpected decision in combat: {other:?}"),
        }
    }
}

/// Crews, attacks, targets the crew, explores and deals damage. `option` is
/// the answer for a nonland card; `None` expects a land and no question.
/// With `saved`, the game is saved and loaded five times before the creature
/// explores: after crewing, after attacking, at the target choice, once the
/// target is chosen and with the trigger on the stack.
fn attack_and_explore(
    player: PlayerId,
    library: &str,
    option: Option<u16>,
    saved: bool,
) -> GameState {
    let mut state = game(player, library);
    let schooner = put(&mut state, player, SCHOONER);
    let member = put(&mut state, player, CREW);
    let idle = put(&mut state, player, CREW);
    let theirs = put(&mut state, player.opponent(), CREW);
    let top = state.players[player.index()].library[0];

    crew(&mut state, schooner, &[member]);
    reload(&mut state, saved);
    attack(&mut state, &[schooner]);
    reload(&mut state, saved);
    // Neither the creature that stayed idle nor the opponent's is offered.
    assert_eq!(
        target_choice(&mut state),
        (player, schooner, vec![Target::Object(member)])
    );
    reload(&mut state, saved);
    for wrong in [idle, theirs, schooner] {
        let mut refused = state.clone();
        let answer = Action::ChooseTarget(Target::Object(wrong));
        assert!(crate::issue_v1::step(&mut refused, answer).is_err());
    }
    act(&mut state, Action::ChooseTarget(Target::Object(member)));
    // The target is chosen, but the trigger isn't on the stack yet. This is
    // where the game used to stop.
    assert_eq!(
        state.engine.pending_triggers[0].targets,
        vec![Target::Object(member)]
    );
    reload(&mut state, saved);
    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].targets, vec![Target::Object(member)]);
    reload(&mut state, saved);

    let asked = resolve_stack(&mut state, option.unwrap_or(0));
    assert_eq!(asked, usize::from(option.is_some()));
    let (zone, counters) = match option {
        None => (Zone::Hand, 0),
        Some(0) => (Zone::Library, 1),
        Some(_) => (Zone::Graveyard, 1),
    };
    assert_eq!(state.objects.get(top).zone, zone);
    if zone == Zone::Library {
        assert_eq!(state.players[player.index()].library[0], top);
    }
    assert_eq!(
        state.objects.get(member).counters.plus1_plus1,
        counters,
        "the crew explored, once"
    );
    for other in [idle, theirs, schooner] {
        assert_eq!(state.objects.get(other).counters.plus1_plus1, 0);
    }

    finish_combat(&mut state);
    assert_eq!(state.players[player.opponent().index()].life, 17);
    state
}

#[test]
fn issue1735_the_creature_that_crewed_the_schooner_explores_in_both_seats() {
    for player in [P0, P1] {
        for (library, option) in [("Island", None), (CREW, Some(0)), (CREW, Some(1))] {
            let live = attack_and_explore(player, library, option, false);
            let loaded = attack_and_explore(player, library, option, true);
            assert_eq!(live, loaded, "{player:?} {library} {option:?}");
        }
    }
}

/// Two Schooners attack together: each trigger offers only its own crew.
#[test]
fn issue1735_a_creature_that_crewed_another_vehicle_is_not_offered() {
    for player in [P0, P1] {
        let mut state = game(player, "Island");
        let ships = [
            put(&mut state, player, SCHOONER),
            put(&mut state, player, SCHOONER),
        ];
        let members = [put(&mut state, player, CREW), put(&mut state, player, CREW)];
        let top = state.players[player.index()].library[..2].to_vec();
        for (&ship, &member) in ships.iter().zip(&members) {
            crew(&mut state, ship, &[member]);
        }
        attack(&mut state, &ships);
        match next(&mut state) {
            Decision::OrderTriggers { pending, .. } => {
                assert_eq!(pending.len(), 2);
                act(&mut state, Action::OrderTriggers(vec![0, 1]));
            }
            other => panic!("expected the two attack triggers, got {other:?}"),
        }
        let mut asked = Vec::new();
        for _ in 0..2 {
            let (chooser, ship, legal) = target_choice(&mut state);
            let index = ships.iter().position(|&id| id == ship).unwrap();
            assert_eq!(chooser, player);
            assert_eq!(legal, vec![Target::Object(members[index])]);
            let mut refused = state.clone();
            let wrong = Target::Object(members[1 - index]);
            assert!(crate::issue_v1::step(&mut refused, Action::ChooseTarget(wrong)).is_err());
            let right = Target::Object(members[index]);
            act(&mut state, Action::ChooseTarget(right));
            asked.push(index);
        }
        asked.sort_unstable();
        assert_eq!(asked, vec![0, 1]);
        assert_eq!(resolve_stack(&mut state, 0), 0);
        for card in top {
            assert_eq!(state.objects.get(card).zone, Zone::Hand);
        }
        finish_combat(&mut state);
        assert_eq!(state.players[player.opponent().index()].life, 14);
    }
}

/// A creature that left and came back is a new object (400.7): it didn't crew.
/// Without a legal target the trigger is removed (603.3d) and combat goes on.
#[test]
fn issue1735_a_creature_that_left_after_crewing_is_not_offered() {
    for player in [P0, P1] {
        for another_crewed in [true, false] {
            let mut state = game(player, "Island");
            let schooner = put(&mut state, player, SCHOONER);
            let first = put(&mut state, player, CREW);
            let second = put(&mut state, player, CREW);
            let top = state.players[player.index()].library[0];
            if another_crewed {
                crew(&mut state, schooner, &[first, second]);
            } else {
                crew(&mut state, schooner, &[first]);
            }
            blink(&mut state, first);
            attack(&mut state, &[schooner]);
            if another_crewed {
                assert_eq!(
                    target_choice(&mut state),
                    (player, schooner, vec![Target::Object(second)])
                );
                act(&mut state, Action::ChooseTarget(Target::Object(second)));
                assert_eq!(resolve_stack(&mut state, 0), 0);
                assert_eq!(state.objects.get(top).zone, Zone::Hand);
            } else {
                assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
                assert!(state.stack.is_empty());
                assert!(state.engine.pending_triggers.is_empty());
                assert_eq!(state.objects.get(top).zone, Zone::Library);
            }
            finish_combat(&mut state);
            assert_eq!(state.players[player.opponent().index()].life, 17);
        }
    }
}

/// A Schooner that left and came back must be crewed again, and only the new
/// crew crewed the new object. It needs haste to attack in that turn (302.6),
/// here from Lightning Greaves, a card of the Eternal catalog.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1735_a_schooner_that_returned_offers_only_its_new_crew() {
    for player in [P0, P1] {
        let mut state = game(player, "Island");
        let schooner = put(&mut state, player, SCHOONER);
        let greaves = put(&mut state, player, "Lightning Greaves");
        let before = put(&mut state, player, CREW);
        let after = put(&mut state, player, CREW);
        let top = state.players[player.index()].library[0];
        crew(&mut state, schooner, &[before]);
        blink(&mut state, schooner);
        crew(&mut state, schooner, &[after]);
        // Equip {0}.
        next(&mut state);
        act(&mut state, Action::ActivateAbility(greaves, 0));
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(schooner)));
                act(&mut state, Action::ChooseTarget(Target::Object(schooner)));
            }
            other => panic!("expected the Greaves' target choice, got {other:?}"),
        }
        assert_eq!(resolve_stack(&mut state, 0), 0);
        attack(&mut state, &[schooner]);
        assert_eq!(
            target_choice(&mut state),
            (player, schooner, vec![Target::Object(after)])
        );
        act(&mut state, Action::ChooseTarget(Target::Object(after)));
        assert_eq!(resolve_stack(&mut state, 0), 0);
        assert_eq!(state.objects.get(top).zone, Zone::Hand);
    }
}

/// With the trigger on the stack: it resolves without its Vehicle (113.7a),
/// and does nothing once its target is a new object (400.7, 608.2b).
#[test]
fn issue1735_leaving_in_response_keeps_or_stops_the_explore() {
    for player in [P0, P1] {
        for vehicle_leaves in [true, false] {
            let mut state = game(player, "Island");
            let schooner = put(&mut state, player, SCHOONER);
            let member = put(&mut state, player, CREW);
            let top = state.players[player.index()].library[0];
            crew(&mut state, schooner, &[member]);
            attack(&mut state, &[schooner]);
            target_choice(&mut state);
            act(&mut state, Action::ChooseTarget(Target::Object(member)));
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            assert_eq!(state.stack.len(), 1);
            blink(&mut state, if vehicle_leaves { schooner } else { member });
            assert_eq!(resolve_stack(&mut state, 0), 0);
            let zone = if vehicle_leaves {
                Zone::Hand
            } else {
                Zone::Library
            };
            assert_eq!(state.objects.get(top).zone, zone);
        }
    }
}

/// A saved game whose chosen target was changed to a creature that didn't
/// crew the Schooner is still refused.
#[test]
fn issue1735_a_saved_target_that_did_not_crew_is_still_refused() {
    let mut state = game(P0, "Island");
    let schooner = put(&mut state, P0, SCHOONER);
    let member = put(&mut state, P0, CREW);
    let idle = put(&mut state, P0, CREW);
    crew(&mut state, schooner, &[member]);
    attack(&mut state, &[schooner]);
    target_choice(&mut state);
    act(&mut state, Action::ChooseTarget(Target::Object(member)));
    let pending = &mut state.engine.pending_triggers[0];
    pending.targets[0] = Target::Object(idle);
    let StackTargetContractV4::Object { object, .. } = &mut pending.target_contracts[0] else {
        panic!("a creature target");
    };
    *object = idle;
    reload(&mut state, true);
    let decision = engine::advance_until_decision(&mut state);
    assert!(
        matches!(
            decision,
            Decision::Halted {
                mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                source,
            } if source == schooner
        ),
        "{decision:?}"
    );
}

/// Passes until the stack is empty or an explore asks its graveyard question.
/// Returns who is asked.
fn explore_question(state: &mut GameState) -> Option<PlayerId> {
    loop {
        match next(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return None,
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            Decision::ChooseEffectOption {
                player,
                option_count: 2,
                ..
            } => return Some(player),
            other => panic!("unexpected decision: {other:?}"),
        }
    }
}

/// Gives the opponent's permanent `object` to `player`.
fn hand_over(state: &mut GameState, object: ObjectId, player: PlayerId) {
    let before = &mut state.players[player.opponent().index()].battlefield;
    before.retain(|&id| id != object);
    state.players[player.index()].battlefield.push(object);
    state.objects.get_mut(object).controller = player;
}

/// An older version asked the player whose trigger it was, even when the
/// opponent had taken the creature. It could do so for a Cenote Scout: the
/// Schooner's trigger never got that far. That question stays theirs, about
/// the card already revealed, and isn't asked again.
#[test]
fn issue1735_an_older_save_with_the_question_open_keeps_its_player() {
    for player in [P0, P1] {
        for (option, zone) in [(0, Zone::Library), (1, Zone::Graveyard)] {
            let opponent = player.opponent();
            let mut state = game(player, CREW);
            let scout = put(&mut state, player, "Cenote Scout");
            let tops = [player, opponent].map(|seat| state.players[seat.index()].library[0]);
            assert_eq!(explore_question(&mut state), Some(player));
            // As the older version left it: the creature is the opponent's.
            hand_over(&mut state, scout, opponent);
            reload(&mut state, true);
            assert_eq!(explore_question(&mut state), Some(player));
            act(&mut state, Action::ChooseEffectOption(option));
            assert_eq!(explore_question(&mut state), None);
            assert_eq!(state.objects.get(tops[0]).zone, zone);
            assert_eq!(state.objects.get(tops[1]).zone, Zone::Library);
            assert_eq!(state.objects.get(scout).counters.plus1_plus1, 1);
        }
    }
}

/// The cards used here are in the Eternal catalog only.
#[cfg(feature = "eternal-fixtures")]
mod stolen_explorer {
    use super::*;
    use mtg_kernel::mana::ManaColor;

    /// Nobody has seen a card of either library.
    fn assert_nothing_revealed(state: &GameState, what: &str) {
        for seat in [P0, P1] {
            for library in [P0, P1] {
                assert!(
                    state.known_library_cards(seat, library).is_empty(),
                    "{what}"
                );
            }
        }
    }

    /// `player` activates the first ability of `source`, which waits on the
    /// stack with `target`.
    fn activate(state: &mut GameState, player: PlayerId, source: ObjectId, target: ObjectId) {
        next(state);
        act(state, Action::ActivateAbility(source, 0));
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(target)));
                act(state, Action::ChooseTarget(Target::Object(target)));
            }
            other => panic!("expected the ability's target choice, got {other:?}"),
        }
        assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.stack[0].controller, player);
    }

    /// A permanent that `owner` got on an earlier turn: it doesn't enter now.
    fn earlier(state: &mut GameState, owner: PlayerId, name: &str) -> ObjectId {
        let object = hold(state, owner, name);
        let seat = &mut state.players[owner.index()];
        assert_eq!(seat.hand.pop(), Some(object));
        seat.battlefield.push(object);
        state.objects.get_mut(object).zone = Zone::Battlefield;
        object
    }

    /// Fills `player`'s mana pool with exactly `blue` {U} and `generic` {C}.
    fn mana(state: &mut GameState, player: PlayerId, blue: u8, generic: u8) {
        let pool = &mut state.players[player.index()].mana_pool;
        pool[ManaColor::U.pool_index()] = blue;
        pool[ManaColor::C.pool_index()] = generic;
    }

    /// Crews and attacks with a Schooner, and puts its trigger on the stack with
    /// the crew as its target. Returns the game and the crew.
    fn explore_on_the_stack(player: PlayerId, library: &str) -> (GameState, ObjectId) {
        let mut state = game(player, library);
        let schooner = put(&mut state, player, SCHOONER);
        let member = put(&mut state, player, CREW);
        crew(&mut state, schooner, &[member]);
        attack(&mut state, &[schooner]);
        target_choice(&mut state);
        act(&mut state, Action::ChooseTarget(Target::Object(member)));
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        assert_eq!(state.stack.len(), 1);
        (state, member)
    }

    /// With one trigger on the stack, `player` passes and the opponent takes
    /// `explorer` with Dominate for X = 1.
    fn dominate(state: &mut GameState, player: PlayerId, explorer: ObjectId, saved: bool) {
        let thief = player.opponent();
        assert_eq!(state.stack.len(), 1);
        act(state, Action::Pass);
        assert!(matches!(next(state), Decision::CastSpellOrPass { player, .. } if player == thief));
        let spell = hold(state, thief, "Dominate");
        mana(state, thief, 2, 2);
        next(state);
        act(state, Action::CastSpell(spell));
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(explorer)));
                act(state, Action::ChooseTarget(Target::Object(explorer)));
            }
            other => panic!("expected Dominate's target choice, got {other:?}"),
        }
        assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
        assert_eq!(state.stack.len(), 2);
        reload(state, saved);
        loop {
            assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
            if state.stack.len() == 1 {
                break;
            }
            act(state, Action::Pass);
        }
        assert_eq!(state.objects.get(explorer).controller, thief);
        reload(state, saved);
    }

    /// The game with an explore trigger on the stack: a Schooner's, whose crew
    /// explores, or that of a Cenote Scout that has just entered.
    fn trigger_on_the_stack(
        player: PlayerId,
        by_schooner: bool,
        library: &str,
    ) -> (GameState, ObjectId) {
        if by_schooner {
            return explore_on_the_stack(player, library);
        }
        let mut state = game(player, library);
        let scout = put(&mut state, player, "Cenote Scout");
        assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
        (state, scout)
    }

    fn check(by_schooner: bool) {
        for player in [P0, P1] {
            for (library, option, zone) in [
                ("Island", None, Zone::Hand),
                (CREW, Some(0), Zone::Library),
                (CREW, Some(1), Zone::Graveyard),
            ] {
                for saved in [false, true] {
                    let what = format!("{player:?} {library} {option:?} saved: {saved}");
                    let thief = player.opponent();
                    let (mut state, explorer) = trigger_on_the_stack(player, by_schooner, library);
                    let own = state.players[player.index()].library[0];
                    let theirs = state.players[thief.index()].library[0];
                    dominate(&mut state, player, explorer, saved);

                    assert_eq!(
                        explore_question(&mut state),
                        option.map(|_| thief),
                        "{what}"
                    );
                    if let Some(option) = option {
                        // Both players have seen the new controller's top
                        // card, and nobody has seen the other library.
                        for seat in [P0, P1] {
                            let known = state.known_library_cards(seat, thief);
                            assert_eq!(known.len(), 1, "{what}");
                            assert_eq!(known[0].object, theirs, "{what}");
                            assert!(state.known_library_cards(seat, player).is_empty());
                        }
                        reload(&mut state, saved);
                        assert_eq!(explore_question(&mut state), Some(thief), "{what}");
                        act(&mut state, Action::ChooseEffectOption(option));
                        assert_eq!(explore_question(&mut state), None, "{what}");
                    }
                    assert_eq!(state.objects.get(theirs).zone, zone, "{what}");
                    assert_eq!(state.objects.get(own).zone, Zone::Library, "{what}");
                    assert_eq!(state.players[player.index()].library[0], own, "{what}");
                    let live = state.objects.get(explorer);
                    assert_eq!(live.controller, thief, "{what}");
                    let counters = i32::from(option.is_some());
                    assert_eq!(live.counters.plus1_plus1, counters, "{what}");
                }
            }
        }
    }

    /// The opponent takes the crew in response. That creature's controller
    /// explores (701.44a): their top card, their choice, their hand.
    #[test]
    fn issue1735_a_stolen_crew_member_explores_for_its_new_controller() {
        check(true);
    }

    /// The same for a creature with its own explore trigger.
    #[test]
    fn issue1735_a_stolen_cenote_scout_explores_for_its_new_controller() {
        check(false);
    }

    /// Exiles all but the top `left` cards of `player`'s library.
    fn cut_library(state: &mut GameState, player: PlayerId, left: usize) {
        for card in state.players[player.index()].library[left..].to_vec() {
            event::propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Exile));
        }
        assert_eq!(state.players[player.index()].library.len(), left);
    }

    /// With an empty library no land is revealed, so the creature gets its
    /// counter (609.3, 701.44a). There is no card to reveal or to ask about. A
    /// creature that has left gets nothing (#1772).
    #[test]
    fn issue1735_an_empty_library_still_gives_the_counter() {
        for player in [P0, P1] {
            for by in [SCHOONER, "Cenote Scout", "Map Token"] {
                for creature_left in [false, true] {
                    for saved in [false, true] {
                        let what = format!("{player:?} {by} left: {creature_left} saved: {saved}");
                        let (mut state, explorer) = if by == "Map Token" {
                            let mut state = game(player, "Island");
                            let map = earlier(&mut state, player, by);
                            let explorer = put(&mut state, player, CREW);
                            mana(&mut state, player, 0, 1);
                            activate(&mut state, player, map, explorer);
                            (state, explorer)
                        } else {
                            trigger_on_the_stack(player, by == SCHOONER, "Island")
                        };
                        assert_eq!(state.stack.len(), 1, "{what}");
                        cut_library(&mut state, player, 0);
                        if creature_left {
                            let gone = ProposedEvent::zone_change(explorer, Zone::Graveyard);
                            event::propose_and_commit(&mut state, gone);
                        }
                        reload(&mut state, saved);
                        assert_eq!(explore_question(&mut state), None, "{what}");
                        assert_nothing_revealed(&state, &what);
                        let counters = i32::from(!creature_left);
                        let live = state.objects.get(explorer);
                        assert_eq!(live.counters.plus1_plus1, counters, "{what}");
                        // The other library was not touched.
                        let theirs = &state.players[player.opponent().index()].library;
                        assert_eq!(theirs.len(), 20, "{what}");
                    }
                }
            }
        }
    }

    /// The opponent, whose library is empty, takes the creature. It explores
    /// for them: it gets the counter (609.3, 701.44a), nobody is asked, and
    /// the first player's top card stays unseen.
    #[test]
    fn issue1735_a_stolen_explorer_gets_its_counter_with_an_empty_library() {
        for player in [P0, P1] {
            for by_schooner in [false, true] {
                for saved in [false, true] {
                    let what = format!("{player:?} by Schooner: {by_schooner} saved: {saved}");
                    let opponent = player.opponent();
                    let (mut state, explorer) = trigger_on_the_stack(player, by_schooner, CREW);
                    let own = state.players[player.index()].library[0];
                    cut_library(&mut state, opponent, 0);
                    dominate(&mut state, player, explorer, saved);
                    assert_eq!(explore_question(&mut state), None, "{what}");
                    assert_nothing_revealed(&state, &what);
                    assert_eq!(state.objects.get(own).zone, Zone::Library, "{what}");
                    let live = state.objects.get(explorer);
                    assert_eq!(live.controller, opponent, "{what}");
                    assert_eq!(live.counters.plus1_plus1, 1, "{what}");
                }
            }
        }
    }

    /// Dominate takes a Cenote Scout while its trigger waits. With no card in
    /// the new controller's library it gets its counter. The controls have one
    /// card there: a nonland card gives the counter and that player's
    /// question, a land goes to their hand and gives no counter (701.44a).
    #[test]
    fn issue1772_a_cenote_scout_under_dominate_keeps_its_counter_with_an_empty_library() {
        for player in [P0, P1] {
            for (library, left, asks, counters) in [
                (CREW, 0, false, 1),
                (CREW, 1, true, 1),
                ("Island", 1, false, 0),
            ] {
                for saved in [false, true] {
                    let what = format!("{player:?} {library} left: {left} saved: {saved}");
                    let thief = player.opponent();
                    let (mut state, scout) = trigger_on_the_stack(player, false, library);
                    let own = state.players[player.index()].library.clone();
                    cut_library(&mut state, thief, left);
                    let theirs = state.players[thief.index()].library.first().copied();
                    dominate(&mut state, player, scout, saved);

                    let asked = explore_question(&mut state);
                    assert_eq!(asked, asks.then_some(thief), "{what}");
                    if asks {
                        reload(&mut state, saved);
                        assert_eq!(explore_question(&mut state), Some(thief), "{what}");
                        act(&mut state, Action::ChooseEffectOption(1));
                        assert_eq!(explore_question(&mut state), None, "{what}");
                    }
                    if let Some(card) = theirs {
                        let zone = if asks { Zone::Graveyard } else { Zone::Hand };
                        assert_eq!(state.objects.get(card).zone, zone, "{what}");
                    }
                    assert!(state.players[thief.index()].library.is_empty(), "{what}");
                    let live = state.objects.get(scout);
                    assert_eq!(live.zone, Zone::Battlefield, "{what}");
                    assert_eq!(live.controller, thief, "{what}");
                    assert_eq!(live.counters.plus1_plus1, counters, "{what}");
                    // The first player's library is as it was, and unseen.
                    assert_eq!(state.players[player.index()].library, own, "{what}");
                    for seat in [P0, P1] {
                        let known = state.known_library_cards(seat, player);
                        assert!(known.is_empty(), "{what}");
                    }
                }
            }
        }
    }

    /// `player` takes the opponent's `artifact` with a Thieving Skydiver
    /// kicked for `x`.
    fn steal(state: &mut GameState, player: PlayerId, artifact: ObjectId, x: u8) {
        let skydiver = hold(state, player, "Thieving Skydiver");
        mana(state, player, 1, 1 + x);
        next(state);
        act(state, Action::CastSpell(skydiver));
        loop {
            match next(state) {
                Decision::ChooseKicker { .. } => act(state, Action::ChooseKicker(true)),
                Decision::ChooseEffectOption { option_count, .. } => {
                    assert_eq!(option_count, u16::from(x));
                    act(state, Action::ChooseEffectOption(option_count - 1));
                }
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&Target::Object(artifact)));
                    act(state, Action::ChooseTarget(Target::Object(artifact)));
                }
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
                Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
                other => panic!("unexpected decision while stealing: {other:?}"),
            }
        }
        assert_eq!(state.objects.get(artifact).controller, player);
    }

    /// The same for an ability that sacrifices `source`.
    fn sacrifice_for(state: &mut GameState, player: PlayerId, source: ObjectId, target: ObjectId) {
        activate(state, player, source, target);
        assert_ne!(state.objects.get(source).zone, Zone::Battlefield);
    }

    /// A Map Token targets "a creature you control": the player who used it
    /// controls it, also when the Map was the opponent's (109.5). The creature
    /// explores for that player.
    #[test]
    fn issue1735_a_stolen_map_explores_for_the_player_who_used_it() {
        for player in [P0, P1] {
            for stolen in [false, true] {
                for (library, option, zone, counters) in [
                    ("Island", None, Zone::Hand, 0),
                    (CREW, Some(1), Zone::Graveyard, 1),
                ] {
                    for saved in [false, true] {
                        let what = format!("{player:?} {library} stolen: {stolen} saved: {saved}");
                        let opponent = player.opponent();
                        let mut state = game(player, library);
                        let explorer = put(&mut state, player, CREW);
                        let owner = if stolen { opponent } else { player };
                        let map = earlier(&mut state, owner, "Map Token");
                        if stolen {
                            steal(&mut state, player, map, 1);
                        }
                        let own = state.players[player.index()].library[0];
                        let theirs = state.players[opponent.index()].library[0];
                        mana(&mut state, player, 0, 1);
                        sacrifice_for(&mut state, player, map, explorer);
                        reload(&mut state, saved);
                        assert_eq!(
                            explore_question(&mut state),
                            option.map(|_| player),
                            "{what}"
                        );
                        if let Some(option) = option {
                            act(&mut state, Action::ChooseEffectOption(option));
                            assert_eq!(explore_question(&mut state), None, "{what}");
                        }
                        assert_eq!(state.objects.get(own).zone, zone, "{what}");
                        assert_eq!(state.objects.get(theirs).zone, Zone::Library, "{what}");
                        let live = state.objects.get(explorer);
                        assert_eq!(live.counters.plus1_plus1, counters, "{what}");
                    }
                }
            }
        }
    }

    /// Once the opponent has taken the creature in response, the Map's target
    /// is illegal (608.2b): no card is revealed, there is no counter and no
    /// question. Sacrificing a stolen Map gives it back to its owner, who is
    /// that opponent, and this doesn't make the target legal.
    #[test]
    fn issue1735_a_stolen_map_does_nothing_for_a_creature_the_opponent_took() {
        for player in [P0, P1] {
            for stolen in [false, true] {
                for library in ["Island", CREW] {
                    for saved in [false, true] {
                        let what = format!("{player:?} {library} stolen: {stolen} saved: {saved}");
                        let opponent = player.opponent();
                        let mut state = game(player, library);
                        let explorer = put(&mut state, player, CREW);
                        let owner = if stolen { opponent } else { player };
                        let map = earlier(&mut state, owner, "Map Token");
                        if stolen {
                            steal(&mut state, player, map, 1);
                        }
                        let tops = [P0, P1].map(|seat| state.players[seat.index()].library[0]);
                        mana(&mut state, player, 0, 1);
                        sacrifice_for(&mut state, player, map, explorer);
                        dominate(&mut state, player, explorer, saved);
                        assert_eq!(explore_question(&mut state), None, "{what}");
                        assert_nothing_revealed(&state, &what);
                        for top in tops {
                            assert_eq!(state.objects.get(top).zone, Zone::Library, "{what}");
                        }
                        let live = state.objects.get(explorer);
                        assert_eq!(live.zone, Zone::Battlefield, "{what}");
                        assert_eq!(live.controller, opponent, "{what}");
                        assert_eq!(live.counters.plus1_plus1, 0, "{what}");
                    }
                }
            }
        }
    }

    /// Hexproof stops only the opponents of the creature's controller
    /// (702.11b). A stolen Aether Spellbomb returns the hexproof creature of
    /// the player who sacrificed it.
    #[test]
    fn issue1735_a_stolen_spellbomb_returns_your_own_hexproof_creature() {
        for player in [P0, P1] {
            for stolen in [false, true] {
                for saved in [false, true] {
                    let what = format!("{player:?} stolen: {stolen} saved: {saved}");
                    let mut state = game(player, "Island");
                    let bogle = put(&mut state, player, "Slippery Bogle");
                    let owner = if stolen { player.opponent() } else { player };
                    let bomb = put(&mut state, owner, "Aether Spellbomb");
                    if stolen {
                        steal(&mut state, player, bomb, 1);
                    }
                    mana(&mut state, player, 1, 0);
                    sacrifice_for(&mut state, player, bomb, bogle);
                    reload(&mut state, saved);
                    assert_eq!(resolve_stack(&mut state, 0), 0, "{what}");
                    assert_eq!(state.objects.get(bogle).zone, Zone::Hand, "{what}");
                    assert_eq!(state.objects.get(bomb).zone, Zone::Graveyard, "{what}");
                }
            }
        }
    }

    /// "Target creature card from your graveyard" is the graveyard of the
    /// player who used a stolen Blood Fountain (#1771).
    #[test]
    fn issue1735_a_stolen_blood_fountain_returns_your_own_card() {
        for player in [P0, P1] {
            for stolen in [false, true] {
                for saved in [false, true] {
                    let what = format!("{player:?} stolen: {stolen} saved: {saved}");
                    let mut state = game(player, "Island");
                    let dead = [player, player.opponent()].map(|seat| {
                        let card = hold(&mut state, seat, CREW);
                        let buried = ProposedEvent::zone_change(card, Zone::Graveyard);
                        event::propose_and_commit(&mut state, buried);
                        card
                    });
                    let owner = if stolen { player.opponent() } else { player };
                    let fountain = earlier(&mut state, owner, "Blood Fountain");
                    if stolen {
                        steal(&mut state, player, fountain, 1);
                    }
                    mana(&mut state, player, 0, 3);
                    state.players[player.index()].mana_pool[ManaColor::B.pool_index()] = 1;
                    next(&mut state);
                    act(&mut state, Action::ActivateAbility(fountain, 0));
                    match next(&mut state) {
                        Decision::ChooseEffectTargets { legal_targets, .. } => {
                            assert_eq!(legal_targets, vec![Target::Object(dead[0])], "{what}");
                        }
                        other => panic!("expected the Fountain's targets, got {other:?}"),
                    }
                    let chosen = Target::Object(dead[0]);
                    act(&mut state, Action::ChooseEffectTarget(chosen));
                    if let Decision::ChooseEffectTargets { .. } = next(&mut state) {
                        act(&mut state, Action::FinishEffectSelection);
                    }
                    assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
                    assert_ne!(state.objects.get(fountain).zone, Zone::Battlefield);
                    reload(&mut state, saved);
                    assert_eq!(resolve_stack(&mut state, 0), 0, "{what}");
                    assert_eq!(state.objects.get(dead[0]).zone, Zone::Hand, "{what}");
                    assert_eq!(state.objects.get(dead[1]).zone, Zone::Graveyard, "{what}");
                }
            }
        }
    }

    /// Collector's Cage puts its counter on the creature of the player who
    /// used it, also when the Cage is destroyed or taken in response (#1771).
    #[test]
    fn issue1735_a_cage_lost_in_response_still_gives_its_counter() {
        for player in [P0, P1] {
            for (stolen, destroyed, taken) in [
                (false, false, false),
                (false, true, false),
                (false, false, true),
                (true, false, false),
                (true, true, false),
            ] {
                for saved in [false, true] {
                    let what = format!(
                        "{player:?} stolen: {stolen} destroyed: {destroyed} taken: {taken} \
                         saved: {saved}"
                    );
                    let opponent = player.opponent();
                    let mut state = game(player, "Island");
                    let creature = put(&mut state, player, CREW);
                    let owner = if stolen { opponent } else { player };
                    let cage = earlier(&mut state, owner, "Collector's Cage");
                    if stolen {
                        steal(&mut state, player, cage, 2);
                    }
                    mana(&mut state, player, 0, 1);
                    activate(&mut state, player, cage, creature);
                    if destroyed {
                        let gone = ProposedEvent::zone_change(cage, Zone::Graveyard);
                        event::propose_and_commit(&mut state, gone);
                    }
                    if taken {
                        hand_over(&mut state, cage, opponent);
                    }
                    reload(&mut state, saved);
                    assert_eq!(resolve_stack(&mut state, 0), 0, "{what}");
                    let live = state.objects.get(creature);
                    assert_eq!(live.counters.plus1_plus1, 1, "{what}");
                }
            }
        }
    }
}
