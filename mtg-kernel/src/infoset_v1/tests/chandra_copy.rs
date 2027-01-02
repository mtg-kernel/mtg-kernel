//! Chandra, Hope's Beacon's trigger waits while the spell it copies is
//! stolen, redirected or countered (#1331). Once that spell leaves the stack,
//! an export replaces the historical references to it, and to a target that
//! moved, with placeholders. The payload must still load and make the copy.
//! That holds after Chandra has left and while she is still in play.
use super::{
    copy_game, create_token, hand_card, pass_until_stack_empty, token_input, FastActorSessionV1,
    PayloadV1, EXPORT_MODES,
};
use crate::card_def::card_id_by_name;
use crate::effect::EffectOp;
use crate::engine::{self, advance_until_decision, issue_and_step_for_test};
use crate::engine::{Action, CastMode, Decision};
use crate::eternal_cards_v1::owned_draws_v1::{standstill, JournalV1};
use crate::event::{propose_and_commit, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::planeswalker_v1::loyalty;
use crate::state::{GameState, StackItem, StackTargetContractV4, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const CHANDRA: &str = "Chandra, Hope's Beacon";

/// What P1 does with P0's Lightning Bolt, which targets P1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Theft {
    None,
    KeepsTarget,
    TargetsCaster,
    /// The new target is P0's Llanowar Elves, which P0 then exiles.
    TargetsDepartedElves,
    /// The same with P0's Human Soldier token, which ceases to exist.
    TargetsDepartedToken,
}

impl Theft {
    /// The creature that is the new target and then leaves the battlefield.
    fn departed_creature(self) -> Option<&'static str> {
        match self {
            Theft::TargetsDepartedElves => Some("Llanowar Elves"),
            Theft::TargetsDepartedToken => Some("Human Soldier Token"),
            Theft::None | Theft::KeepsTarget | Theft::TargetsCaster => None,
        }
    }
}

/// What else has happened when the game is exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Since {
    /// P0 has destroyed Chandra in response.
    ChandraDied,
    /// That was right after the theft, and the Blue Elemental Blast has been
    /// exiled since.
    BlastMoved,
    /// P0 has destroyed her, and the countered Bolt has been exiled since.
    BoltMoved,
    /// Chandra is still in play.
    ChandraStayed,
}

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

fn pass_both(state: &mut GameState) {
    for _ in 0..2 {
        issue_and_step_for_test(state, Action::Pass).unwrap();
    }
}

/// Casts `name` from `player`'s hand with `mana` and one target, if any.
fn cast(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    mana: &[(ManaColor, u8)],
    target: Option<Target>,
) -> ObjectId {
    for &(color, amount) in mana {
        state.players[player.index()].mana_pool[color.pool_index()] = amount;
    }
    let spell = hand_card(state, player, id(name));
    issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
    // Blue Elemental Blast asks only while a red spell is on the stack.
    if matches!(
        advance_until_decision(state),
        Decision::ChooseSpellMode { .. }
    ) {
        issue_and_step_for_test(state, Action::ChooseSpellMode(1)).unwrap();
    }
    if let Some(target) = target {
        issue_and_step_for_test(state, Action::ChooseTarget(target)).unwrap();
    }
    // Misdirection and Force of Will can be cast for a blue card instead.
    if matches!(
        advance_until_decision(state),
        Decision::ChooseCastMode { .. }
    ) {
        issue_and_step_for_test(state, Action::ChooseCastMode(CastMode::Normal)).unwrap();
    }
    spell
}

fn snapshot(trigger: &StackItem) -> &StackItem {
    let Some(EffectOp::CopySpellSnapshot { spell }) = &trigger.inline_effect else {
        panic!("expected Chandra's copy trigger, got {trigger:?}");
    };
    spell
}

/// P0 destroys Chandra with Blue Elemental Blast.
fn destroy_chandra(state: &mut GameState, chandra: ObjectId) -> ObjectId {
    let blast = cast(
        state,
        P0,
        "Blue Elemental Blast",
        &[(ManaColor::U, 1)],
        Some(Target::Object(chandra)),
    );
    pass_both(state);
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.objects.get(chandra).zone, Zone::Graveyard);
    assert_eq!(state.objects.get(blast).zone, Zone::Graveyard);
    blast
}

