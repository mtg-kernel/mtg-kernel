//! Chandra, Hope's Beacon's trigger waits while the spell it copies is
//! stolen, redirected or countered (#1331). Once that spell leaves the stack,
//! an export replaces the historical references to it, and to a target that
//! moved, with placeholders. The payload must still load and make the copy.
//!
//! Chandra has left too. The exporter refuses any game with a planeswalker's
//! loyalty on the battlefield (#1552).
use super::{
    copy_game, create_token, hand_card, pass_until_stack_empty, token_input, FastActorSessionV1,
    PayloadV1, EXPORT_MODES,
};
use crate::card_def::card_id_by_name;
use crate::effect::EffectOp;
use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
use crate::event::{propose_and_commit, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::state::{GameState, StackItem, StackTargetContractV4, Target, Zone};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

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
    spell
}

fn snapshot(trigger: &StackItem) -> &StackItem {
    let Some(EffectOp::CopySpellSnapshot { spell }) = &trigger.inline_effect else {
        panic!("expected Chandra's copy trigger, got {trigger:?}");
    };
    spell
}

/// Casts P0's Think Twice, and casts it again from the graveyard.
fn cast_think_twice_twice(state: &mut GameState) {
    let spell = cast(
        state,
        P0,
        "Think Twice",
        &[(ManaColor::U, 1), (ManaColor::C, 1)],
        None,
    );
    pass_both(state);
    assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
    for (color, amount) in [(ManaColor::U, 1), (ManaColor::C, 2)] {
        state.players[P0.index()].mana_pool[color.pool_index()] = amount;
    }
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.stack.last().unwrap().source, spell);
    pass_both(state);
    assert_eq!(state.objects.get(spell).zone, Zone::Exile);
}

/// P0 has priority with Chandra's trigger on top of the stack. P0 has
/// destroyed Chandra in response. If `think_twice`, P0 cast that spell twice
/// after the theft, before anything else.
fn waiting(theft: Theft, countered: bool, think_twice: bool) -> (GameState, [Vec<u16>; 2]) {
    let mut lists = [
        [
            "Chandra, Hope's Beacon",
            "Lightning Bolt",
            "Counterspell",
            "Llanowar Elves",
            "Swords to Plowshares",
            "Blue Elemental Blast",
            "Think Twice",
        ]
        .map(id)
        .to_vec(),
        vec![id("Commandeer")],
    ];
    for list in &mut lists {
        list.extend([id("Island"); 6]);
    }
    let mut state = copy_game(&lists, &[P0, P1, P0, P0, P0, P0, P0, P0]);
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
    if think_twice {
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player: P0, .. }
        ));
        cast_think_twice_twice(&mut state);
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
    cast(
        &mut state,
        P0,
        "Blue Elemental Blast",
        &[(ManaColor::U, 1)],
        Some(Target::Object(chandra)),
    );
    pass_both(&mut state);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.objects.get(chandra).zone, Zone::Graveyard);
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
        assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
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

#[test]
fn issue1331_exports_of_a_waiting_chandra_trigger_load_and_make_the_copy() {
    let cases = [
        (Theft::None, true),
        (Theft::KeepsTarget, false),
        (Theft::KeepsTarget, true),
        (Theft::TargetsCaster, false),
        (Theft::TargetsCaster, true),
        (Theft::TargetsDepartedElves, true),
        (Theft::TargetsDepartedToken, true),
    ];
    check_exports(&cases, false);
}

/// Another spell of the same owner left the stack between the cast of the
/// stolen Bolt and its departure, and has moved since. Its departure names a
/// placeholder too. Only its controller shows that it isn't the Bolt's.
#[test]
fn issue1331_an_export_tells_the_stolen_spell_from_one_that_left_first() {
    check_exports(&[(Theft::KeepsTarget, true)], true);
}

fn check_exports(cases: &[(Theft, bool)], think_twice: bool) {
    for &(theft, countered) in cases {
        let (state, lists) = waiting(theft, countered, think_twice);
        check_copy(&state, theft, "the original game");
        let live = FastActorSessionV1::from_v3_fixture_state(state.clone());
        for (mode, export) in EXPORT_MODES {
            for viewer in [P0, P1] {
                let at = format!("{mode}, {viewer:?}, {theft:?}, countered {countered}");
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
                if countered && viewer == P1 {
                    // P1 never saw the Bolt in P0's hand, so its cast
                    // receipt names a placeholder.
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
                if think_twice {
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
                    let (placeholders, controllers): (Vec<_>, Vec<_>) = history
                        .iter()
                        .skip(cast_at)
                        .filter_map(|event| match event {
                            CommittedEvent::ZoneChange {
                                object,
                                from: Zone::Stack,
                                controller_before,
                                ..
                            } => {
                                let zone = restored.objects.get(*object).zone;
                                Some((zone == Zone::Command, *controller_before))
                            }
                            _ => None,
                        })
                        .unzip();
                    // Commandeer, Think Twice twice, the Bolt, Counterspell
                    // and Blue Elemental Blast left in this order.
                    assert_eq!(controllers, [P1, P0, P0, P1, P0, P0], "{at}");
                    assert!(placeholders[1], "{at}");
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
