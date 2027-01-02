//! An Aura that needs a color comes back because the Portable Hole that exiled
//! it was destroyed (#1864). Exports taken before and after that go on like the
//! game: the Aura is in the graveyard, and never in play without a color.
use super::{copy_game_starting, hand_card, token_input, EXPORT_MODES};
use crate::card_def::card_id_by_name;
use crate::engine::{advance_until_decision, issue_and_step_for_test, Action, Decision};
use crate::event::{propose_and_commit, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::state::{GameState, Target, Zone};

const HOLE: &str = "Portable Hole";
const DISENCHANT: &str = "Disenchant";

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

fn act(state: &mut GameState, action: Action) {
    issue_and_step_for_test(state, action.clone())
        .unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// The one card called `name` in `cards`.
fn find(state: &GameState, cards: &[ObjectId], name: &str) -> Option<ObjectId> {
    let mut cards = cards.iter().copied();
    cards.find(|&card| state.objects.get(card).card_def == id(name))
}

/// `me` casts `name` with floating mana, and it resolves. It or its ability takes
/// `target`. Any other question fails the test.
fn cast(state: &mut GameState, me: PlayerId, name: &str, target: ObjectId) {
    state.players[me.index()].mana_pool[ManaColor::W.pool_index()] = 2;
    let spell = hand_card(state, me, id(name));
    act(state, Action::CastSpell(spell));
    let target = Target::Object(target);
    for _ in 0..40 {
        let action = match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target), "{legal_targets:?}");
                Action::ChooseTarget(target)
            }
            other => panic!("unexpected decision: {other:?}"),
        };
        act(state, action);
    }
    panic!("{name} never resolved");
}

/// `me` destroys their own Hole.
fn destroy_the_hole(state: &mut GameState, me: PlayerId) {
    let hole = find(state, &state.players[me.index()].battlefield, HOLE).unwrap();
    cast(state, me, DISENCHANT, hole);
}

/// The Aura is in its owner's graveyard, and nothing enchants its old host.
fn assert_gone(state: &GameState, owner: PlayerId, [aura, host]: [&str; 2], at: &str) {
    let owner = &state.players[owner.index()];
    assert!(find(state, &owner.graveyard, aura).is_some(), "{at}");
    assert!(find(state, &owner.battlefield, aura).is_none(), "{at}");
    let host = find(state, &owner.battlefield, host).unwrap();
    assert!(state.objects.get(host).attachments.is_empty(), "{at}");
}

/// Hands over each export that is given, and returns how many there were.
fn each_export(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    check: impl Fn(GameState, PlayerId, &str),
) -> usize {
    let mut exports = 0;
    for viewer in [PlayerId::P0, PlayerId::P1] {
        for (mode, export) in EXPORT_MODES {
            if let Ok(out) = export(&token_input(state, viewer, lists)) {
                check(out.state, viewer, &format!("{viewer:?}, {mode}"));
                exports += 1;
            }
        }
    }
    exports
}

#[test]
fn issue1864_exports_never_hold_a_returned_aura_without_its_color() {
    for names in [
        ["Utopia Sprawl", "Forest"],
        ["Benevolent Blessing", "Llanowar Elves"],
    ] {
        for me in [PlayerId::P0, PlayerId::P1] {
            let them = me.opponent();
            let mut lists = [vec![id("Island"); 6], vec![id("Island"); 6]];
            lists[me.index()][..2].copy_from_slice(&[id(HOLE), id(DISENCHANT)]);
            lists[them.index()][..2].copy_from_slice(&names.map(id));
            let draws = [me, me, them, them];
            let mut state = copy_game_starting(&lists, &draws, me);
            let [aura, host] = names.map(|name| hand_card(&state, them, id(name)));
            for card in [host, aura] {
                let entry = ProposedEvent::zone_change(card, Zone::Battlefield);
                propose_and_commit(&mut state, entry);
            }
            let [from, to] = [aura, host].map(|card| state.objects.get(card).zone_change_count);
            state.attach_object_exact(aura, from, host, to).unwrap();
            state.objects.get_mut(aura).v4.chosen_color = Some(ManaColor::R);

            cast(&mut state, me, HOLE, aura);
            assert_eq!(state.objects.get(aura).zone, Zone::Exile);
            // Only `me` sees the Disenchant in their hand.
            each_export(&state, &lists, |mut game, viewer, at| {
                if viewer == me {
                    destroy_the_hole(&mut game, me);
                    assert_gone(&game, them, names, &format!("{names:?}, before, {at}"));
                }
            });

            destroy_the_hole(&mut state, me);
            assert_gone(&state, them, names, &format!("{names:?}, {me:?}"));
            let exports = each_export(&state, &lists, |mut game, _, at| {
                advance_until_decision(&mut game);
                assert_gone(&game, them, names, &format!("{names:?}, after, {at}"));
            });
            assert!(exports > 0, "{names:?}, {me:?}");
        }
    }
}