/// P0 has priority with Chandra's trigger on top of the stack.
fn waiting(theft: Theft, countered: bool, since: Since) -> (GameState, [Vec<u16>; 2]) {
    let mut lists = [
        [
            "Chandra, Hope's Beacon",
            "Lightning Bolt",
            "Counterspell",
            "Llanowar Elves",
            "Swords to Plowshares",
            "Blue Elemental Blast",
        ]
        .map(id)
        .to_vec(),
        vec![id("Commandeer")],
    ];
    for list in &mut lists {
        list.extend([id("Island"); 6]);
    }
    let mut state = copy_game(&lists, &[P0, P1, P0, P0, P0, P0, P0]);
    let creature = if theft == Theft::TargetsDepartedToken {
        create_token(&mut state, P0)
    } else {
        let elves = hand_card(&state, P0, id("Llanowar Elves"));
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(elves, Zone::Battlefield),
        );
        elves
    };
    let chandra = cast(
        &mut state,
        P0,
        "Chandra, Hope's Beacon",
        &[(ManaColor::R, 2), (ManaColor::C, 4)],
        None,
    );
    pass_until_stack_empty(&mut state);
    assert_eq!(state.objects.get(chandra).zone, Zone::Battlefield);
    let bolt = cast(
        &mut state,
        P0,
        "Lightning Bolt",
        &[(ManaColor::R, 1)],
        Some(Target::Player(P1)),
    );
    let mut last = Target::Player(P1);
    if theft != Theft::None {
        last = match theft {
            Theft::TargetsCaster => Target::Player(P0),
            Theft::TargetsDepartedElves | Theft::TargetsDepartedToken => Target::Object(creature),
            Theft::None | Theft::KeepsTarget => last,
        };
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
        cast(
            &mut state,
            P1,
            "Commandeer",
            &[(ManaColor::U, 2), (ManaColor::C, 5)],
            Some(Target::Object(bolt)),
        );
        pass_both(&mut state);
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets { player: P1, legal_targets, .. }
                if legal_targets.contains(&last)
        ));
        issue_and_step_for_test(&mut state, Action::ChooseEffectTarget(last)).unwrap();
    }
    if since == Since::BlastMoved {
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
        let blast = destroy_chandra(&mut state, chandra);
        propose_and_commit(&mut state, ProposedEvent::zone_change(blast, Zone::Exile));
    }
    if countered {
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
        cast(
            &mut state,
            P0,
            "Counterspell",
            &[(ManaColor::U, 2)],
            Some(Target::Object(bolt)),
        );
        pass_both(&mut state);
    }
    if theft.departed_creature().is_some() {
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
        cast(
            &mut state,
            P0,
            "Swords to Plowshares",
            &[(ManaColor::W, 1)],
            Some(Target::Object(creature)),
        );
        pass_both(&mut state);
    }
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    if matches!(since, Since::ChandraDied | Since::BoltMoved) {
        destroy_chandra(&mut state, chandra);
    }
    if since == Since::BoltMoved {
        propose_and_commit(&mut state, ProposedEvent::zone_change(bolt, Zone::Exile));
    }
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    if since == Since::ChandraStayed {
        assert_eq!(state.objects.get(chandra).zone, Zone::Battlefield);
        assert_eq!(loyalty(&state, chandra), Some(5));
    } else {
        assert_eq!(state.objects.get(chandra).zone, Zone::Graveyard);
    }
    let exiled = theft.departed_creature().is_some();
    assert_eq!(state.objects.get(creature).zone == Zone::Exile, exiled);
    // The token has ceased to exist.
    assert_eq!(
        state.exile.contains(&creature),
        theft == Theft::TargetsDepartedElves
    );
    assert_eq!(state.stack.len(), if countered { 1 } else { 2 });
    let saved = snapshot(state.stack.last().unwrap());
    assert_eq!(saved.source, bolt);
    assert_eq!(saved.targets, [last]);
    assert_eq!(saved.controller, if theft == Theft::None { P0 } else { P1 });
    if countered {
        let zone = if since == Since::BoltMoved {
            Zone::Exile
        } else {
            Zone::Graveyard
        };
        assert_eq!(state.objects.get(bolt).zone, zone);
    } else {
        assert_eq!(saved, &state.stack[0]);
    }
    (state, lists)
}

