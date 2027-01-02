//! A creature that Ghost Vacuum returned is a 1/1 flying Spirit, also after it
//! was phased out (#1591). Exports taken while it is away, once it is back, and
//! under a later Unable to Scream show what the game shows.
use super::{copy_game_starting, hand_card, token_input, EXPORT_MODES};
use crate::card_def::{card_id_by_name, Keywords, Subtype};
use crate::engine::{self, advance_until_decision, issue_and_step_for_test, Action, Decision};
use crate::event::{propose_and_commit, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::state::{object_is_phased_out, GameState, Step, Target, Zone};

const ANGLER: &str = "Gurmag Angler";

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

fn act(state: &mut GameState, action: Action) {
    issue_and_step_for_test(state, action.clone())
        .unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// Answers whatever comes with nothing, until `stop` holds at a priority
/// decision with an empty stack.
fn pass_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..200 {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() && stop(state) => return,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            Decision::ChooseTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            other => panic!("unexpected decision: {other:?}"),
        };
        act(state, action);
    }
    panic!("the expected position never came");
}

fn choose(state: &mut GameState, target: ObjectId) {
    let target = Target::Object(target);
    match advance_until_decision(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&target), "{legal_targets:?}");
            act(state, Action::ChooseTarget(target));
        }
        other => panic!("expected a target, got {other:?}"),
    }
}

/// `me`'s Ghost Vacuum returned the other player's Gurmag Angler. The number of
/// the next effect is far above their count, as after a long game.
fn spirit_game(me: PlayerId) -> (GameState, [Vec<u16>; 2], ObjectId) {
    let mut lists = [vec![id("Island"); 6], vec![id("Island"); 6]];
    let mine = ["Ghost Vacuum", "Talon Gates of Madara", "Unable to Scream"];
    for (slot, name) in lists[me.index()].iter_mut().zip(mine) {
        *slot = id(name);
    }
    lists[me.opponent().index()][0] = id(ANGLER);
    let draws = [vec![me; 3], vec![me.opponent()]].concat();
    let mut state = copy_game_starting(&lists, &draws, me);
    state.engine.next_effect_timestamp = 1_000;

    let vacuum = hand_card(&state, me, id("Ghost Vacuum"));
    let battlefield = ProposedEvent::zone_change(vacuum, Zone::Battlefield);
    propose_and_commit(&mut state, battlefield);
    let angler = hand_card(&state, me.opponent(), id(ANGLER));
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(angler, Zone::Graveyard),
    );
    advance_until_decision(&mut state);
    act(&mut state, Action::ActivateAbility(vacuum, 0));
    choose(&mut state, angler);
    pass_until(&mut state, |_| true);
    assert_eq!(state.objects.get(angler).zone, Zone::Exile);
    state.objects.get_mut(vacuum).tapped = false;
    state.players[me.index()].mana_pool[ManaColor::C.pool_index()] = 6;
    act(&mut state, Action::ActivateAbility(vacuum, 1));
    pass_until(&mut state, |_| true);
    assert_eq!(state.objects.get(angler).controller, me);
    assert_eq!(shown(&state, me), [(1, 1, true, true)]);
    (state, lists, angler)
}

/// Power, toughness, flying and the subtype Spirit of each Gurmag Angler that
/// `me` controls on the battlefield.
fn shown(state: &GameState, me: PlayerId) -> Vec<(i32, i32, bool, bool)> {
    state.players[me.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).card_def == id(ANGLER))
        .map(|object| {
            (
                engine::effective_power(state, object),
                engine::effective_toughness(state, object),
                engine::has_effective_keyword(state, object, Keywords::FLYING),
                engine::has_effective_subtype(state, object, Subtype::Spirit),
            )
        })
        .collect()
}

/// `me`'s next first main phase, after the other player's whole turn.
fn to_next_main(state: &mut GameState, me: PlayerId) {
    pass_until(state, |state| state.active_player != me);
    pass_until(state, |state| {
        state.active_player == me && state.step == Step::Main1
    });
}

