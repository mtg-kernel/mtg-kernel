//! Grants on a creature land depend on the source of each ability, even
//! when the host loses its printed abilities or changes basic land type.
use super::{rain_slots as check_slots, *};

const ARBOR: &str = "Dryad Arbor";
const ELF: &str = "Llanowar Elves";

fn cast_cauldron(state: &mut GameState, actor: PlayerId) -> ObjectId {
    cast_from_pool(state, actor, "Agatha's Soul Cauldron", &[], 2, &[])
}

fn timestamp(state: &GameState, source: ObjectId) -> u64 {
    state.objects.get(source).v4.layer_timestamp.unwrap()
}

fn remove(state: &mut GameState, source: ObjectId) {
    event::propose_and_commit(state, ProposedEvent::zone_change(source, Zone::Graveyard));
    settled(state);
}

fn check_borrowed_tap(state: &GameState, actor: PlayerId, host: ObjectId, index: u8) {
    let mut loaded = reload_mana_game(state);
    act(&mut loaded, Action::ActivateAbility(host, index));
    assert!(loaded.stack.is_empty());
    assert!(loaded.objects.get(host).tapped);
    assert_eq!(mana(&loaded, actor, ManaColor::G), 1);
}

#[test]
fn cauldron_keeps_the_same_mana_and_nonmana_actions_before_and_after_seas() {
    for actor in [P0, P1] {
        for creature in [ELF, "Surge Engine"] {
            let mut state = game(actor);
            let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
            let cauldron = cast_cauldron(&mut state, actor);
            let donor = borrow_from_cauldron(&mut state, actor, cauldron, arbor, creature);
            // The first branch is the unmodified menu with just the Cauldron.
            for seas in [false, true] {
                let mut branch = reload_mana_game(&state);
                if seas {
                    let aura = cast_from_pool(
                        &mut branch,
                        actor,
                        "Spreading Seas",
                        &[ManaColor::U],
                        1,
                        &[Target::Object(arbor)],
                    );
                    assert!(timestamp(&branch, aura) > timestamp(&branch, cauldron));
                }
                if creature == ELF {
                    check_slots(&mut branch, arbor, &[1]);
                    check_borrowed_tap(&branch, actor, arbor, 1);
                    let moon = alpine_moon_naming(&mut branch, actor.opponent(), ARBOR);
                    check_slots(&mut branch, arbor, &[]);
                    reject_tap(&branch, Action::ActivateAbility(arbor, 1));
                    remove(&mut branch, moon);
                    check_borrowed_tap(&branch, actor, arbor, 1);
                    continue;
                }
                pool(&mut branch, actor, &[ManaColor::U], 0);
                check_slots(&mut branch, arbor, &[1]);
                let mut loaded = reload_mana_game(&branch);
                act(&mut loaded, Action::ActivateAbility(arbor, 1));
                next(&mut loaded);
                assert_eq!(mana(&loaded, actor, ManaColor::U), 0);
                assert!(!loaded.objects.get(arbor).tapped);
                let grant = loaded.stack[0].v4.cauldron_grant.0.unwrap();
                assert_eq!((grant.donor.source, grant.local_index), (donor, 0));
                event::propose_and_commit(
                    &mut loaded,
                    ProposedEvent::zone_change(cauldron, Zone::Graveyard),
                );
                let mut resolving = reload_mana_game(&loaded);
                settled(&mut resolving);
                assert!(engine::has_effective_keyword(
                    &resolving,
                    arbor,
                    Keywords::CANT_BE_BLOCKED,
                ));
                check_slots(&mut resolving, arbor, &[]);
            }
        }
    }
}

#[test]
fn cauldron_uses_its_entry_time_even_when_it_exiles_the_donor_after_alpine_moon() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let cauldron = cast_cauldron(&mut state, actor);
        let before = timestamp(&state, cauldron);
        for early_exile in [true, false] {
            let mut branch = state.clone();
            if early_exile {
                borrow_from_cauldron(&mut branch, actor, cauldron, arbor, "Surge Engine");
            }
            let moon = alpine_moon_naming(&mut branch, actor.opponent(), ARBOR);
            if !early_exile {
                borrow_from_cauldron(&mut branch, actor, cauldron, arbor, "Surge Engine");
            }
            assert_eq!(timestamp(&branch, cauldron), before);
            assert!(timestamp(&branch, moon) > before);
            pool(&mut branch, actor, &[ManaColor::U], 0);
            let mut loaded = reload_mana_game(&branch);
            check_slots(&mut loaded, arbor, &[]);
            reject_tap(&loaded, Action::ActivateAbility(arbor, 1));
            remove(&mut loaded, moon);
            check_slots(&mut loaded, arbor, &[1]);
            act(&mut loaded, Action::ActivateAbility(arbor, 1));
            settled(&mut loaded);
            assert_eq!(mana(&loaded, actor, ManaColor::U), 0);
            assert!(engine::has_effective_keyword(
                &loaded,
                arbor,
                Keywords::CANT_BE_BLOCKED
            ));
        }
    }
}