/// Resolves Chandra's trigger and then only the copy, once keeping the last
/// target and once choosing P1.
fn check_copy(restored: &GameState, theft: Theft, at: &str) {
    let mut prompt = restored.clone();
    // The import can already have passed priority windows with no action.
    if matches!(
        advance_until_decision(&mut prompt),
        Decision::CastSpellOrPass { .. }
    ) {
        pass_both(&mut prompt);
    }
    let decision = advance_until_decision(&mut prompt);
    assert!(
        matches!(
            &decision,
            Decision::ChooseEffectTargets {
                player: P0,
                min_targets: 0,
                max_targets: 1,
                can_finish: true,
                legal_targets,
                ..
            } if legal_targets.contains(&Target::Player(P1))
        ),
        "{at}: expected the copy's target choice, got {decision:?}"
    );
    let saved = snapshot(prompt.stack.last().unwrap()).clone();
    let [inherited] = saved.v4.target_contracts.as_slice() else {
        panic!("{at}: Lightning Bolt has one target");
    };
    let kept = match (theft, *inherited) {
        (Theft::None | Theft::KeepsTarget, StackTargetContractV4::Player(P1)) => Some(P1),
        (Theft::TargetsCaster, StackTargetContractV4::Player(P0)) => Some(P0),
        (
            Theft::TargetsDepartedElves | Theft::TargetsDepartedToken,
            StackTargetContractV4::Object {
                object,
                zone: Zone::Battlefield,
                zone_change_count,
                ..
            },
        ) => {
            let creature = prompt.objects.get(object);
            let name = theft.departed_creature().unwrap();
            assert_eq!(creature.card_def, id(name), "{at}");
            assert!(creature.zone_change_count > zone_change_count, "{at}");
            None
        }
        other => panic!("{at}: the trigger lost the last target: {other:?}"),
    };
    let lives = prompt.players.each_ref().map(|player| player.life);
    for (action, target, hit) in [
        (Action::FinishEffectSelection, inherited.target(), kept),
        (
            Action::ChooseEffectTarget(Target::Player(P1)),
            Target::Player(P1),
            Some(P1),
        ),
    ] {
        let mut state = prompt.clone();
        issue_and_step_for_test(&mut state, action).unwrap();
        assert!(
            matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ),
            "{at}"
        );
        let copy = state.stack.last().unwrap();
        assert!(copy.is_copy, "{at}");
        assert_eq!(copy.controller, P0, "{at}");
        assert_eq!(copy.targets, [target], "{at}");
        let origin = state.objects.get(copy.source).spell_copy_origin.unwrap();
        assert_eq!(
            (origin.parent, origin.parent_controller),
            (saved.source, saved.controller),
            "{at}"
        );
        pass_both(&mut state);
        assert!(
            matches!(
                advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ),
            "{at}"
        );
        assert!(state.stack.iter().all(|row| !row.is_copy), "{at}");
        for player in [P0, P1] {
            assert_eq!(
                state.players[player.index()].life,
                lives[player.index()] - if hit == Some(player) { 3 } else { 0 },
                "{at}"
            );
        }
    }
}

const CASES: [(Theft, bool); 7] = [
    (Theft::None, true),
    (Theft::KeepsTarget, false),
    (Theft::KeepsTarget, true),
    (Theft::TargetsCaster, false),
    (Theft::TargetsCaster, true),
    (Theft::TargetsDepartedElves, true),
    (Theft::TargetsDepartedToken, true),
];

#[test]
fn issue1331_exports_of_a_waiting_chandra_trigger_load_and_make_the_copy() {
    check_exports(&CASES, Since::ChandraDied);
}

#[test]
fn issue1331_exports_with_chandra_still_in_play_load_and_make_the_copy() {
    check_exports(&CASES, Since::ChandraStayed);
}

/// Another spell of the same owner left the stack between the cast of the
/// stolen Bolt and its departure, and has moved since. Its departure names a
/// placeholder too. Only its controller shows that it isn't the Bolt's.
#[test]
fn issue1331_an_export_tells_the_stolen_spell_from_one_that_left_first() {
    check_exports(&[(Theft::KeepsTarget, true)], Since::BlastMoved);
}

/// The stolen Bolt has moved again since it left the stack, so its departure
/// names a placeholder. Its controller there still shows whose spell the copy
/// was made from.
#[test]
fn issue1331_an_export_finds_the_departure_of_a_stolen_spell_that_moved_again() {
    let cases = [
        (Theft::KeepsTarget, true),
        (Theft::TargetsCaster, true),
        (Theft::TargetsDepartedElves, true),
    ];
    check_exports(&cases, Since::BoltMoved);
}