/// Exports the game for both players in every mode, and hands over each result.
/// Version 1 may refuse a game, if it refuses `before` too.
fn each_export(
    state: &GameState,
    before: &GameState,
    lists: &[Vec<u16>; 2],
    check: impl Fn(GameState, &str),
) {
    for viewer in [PlayerId::P0, PlayerId::P1] {
        for (mode, export) in EXPORT_MODES {
            let at = format!("{viewer:?}, {mode}");
            match export(&token_input(state, viewer, lists)) {
                Ok(exported) => check(exported.state, &at),
                Err(error) => assert!(
                    mode == "v1" && export(&token_input(before, viewer, lists)).is_err(),
                    "{at}: {error:?}"
                ),
            }
        }
    }
}

#[test]
fn issue1591_exports_keep_a_phased_out_submersible() {
    for me in [PlayerId::P0, PlayerId::P1] {
        let mut lists = [vec![id("Island"); 6], vec![id("Island"); 6]];
        let vehicle = id("Invasion Submersible");
        let gates = id("Talon Gates of Madara");
        lists[me.index()][..2].copy_from_slice(&[vehicle, gates]);
        let mut state = copy_game_starting(&lists, &[me; 2], me);
        let sub = hand_card(&state, me, vehicle);
        let land = hand_card(&state, me, gates);
        propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(sub, Zone::Battlefield),
        );
        pass_until(&mut state, |_| true);
        state.players[me.index()].mana_pool[ManaColor::C.pool_index()] = 3;
        act(&mut state, Action::ActivateAbility(sub, 0));
        pass_until(&mut state, |_| true);
        let before = state.clone();
        act(&mut state, Action::PlayLand(land));
        choose(&mut state, sub);
        pass_until(&mut state, |_| true);
        assert!(object_is_phased_out(&state, sub));
        each_export(&state, &before, &lists, |mut game, at| {
            to_next_main(&mut game, me);
            let back = *game.players[me.index()]
                .battlefield
                .iter()
                .find(|&&object| game.objects.get(object).card_def == vehicle)
                .unwrap();
            assert!(
                engine::object_has_type(&game, back, crate::card_def::CardType::Creature),
                "{at}"
            );
            game.players[me.index()].mana_pool[ManaColor::C.pool_index()] = 3;
            assert!(
                matches!(
                    advance_until_decision(&mut game),
                    Decision::CastSpellOrPass { activatable_abilities, .. }
                        if !activatable_abilities.contains(&(back, 0))
                ),
                "{at}"
            );
        });
    }
}

#[test]
fn issue1591_exports_keep_a_phased_out_spirit() {
    for me in [PlayerId::P0, PlayerId::P1] {
        let (mut state, lists, angler) = spirit_game(me);
        let before = state.clone();
        let gates = hand_card(&state, me, id("Talon Gates of Madara"));
        act(&mut state, Action::PlayLand(gates));
        choose(&mut state, angler);
        pass_until(&mut state, |_| true);
        assert!(object_is_phased_out(&state, angler));

        // Taken while it is away: it phases in as the same Spirit.
        each_export(&state, &before, &lists, |mut game, at| {
            assert!(shown(&game, me).is_empty(), "{me:?}, {at}");
            to_next_main(&mut game, me);
            assert_eq!(shown(&game, me), [(1, 1, true, true)], "{me:?}, {at}");
        });

        to_next_main(&mut state, me);
        assert_eq!(shown(&state, me), [(1, 1, true, true)], "{me:?}");
        each_export(&state, &before, &lists, |game, at| {
            assert_eq!(shown(&game, me), [(1, 1, true, true)], "{me:?}, {at}");
        });

        // A later effect takes flying away and makes it 0/2. An export that
        // mixed up the order would show the 1/1 with flying.
        let aura = hand_card(&state, me, id("Unable to Scream"));
        state.players[me.index()].mana_pool[ManaColor::U.pool_index()] = 1;
        act(&mut state, Action::CastSpell(aura));
        choose(&mut state, angler);
        pass_until(&mut state, |_| true);
        let screaming = shown(&state, me);
        assert!(matches!(screaming[..], [(0, 2, false, _)]), "{screaming:?}");
        each_export(&state, &before, &lists, |game, at| {
            assert_eq!(shown(&game, me), screaming, "{me:?}, {at}");
        });
    }
}