#[test]
fn a_hidden_bow_keeps_its_slot_between_stage_and_a_later_cauldron() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_copy_in_main(actor, ARBOR);
        let bow = equip_longbow(&mut state, actor, stage);
        let moon = alpine_moon_naming(&mut state, actor.opponent(), ARBOR);
        let cauldron = cast_cauldron(&mut state, actor);
        borrow_from_cauldron(&mut state, actor, cauldron, stage, ELF);
        assert!(timestamp(&state, bow) < timestamp(&state, moon));
        assert!(timestamp(&state, moon) < timestamp(&state, cauldron));
        pool(&mut state, actor, &[], 2);
        check_slots(&mut state, stage, &[2]);
        reject_tap(&state, Action::ActivateAbility(stage, 0));
        reject_tap(&state, Action::ActivateAbility(stage, 1));
        check_borrowed_tap(&state, actor, stage, 2);
        remove(&mut state, moon);
        check_slots(&mut state, stage, &[0, 1, 2]);
        check_borrowed_tap(&state, actor, stage, 2);
    }
}

fn check_shot(state: &GameState, actor: PlayerId, arbor: ObjectId, bow: ObjectId) {
    let mut pending = reload_mana_game(state);
    act(&mut pending, Action::ActivateAbility(arbor, 0));
    let mut targeted = reload_mana_game(&pending);
    act(
        &mut targeted,
        Action::ChooseTarget(Target::Player(actor.opponent())),
    );
    next(&mut targeted);
    assert!(targeted.objects.get(arbor).tapped);
    assert_eq!(targeted.stack.len(), 1);
    assert_eq!(targeted.stack[0].v4.granted_by.unwrap().source, bow);
    event::propose_and_commit(
        &mut targeted,
        ProposedEvent::zone_change(bow, Zone::Graveyard),
    );
    let mut loaded = reload_mana_game(&targeted);
    settled(&mut loaded);
    assert_eq!(loaded.players[actor.opponent().index()].life, 19);
}

#[test]
fn alpine_moon_hides_the_bow_shot_without_rebinding_it_to_rain() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let bow = equip_longbow(&mut state, actor, arbor);
        check_slots(&mut state, arbor, &[0]);
        let mut legal = state.clone();
        act(&mut legal, Action::ActivateAbility(arbor, 0));
        assert!(matches!(next(&mut legal), Decision::ChooseTargets { .. }));

        let moon = alpine_moon_naming(&mut state, actor.opponent(), ARBOR);
        check_slots(&mut state, arbor, &[]);
        // Rain resolves after the removal, so its sacrifice is still live.
        cast_rain(&mut state, actor);
        let mut loaded = reload_mana_game(&state);
        assert_eq!(
            loaded.objects.get(bow).v4.attached_to.unwrap().object,
            arbor
        );
        check_slots(&mut loaded, arbor, &[RAIN_WITH_GRANT]);
        reject_tap(&loaded, Action::ActivateAbility(arbor, 0));
        let mut stale = loaded.clone();
        stale.engine.pending_activation = legal.engine.pending_activation;
        let mut forged = reload_mana_game(&stale);
        assert!(matches!(
            engine::advance_until_decision(&mut forged),
            Decision::Halted { source, .. } if source == arbor
        ));
        assert!(!forged.objects.get(arbor).tapped);
        assert!(forged.stack.is_empty());

        let mut sacrificing = loaded.clone();
        act(
            &mut sacrificing,
            Action::ActivateAbility(arbor, RAIN_WITH_GRANT),
        );
        assert_eq!(sacrificing.objects.get(arbor).zone, Zone::Graveyard);
        assert_eq!(mana(&sacrificing, actor, ManaColor::B), 1);
        remove(&mut loaded, moon);
        check_slots(&mut loaded, arbor, &[0, RAIN_WITH_GRANT]);
        check_shot(&loaded, actor, arbor, bow);
    }
}

#[test]
fn longbow_uses_the_surviving_attachment_and_refreshes_when_moved() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let first = equip_longbow(&mut state, actor, arbor);
        let moon = alpine_moon_naming(&mut state, actor.opponent(), ARBOR);
        assert!(timestamp(&state, first) < timestamp(&state, moon));
        check_slots(&mut state, arbor, &[]);

        let mut pair = state.clone();
        let second = equip_longbow(&mut pair, actor, arbor);
        assert!(timestamp(&pair, second) > timestamp(&pair, moon));
        check_slots(&mut pair, arbor, &[0]);
        check_shot(&pair, actor, arbor, second);
        remove(&mut pair, second);
        check_slots(&mut pair, arbor, &[]);

        let elf = put(&mut state, actor, ELF, Zone::Battlefield);
        equip_bow(&mut state, actor, first, elf);
        let moved = timestamp(&state, first);
        assert!(moved > timestamp(&state, moon));
        equip_bow(&mut state, actor, first, arbor);
        assert!(timestamp(&state, first) > moved);
        check_slots(&mut state, arbor, &[0]);
        check_shot(&state, actor, arbor, first);
        put(
            &mut state,
            actor.opponent(),
            "Tsabo's Web",
            Zone::Battlefield,
        );
        act(&mut state, Action::ActivateAbility(arbor, 0));
        act(
            &mut state,
            Action::ChooseTarget(Target::Player(actor.opponent())),
        );
        settled(&mut state);
        check_web_untap(&mut state, actor, arbor, true);
    }
}