fn check_exports(cases: &[(Theft, bool)], since: Since) {
    for &(theft, countered) in cases {
        let (state, lists) = waiting(theft, countered, since);
        check_copy(&state, theft, "the original game");
        let live = FastActorSessionV1::from_v3_fixture_state(state.clone());
        for (mode, export) in EXPORT_MODES {
            for viewer in [P0, P1] {
                let at = format!("{mode}, {viewer:?}, {theft:?}, countered {countered}, {since:?}");
                let exported = export(&token_input(&state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let payload = PayloadV1::new(&exported, &live, viewer, 0)
                    .unwrap_or_else(|| panic!("{at}: the position makes a payload"));
                let imported = PayloadV1::from_bytes(&payload.to_bytes())
                    .unwrap()
                    .import()
                    .unwrap_or_else(|error| panic!("{at}: {error}"));
                let restored = imported.game_state();
                let spell = snapshot(restored.stack.last().unwrap());
                if countered {
                    // The Bolt has left the stack, so its cast receipt names a
                    // placeholder for both players.
                    assert!(
                        restored.engine.event_history.iter().any(|event| matches!(
                            event,
                            CommittedEvent::PublishedCastIdentityV1 { receipt }
                                if receipt.stack_item_id == spell.v4.stack_item_id
                                    && receipt.spell != spell.source
                                    && receipt.stack_zone_change_count == 0
                        )),
                        "{at}"
                    );
                }
                if since == Since::ChandraStayed {
                    let in_play = &restored.players[P0.index()].battlefield;
                    let chandra = in_play
                        .iter()
                        .copied()
                        .find(|&card| restored.objects.get(card).card_def == id(CHANDRA))
                        .unwrap_or_else(|| panic!("{at}: Chandra is in play"));
                    assert_eq!(loyalty(restored, chandra), Some(5), "{at}");
                }
                if matches!(since, Since::BlastMoved | Since::BoltMoved) {
                    let history = &restored.engine.event_history;
                    let cast_at = history
                        .iter()
                        .position(|event| {
                            matches!(
                                event,
                                CommittedEvent::PublishedCastIdentityV1 { receipt }
                                    if receipt.stack_item_id == spell.v4.stack_item_id
                            )
                        })
                        .expect("the Bolt's cast is recorded");
                    let (objects, controllers): (Vec<_>, Vec<_>) = history
                        .iter()
                        .skip(cast_at)
                        .filter_map(|event| match event {
                            CommittedEvent::ZoneChange {
                                object,
                                from: Zone::Stack,
                                controller_before,
                                ..
                            } => Some((*object, *controller_before)),
                            _ => None,
                        })
                        .unzip();
                    // The one that has moved since is the second.
                    let left = match (since, theft.departed_creature()) {
                        // Commandeer, Blue Elemental Blast, the Bolt and
                        // Counterspell.
                        (Since::BlastMoved, _) => vec![P1, P0, P1, P0],
                        // Commandeer, the Bolt, Counterspell and Blue
                        // Elemental Blast.
                        (_, None) => vec![P1, P1, P0, P0],
                        // The same with Swords to Plowshares before the Blast.
                        (_, Some(_)) => vec![P1, P1, P0, P0, P0],
                    };
                    assert_eq!(controllers, left, "{at}");
                    for (place, &object) in objects.iter().enumerate() {
                        let placeholder = restored.objects.get(object).zone == Zone::Command;
                        assert_eq!(placeholder, place == 1, "{at}, {place}");
                    }
                    assert_ne!(objects[1], spell.source, "{at}");
                    let zone = if since == Since::BoltMoved {
                        Zone::Exile
                    } else {
                        Zone::Graveyard
                    };
                    assert_eq!(restored.objects.get(spell.source).zone, zone, "{at}");
                }
                if theft.departed_creature().is_some() {
                    // The record of the last target names a placeholder.
                    let (placeholder, count) = restored
                        .engine
                        .event_history
                        .iter()
                        .rev()
                        .find_map(|event| match event {
                            CommittedEvent::Targeted {
                                target,
                                target_zone_change_count,
                                targeting_stack_item,
                                ..
                            } if *targeting_stack_item == spell.v4.stack_item_id => {
                                Some((*target, *target_zone_change_count))
                            }
                            _ => None,
                        })
                        .expect("the last target is recorded");
                    assert_ne!(Target::Object(placeholder), spell.targets[0], "{at}");
                    assert_eq!(count, 0, "{at}");
                    assert_eq!(
                        restored.objects.get(placeholder).v4.is_token,
                        theft == Theft::TargetsDepartedToken,
                        "{at}"
                    );
                }
                check_copy(restored, theft, &at);
            }
        }
    }
}

/// Chandra's trigger waits, and P0's Counterspell, which it copies, has been
/// countered. The last target of that Counterspell was a copy of P1's Lightning
/// Bolt, and that copy is gone too. P0 cast it at the copy, or P1 redirected it
/// there. The Bolt itself still waits below the trigger.
fn gone_copy(redirected: bool, chandra_left: bool) -> (GameState, [Vec<u16>; 2]) {
    let mut lists = [
        vec![
            id(CHANDRA),
            id("Counterspell"),
            id("Force of Will"),
            id("Blue Elemental Blast"),
        ],
        vec![id("Lightning Bolt"), id("Counterspell"), id("Misdirection")],
    ];
    for list in &mut lists {
        list.extend([id("Island"); 6]);
    }
    let mut state = copy_game(&lists, &[P0, P1, P0, P1, P0, P1, P0]);
    let mana = [(ManaColor::R, 2), (ManaColor::C, 4)];
    let chandra = cast(&mut state, P0, CHANDRA, &mana, None);
    pass_until_stack_empty(&mut state);
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    let mana = [(ManaColor::R, 1)];
    let aim = Some(Target::Player(P0));
    let bolt = cast(&mut state, P1, "Lightning Bolt", &mana, aim);
    let (copy, row) = engine::copy_spell_for(&mut state, bolt, P1).unwrap();
    engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    let blue = [(ManaColor::U, 2)];
    let five = [(ManaColor::U, 2), (ManaColor::C, 3)];
    let last = Target::Object(copy);
    let first = if redirected {
        Target::Object(bolt)
    } else {
        last
    };
    let counter = cast(&mut state, P0, "Counterspell", &blue, Some(first));
    let counter_row = Some(Target::Object(counter));
    if redirected {
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
        cast(&mut state, P1, "Misdirection", &five, counter_row);
        pass_both(&mut state);
        let decision = advance_until_decision(&mut state);
        assert!(
            matches!(&decision, Decision::ChooseEffectTargets { player: P1, legal_targets, .. }
                if legal_targets.contains(&last)),
            "{decision:?}"
        );
        issue_and_step_for_test(&mut state, Action::ChooseEffectTarget(last)).unwrap();
        advance_until_decision(&mut state);
    }
    cast(&mut state, P0, "Force of Will", &five, Some(last));
    pass_both(&mut state);
    advance_until_decision(&mut state);
    assert!(state.stack.iter().all(|row| !row.is_copy));
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    cast(&mut state, P1, "Counterspell", &blue, counter_row);
    pass_both(&mut state);
    let decision = advance_until_decision(&mut state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player: P0, .. }),
        "{decision:?}"
    );
    assert_eq!(state.objects.get(counter).zone, Zone::Graveyard);
    if chandra_left {
        destroy_chandra(&mut state, chandra);
    }
    let [below, trigger] = state.stack.as_slice() else {
        panic!("{:?}", state.stack);
    };
    assert_eq!(below.source, bolt);
    let saved = snapshot(trigger);
    assert_eq!((saved.source, &saved.targets[..]), (counter, &[last][..]));
    (state, lists)
}

