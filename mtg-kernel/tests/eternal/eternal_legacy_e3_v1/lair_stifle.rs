//! Mad Wizard's Lair, the last room of Dungeon of the Mad Mage, offers Stifle
//! and Consign to Memory among the drawn cards. Both can target the room's own
//! ability, which is still on the stack (#1801).

use super::*;

/// `caster` casts Acererak one room before Mad Wizard's Lair, with `cards` on
/// top of the library. Returns the game at the Lair's offer, if there is one,
/// with the drawn cards and Acererak.
fn enter_lair(
    caster: PlayerId,
    cards: [&str; 3],
) -> (GameState, Vec<ObjectId>, ObjectId, Option<Decision>) {
    let [first, second, third] = cards;
    let mut state = game(&[first, second, third, "Island", "Island"]);
    state.active_player = caster;
    state.priority_player = caster;
    let drawn = state.players[caster.index()].library[..3].to_vec();
    in_room(&mut state, caster, MAD_MAGE, 8);
    let acererak = put(&mut state, caster, ACERERAK, Zone::Hand);
    pay_for_acererak(&mut state, caster, acererak);
    let offer = settle(&mut state);
    for &card in drawn.iter().chain([&acererak]) {
        assert_eq!(state.objects.get(card).zone, Zone::Hand);
    }
    (state, drawn, acererak, offer)
}

/// The Lair offers exactly `cards`, at most one of them and none by force.
fn assert_offer(offer: Option<Decision>, caster: PlayerId, source: ObjectId, cards: &[ObjectId]) {
    assert_eq!(
        offer,
        Some(Decision::ChooseEffectTargets {
            player: caster,
            source,
            selected_count: 0,
            min_targets: 0,
            max_targets: 1,
            legal_targets: cards.iter().copied().map(Target::Object).collect(),
            can_finish: true,
        })
    );
}

/// The stack item of `source`, as a target.
fn stack_item(state: &GameState, source: ObjectId) -> Target {
    let mut items = state.stack.iter().filter(|item| item.source == source);
    let item = items.next().expect("the source is on the stack");
    assert!(items.next().is_none());
    Target::StackItem(item.v4.stack_item_id)
}

/// Answers the current choice, after a save and reload if `reload`.
fn answer(state: &mut GameState, reload: bool, action: Action) {
    if reload {
        let decision = next(state);
        *state = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
        assert_eq!(next(state), decision);
    }
    act(state, action);
}

/// Casts `counter` from the Lair's offer at the room's ability, its only legal
/// target. The ability finishes first, so `counter` does nothing.
fn cast_at_the_room(
    state: &mut GameState,
    reload: bool,
    caster: PlayerId,
    acererak: ObjectId,
    counter: ObjectId,
) {
    let ability = stack_item(state, acererak);
    let pick = Action::ChooseEffectTarget(Target::Object(counter));
    answer(state, reload, pick);
    assert_eq!(
        next(state),
        Decision::ChooseTargets {
            player: caster,
            spell: counter,
            remaining: 1,
            legal_targets: vec![ability],
            can_finish: false,
        }
    );
    for target in [
        stack_item(state, counter),
        Target::Object(counter),
        Target::Object(acererak),
        Target::Player(caster),
    ] {
        let mut wrong = state.clone();
        next(&mut wrong);
        let refused = engine::step(&mut wrong, Action::ChooseTarget(target));
        assert!(refused.is_err(), "{target:?}");
    }
    answer(state, reload, Action::ChooseTarget(ability));

    // The room's ability has left the stack, and the spell keeps its target.
    assert!(matches!(
        next(state),
        Decision::CastSpellOrPass { player, .. } if player == caster
    ));
    let [spell] = state.stack.as_slice() else {
        panic!("only the spell is left: {:#?}", state.stack);
    };
    assert_eq!((spell.source, spell.controller), (counter, caster));
    assert_eq!(spell.targets, [ability]);
    finish(state, caster);
    assert_eq!(state.objects.get(counter).zone, Zone::Graveyard);
}

/// Everything resolves, and the dungeon is completed.
fn finish(state: &mut GameState, caster: PlayerId) {
    settled(state);
    let completed = &state.players[caster.index()].dungeon.completed_dungeons;
    assert_eq!(*completed, [MAD_MAGE]);
}

/// Beside another card that can be cast, the list and its check differed, and
/// the game stopped.
#[test]
fn issue1801_mad_wizards_lair_offers_stifle_or_consign_beside_another_card() {
    for counter in ["Stifle", "Consign to Memory"] {
        for caster in [P0, P1] {
            let mut ends = Vec::new();
            for reload in [false, true] {
                let cards = [counter, "Dark Ritual", "Island"];
                let (mut state, drawn, acererak, offer) = enter_lair(caster, cards);
                let [counter, ritual] = [drawn[0], drawn[1]];
                assert_offer(offer, caster, acererak, &[counter, ritual]);

                let mut declined = state.clone();
                answer(&mut declined, reload, Action::FinishEffectSelection);
                finish(&mut declined, caster);
                for card in [counter, ritual] {
                    assert_eq!(declined.objects.get(card).zone, Zone::Hand);
                }

                let mut other = state.clone();
                let pick = Action::ChooseEffectTarget(Target::Object(ritual));
                answer(&mut other, reload, pick);
                finish(&mut other, caster);
                assert_eq!(other.objects.get(ritual).zone, Zone::Graveyard);
                assert_eq!(mana(&other, caster, ManaColor::B), 3);
                assert_eq!(other.objects.get(counter).zone, Zone::Hand);

                cast_at_the_room(&mut state, reload, caster, acererak, counter);
                assert_eq!(state.objects.get(ritual).zone, Zone::Hand);
                ends.push([declined, other, state].map(|state| state.state_hash()));
            }
            assert_eq!(ends[0], ends[1], "the reloaded game ends the same way");
        }
    }
}

/// Alone it wasn't offered. The room's ability is no spell, so Counterspell
/// still isn't.
#[test]
fn issue1801_mad_wizards_lair_offers_stifle_or_consign_alone() {
    for counter in ["Stifle", "Consign to Memory"] {
        for caster in [P0, P1] {
            for reload in [false, true] {
                let cards = ["Counterspell", counter, "Island"];
                let (mut state, drawn, acererak, offer) = enter_lair(caster, cards);
                assert_offer(offer, caster, acererak, &[drawn[1]]);
                cast_at_the_room(&mut state, reload, caster, acererak, drawn[1]);
                assert_eq!(state.objects.get(drawn[0]).zone, Zone::Hand);
            }
        }
    }
}