/// Resolves Chandra's trigger and then only the copy of Counterspell. If it
/// keeps the last target, it does nothing. If P0 chooses the Bolt, it counters
/// it.
fn check_gone_copy(waiting: &GameState, chandra_left: bool, at: &str) {
    let mut prompt = waiting.clone();
    let bolt = prompt.stack[0].source;
    // The import can already have passed priority windows with no action.
    if matches!(
        advance_until_decision(&mut prompt),
        Decision::CastSpellOrPass { .. }
    ) {
        pass_both(&mut prompt);
    }
    let decision = advance_until_decision(&mut prompt);
    assert!(
        matches!(
            &decision,
            Decision::ChooseEffectTargets {
                player: P0,
                min_targets: 0,
                max_targets: 1,
                can_finish: true,
                legal_targets,
                ..
            } if legal_targets[..] == [Target::Object(bolt)]
        ),
        "{at}: expected the copy's target choice, got {decision:?}"
    );
    let [below, trigger] = prompt.stack.as_slice() else {
        panic!("{at}: {:?}", prompt.stack);
    };
    assert_eq!(below.source, bolt, "{at}");
    let saved = snapshot(trigger).clone();
    let [Target::Object(gone)] = saved.targets[..] else {
        panic!("{at}: {:?}", saved.targets);
    };
    let counter = prompt.objects.get(saved.source);
    assert_eq!(counter.card_def, id("Counterspell"), "{at}");
    assert_eq!(counter.zone, Zone::Graveyard, "{at}");
    let mine = &prompt.players[P0.index()];
    let place = if chandra_left {
        &mine.graveyard
    } else {
        &mine.battlefield
    };
    let chandra = place
        .iter()
        .copied()
        .find(|&card| prompt.objects.get(card).card_def == id(CHANDRA))
        .unwrap_or_else(|| panic!("{at}: Chandra is missing"));
    if !chandra_left {
        assert_eq!(loyalty(&prompt, chandra), Some(5), "{at}");
    }
    let origin = prompt.objects.get(gone).spell_copy_origin.unwrap();
    assert_eq!(origin.parent, bolt, "{at}");
    assert!(prompt.stack.iter().all(|row| row.source != gone), "{at}");
    let choice = Action::ChooseEffectTarget(Target::Object(bolt));
    for (action, target, zone) in [
        (Action::FinishEffectSelection, gone, Zone::Stack),
        (choice, bolt, Zone::Graveyard),
    ] {
        let mut state = prompt.clone();
        issue_and_step_for_test(&mut state, action).unwrap();
        advance_until_decision(&mut state);
        let copy = state.stack.last().unwrap();
        assert!(copy.is_copy, "{at}");
        assert_eq!(copy.controller, P0, "{at}");
        assert_eq!(copy.targets, [Target::Object(target)], "{at}");
        let origin = state.objects.get(copy.source).spell_copy_origin.unwrap();
        assert_eq!(origin.parent, saved.source, "{at}");
        pass_both(&mut state);
        let decision = advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{at}: {decision:?}"
        );
        assert!(state.stack.iter().all(|row| !row.is_copy), "{at}");
        assert_eq!(state.objects.get(bolt).zone, zone, "{at}");
    }
}

#[test]
fn issue1585_a_waiting_chandra_trigger_keeps_a_gone_spell_copy_as_its_target() {
    for redirected in [false, true] {
        for chandra_left in [false, true] {
            let (state, lists) = gone_copy(redirected, chandra_left);
            check_gone_copy(&state, chandra_left, "the original game");
            let live = FastActorSessionV1::from_v3_fixture_state(state.clone());
            for (mode, export) in EXPORT_MODES {
                for viewer in [P0, P1] {
                    let at = format!(
                        "{mode}, {viewer:?}, redirected {redirected}, Chandra left {chandra_left}"
                    );
                    let exported = export(&token_input(&state, viewer, &lists))
                        .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                    let payload = PayloadV1::new(&exported, &live, viewer, 0)
                        .unwrap_or_else(|| panic!("{at}: the position makes a payload"));
                    let imported = PayloadV1::from_bytes(&payload.to_bytes())
                        .unwrap()
                        .import()
                        .unwrap_or_else(|error| panic!("{at}: {error}"));
                    check_gone_copy(imported.game_state(), chandra_left, &at);
                }
            }
        }
    }
}

/// P0 has priority with Chandra's trigger and, below it, a trigger of
/// Standstill. Both came from P0's Lightning Bolt. Haywire Mite has exiled
/// Standstill, Commandeer took the Bolt, Counterspell countered it, and Relic
/// of Progenitus exiled it from the graveyard.
fn stolen_under_standstill() -> (GameState, [Vec<u16>; 2]) {
    let mut lists = [
        [
            CHANDRA,
            "Lightning Bolt",
            "Counterspell",
            "Haywire Mite",
            "Relic of Progenitus",
            "Standstill",
        ]
        .map(id)
        .to_vec(),
        vec![id("Commandeer")],
    ];
    for list in &mut lists {
        list.extend([id("Island"); 6]);
    }
    let mut state = copy_game(&lists, &[P0, P1, P0, P0, P0, P0, P0, P0]);
    let one = [(ManaColor::C, 1)];
    let six = [(ManaColor::R, 2), (ManaColor::C, 4)];
    let two = [(ManaColor::U, 1), (ManaColor::C, 1)];
    let [mite, relic, chandra, standstill] = [
        ("Haywire Mite", &one[..]),
        ("Relic of Progenitus", &one[..]),
        (CHANDRA, &six[..]),
        ("Standstill", &two[..]),
    ]
    .map(|(name, mana)| {
        let card = cast(&mut state, P0, name, mana, None);
        pass_until_stack_empty(&mut state);
        assert_eq!(state.objects.get(card).zone, Zone::Battlefield, "{name}");
        card
    });
    let red = [(ManaColor::R, 1)];
    let aim = Some(Target::Player(P1));
    let bolt = cast(&mut state, P0, "Lightning Bolt", &red, aim);
    let decision = advance_until_decision(&mut state);
    let Decision::OrderTriggers { pending, .. } = &decision else {
        panic!("{decision:?}");
    };
    // The last one resolves first.
    let order = [standstill, chandra].map(|source| {
        let place = pending.iter().position(|trigger| trigger.source == source);
        place.expect("both have triggered")
    });
    issue_and_step_for_test(&mut state, Action::OrderTriggers(order.to_vec())).unwrap();
    let use_ability = |state: &mut GameState, source, target| {
        issue_and_step_for_test(state, Action::ActivateAbility(source, 0)).unwrap();
        issue_and_step_for_test(state, Action::ChooseTarget(target)).unwrap();
    };
    advance_until_decision(&mut state);
    state.players[P0.index()].mana_pool[ManaColor::G.pool_index()] = 1;
    use_ability(&mut state, mite, Target::Object(standstill));
    // The Mite's own trigger resolves first.
    pass_both(&mut state);
    pass_both(&mut state);
    advance_until_decision(&mut state);
    assert_eq!(state.objects.get(standstill).zone, Zone::Exile);
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    let seven = [(ManaColor::U, 2), (ManaColor::C, 5)];
    let bolt_row = Some(Target::Object(bolt));
    cast(&mut state, P1, "Commandeer", &seven, bolt_row);
    pass_both(&mut state);
    let keep = Action::ChooseEffectTarget(Target::Player(P1));
    issue_and_step_for_test(&mut state, keep).unwrap();
    advance_until_decision(&mut state);
    let blue = [(ManaColor::U, 2)];
    cast(&mut state, P0, "Counterspell", &blue, bolt_row);
    pass_both(&mut state);
    advance_until_decision(&mut state);
    assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
    use_ability(&mut state, relic, Target::Player(P0));
    pass_both(&mut state);
    let choice = Action::ChooseEffectTarget(Target::Object(bolt));
    issue_and_step_for_test(&mut state, choice).unwrap();
    let decision = advance_until_decision(&mut state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player: P0, .. }),
        "{decision:?}"
    );
    assert_eq!(state.objects.get(bolt).zone, Zone::Exile);
    let [below, trigger] = state.stack.as_slice() else {
        panic!("{:?}", state.stack);
    };
    assert_eq!(below.source, standstill);
    let saved = snapshot(trigger);
    assert_eq!((saved.source, saved.controller), (bolt, P1));
    (state, lists)
}

/// Resolves everything. Standstill's trigger can't sacrifice it any more, so
/// nobody draws.
fn check_no_draw(waiting: &GameState, at: &str) {
    let mut state = waiting.clone();
    let hands = |state: &GameState| state.players.each_ref().map(|player| player.hand.len());
    loop {
        let action = match advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
            other => panic!("{at}: {other:?}"),
        };
        issue_and_step_for_test(&mut state, action).unwrap();
    }
    assert_eq!(hands(&state), hands(waiting), "{at}");
    let skipped = state.engine.event_history.iter().any(|event| {
        matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(**journal, JournalV1::StandstillV1(standstill::JournalV1::Skipped { .. })))
    });
    assert!(skipped, "{at}");
}

/// The export keeps the stolen Bolt in its cast receipt for the trigger of
/// Standstill. Chandra's trigger then needs it in the row in which the Bolt
/// left the stack too, although the Bolt has moved again since.
#[test]
fn issue1691_a_waiting_standstill_trigger_keeps_how_the_stolen_spell_left() {
    let (state, lists) = stolen_under_standstill();
    check_copy(&state, Theft::KeepsTarget, "the original game");
    check_no_draw(&state, "the original game");
    let live = FastActorSessionV1::from_v3_fixture_state(state.clone());
    for (mode, export) in EXPORT_MODES {
        for viewer in [P0, P1] {
            let at = format!("{mode}, {viewer:?}");
            let exported = export(&token_input(&state, viewer, &lists))
                .unwrap_or_else(|error| panic!("{at}: {error:?}"));
            let payload = PayloadV1::new(&exported, &live, viewer, 0)
                .unwrap_or_else(|| panic!("{at}: the position makes a payload"));
            let imported = PayloadV1::from_bytes(&payload.to_bytes())
                .unwrap()
                .import()
                .unwrap_or_else(|error| panic!("{at}: {error}"));
            check_copy(imported.game_state(), Theft::KeepsTarget, &at);
            check_no_draw(imported.game_state(), &at);
        }
    }
}

/// Passes until the top of the stack has resolved or asks for a choice. A
/// player who can't respond isn't asked, so this can take one pass or two.
fn resolve_top(state: &mut GameState) {
    let mut decision = advance_until_decision(state);
    let waiting = state.stack.len();
    while state.stack.len() == waiting && matches!(decision, Decision::CastSpellOrPass { .. }) {
        issue_and_step_for_test(state, Action::Pass).unwrap();
        decision = advance_until_decision(state);
    }
}

/// P1 has taken P0's Gigadrowse with Commandeer and turned it from one Island
/// to another. P0's replicate trigger still waits (#1694).
fn waiting_replicate(countered: bool) -> (GameState, [Vec<u16>; 2]) {
    let mut lists = [
        vec![id("Gigadrowse"), id("Counterspell")],
        vec![id("Commandeer")],
    ];
    for list in &mut lists {
        list.extend([id("Island"); 6]);
    }
    let mut state = copy_game(&lists, &[P0, P0, P1, P1, P1]);
    let [first, last] = [(); 2].map(|()| {
        let island = hand_card(&state, P1, id("Island"));
        let entry = ProposedEvent::zone_change(island, Zone::Battlefield);
        propose_and_commit(&mut state, entry);
        Target::Object(island)
    });
    let blue = |amount| [(ManaColor::U, amount), (ManaColor::C, 5)];
    let drowse = cast(&mut state, P0, "Gigadrowse", &blue(2)[..1], Some(first));
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseEffectOption {
            option_count: 2,
            ..
        }
    ));
    issue_and_step_for_test(&mut state, Action::ChooseEffectOption(1)).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    let original = Some(Target::Object(drowse));
    cast(&mut state, P1, "Commandeer", &blue(2), original);
    resolve_top(&mut state);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseEffectTargets { player: P1, .. }
    ));
    issue_and_step_for_test(&mut state, Action::ChooseEffectTarget(last)).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    if countered {
        cast(&mut state, P0, "Counterspell", &blue(2)[..1], original);
        resolve_top(&mut state);
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
    }
    let trigger = state.stack.last().unwrap();
    assert_eq!((trigger.source, trigger.controller), (drowse, P0));
    let saved = snapshot(trigger);
    assert_eq!((saved.controller, &saved.targets[..]), (P1, &[last][..]));
    (state, lists)
}

/// The waiting trigger makes a copy for P0, which taps the last target.
fn check_replicate(restored: &GameState, at: &str) {
    let mut state = restored.clone();
    let saved = snapshot(state.stack.last().unwrap()).clone();
    if matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ) {
        resolve_top(&mut state);
    }
    let decision = advance_until_decision(&mut state);
    assert!(
        matches!(
            decision,
            Decision::ChooseEffectTargets {
                player: P0,
                can_finish: true,
                ..
            }
        ),
        "{at}: expected the copy's target choice, got {decision:?}"
    );
    issue_and_step_for_test(&mut state, Action::FinishEffectSelection).unwrap();
    assert!(
        matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ),
        "{at}"
    );
    let copy = state.stack.last().unwrap();
    assert!(copy.is_copy, "{at}");
    assert_eq!(copy.controller, P0, "{at}");
    assert_eq!(copy.targets, saved.targets, "{at}");
    let Target::Object(island) = saved.targets[0] else {
        panic!("{at}: Gigadrowse targets a permanent");
    };
    assert!(!state.objects.get(island).tapped, "{at}");
    resolve_top(&mut state);
    assert!(
        matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ),
        "{at}"
    );
    assert!(state.objects.get(island).tapped, "{at}");
}

#[test]
fn issue1694_exports_of_a_waiting_replicate_trigger_load_and_make_the_copy() {
    for countered in [false, true] {
        let (state, lists) = waiting_replicate(countered);
        check_replicate(&state, "the original game");
        let live = FastActorSessionV1::from_v3_fixture_state(state.clone());
        for (mode, export) in EXPORT_MODES {
            for viewer in [P0, P1] {
                let at = format!("{mode}, {viewer:?}, countered {countered}");
                let exported = export(&token_input(&state, viewer, &lists))
                    .unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let payload = PayloadV1::new(&exported, &live, viewer, 0)
                    .unwrap_or_else(|| panic!("{at}: the position makes a payload"));
                let imported = PayloadV1::from_bytes(&payload.to_bytes())
                    .unwrap()
                    .import()
                    .unwrap_or_else(|error| panic!("{at}: {error}"));
                check_replicate(imported.game_state(), &at);
            }
        }
    }
}
