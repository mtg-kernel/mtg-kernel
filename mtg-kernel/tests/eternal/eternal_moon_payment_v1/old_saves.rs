//! Games saved before #1442 and #1496 in the middle of a decision that
//! rests on something those correct. The loaded game stops before the next answer,
//! or takes back an unpaid cast as it does in any game. A splice question is
//! asked again with the options there are now. A decision that only stands beside
//! such a thing goes on, and so does a new save at the same place.
use super::*;
use mtg_kernel::combat_damage_v1::enable_foundations_combat_v1;
use mtg_kernel::engine::{CastMode, CostKind};
use mtg_kernel::state::ObjectLinkV4;

const FOUNDRY: &str = "Mishra's Foundry";
/// Whether another way to answer is there, and whether the game is a new one.
const CASES: [(bool, bool); 3] = [(false, false), (true, false), (true, true)];

/// Loads `old`, which is in the middle of a decision. The game stops with
/// `source` in its error, nothing has happened, and it takes no `answer`.
fn stops(old: &GameState, source: ObjectId, answer: Action) {
    let mut loaded = reload_mana_game(old);
    for _ in 0..2 {
        assert_eq!(
            engine::advance_until_decision(&mut loaded),
            Decision::Halted {
                mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                source,
            }
        );
    }
    assert!(engine::step(&mut loaded, answer).is_err());
    check_untouched(old, &loaded);
    assert!(loaded.players == old.players);
    assert!(loaded.objects == old.objects);
    assert!(loaded.stack == old.stack);
}

/// Nothing was committed since `old`.
fn check_untouched(old: &GameState, loaded: &GameState) {
    let [before, after] = [old, loaded].map(|state| state.engine.event_history.len());
    assert_eq!(before, after);
}

/// `owner`'s first main phase, with their Seat of the Synod that the other
/// player's Oko made an Elk under the other player's `setter`.
fn elk_under(owner: PlayerId, setter: &str) -> (GameState, ObjectId) {
    let opponent = opponent_of(owner);
    let mut state = game(opponent);
    let elk = put(&mut state, owner, SEAT, Zone::Battlefield);
    cast_setter(&mut state, opponent, setter);
    let oko = cast_oko(&mut state, opponent);
    make_elk(&mut state, oko, elk);
    pass_until(&mut state, |state| {
        state.active_player == owner && state.step == Step::Main1
    });
    check_elk(&state, elk, setter);
    (state, elk)
}

/// Plays on up to the decision to save. Before #1496 the Elk had the setter's
/// land type and mana. Without its record, so that it is still a land, it has
/// them now too. `new` plays on with the record.
fn play_with_elk(state: &mut GameState, new: bool, play: impl FnOnce(&mut GameState)) {
    fn elks(state: &mut GameState) -> &mut Vec<(ObjectLinkV4, u64)> {
        &mut state.eternal_v1.as_mut().expect("an Elk").e5a.elks
    }
    if new {
        return play(state);
    }
    let record = std::mem::take(elks(state));
    assert_eq!(record.len(), 1);
    play(state);
    *elks(state) = record;
}

/// Daze is resolving and asks for {1}. Only the Elk could pay, so the game
/// stops there: Lightning Bolt is neither countered nor let through, and nobody
/// gets priority. With a Mountain the player answers as usual.
#[test]
fn issue1496_an_old_save_at_dazes_question_stops() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        for (mountain, new) in CASES {
            let (mut state, _) = elk_under(actor, MOON);
            let mountain = mountain.then(|| put(&mut state, actor, "Mountain", Zone::Battlefield));
            let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
            let daze = put(&mut state, opponent, "Daze", Zone::Hand);
            play_with_elk(&mut state, new, |state| {
                pool(state, actor, &[ManaColor::R], 0);
                cast(state, bolt, &[Target::Player(opponent)]);
                next(state);
                act(state, Action::Pass);
                pool(state, opponent, &[ManaColor::U], 1);
                cast(state, daze, &[Target::Object(bolt)]);
                match settle(state) {
                    Some(Decision::ChooseEffectBoolean { player, .. }) => {
                        assert_eq!(player, actor);
                    }
                    other => panic!("expected Daze's question, got {other:?}"),
                }
            });
            let Some(mountain) = mountain else {
                for pays in [false, true] {
                    stops(&state, daze, Action::ChooseEffectBoolean(pays));
                }
                continue;
            };
            for (pays, life) in [(false, 20), (true, 17)] {
                let mut loaded = reload_mana_game(&state);
                act(&mut loaded, Action::ChooseEffectBoolean(pays));
                settled(&mut loaded);
                assert_eq!(loaded.objects.get(mountain).tapped, pays);
                assert_eq!(loaded.objects.get(bolt).zone, Zone::Graveyard);
                assert_eq!(loaded.players[opponent.index()].life, life);
            }
        }
    }
}

/// Gurmag Angler attacks past Archon of Absolution, which costs {1}. Only the
/// Elk could pay, so the game stops before the attack is declared.
#[test]
fn issue1496_an_old_save_at_an_attack_target_stops() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        for (mountain, new) in CASES {
            let (mut state, _) = elk_under(actor, MOON);
            let mountain = mountain.then(|| put(&mut state, actor, "Mountain", Zone::Battlefield));
            let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
            put(
                &mut state,
                opponent,
                "Archon of Absolution",
                Zone::Battlefield,
            );
            play_with_elk(&mut state, new, |state| {
                pass_until(state, |state| state.step == Step::DeclareAttackers);
                act(state, Action::DeclareAttackers(vec![angler]));
                match next(state) {
                    Decision::ChooseAttackTarget {
                        attacker,
                        candidates,
                        ..
                    } => {
                        assert_eq!(attacker, angler);
                        // The player or Oko.
                        assert_eq!(candidates.len(), 2);
                    }
                    other => panic!("expected whom to attack, got {other:?}"),
                }
            });
            let attack = Action::ChooseAttackTarget(Target::Player(opponent));
            let Some(mountain) = mountain else {
                stops(&state, ObjectId(0), attack);
                continue;
            };
            let mut loaded = reload_mana_game(&state);
            act(&mut loaded, attack);
            settled(&mut loaded);
            assert_eq!(loaded.engine.combat.attackers, [angler]);
            assert!(loaded.objects.get(mountain).tapped);
            pass_until(&mut loaded, |state| state.step == Step::Main2);
            assert_eq!(loaded.players[opponent.index()].life, 15);
        }
    }
}

/// Gush returns two Islands to hand. The Elk was chosen as one of them and is
/// none, so the game stops with nothing returned. If a real Island was chosen,
/// the choice of the second one goes on.
#[test]
fn issue1496_an_old_save_with_the_elk_chosen_for_gush_stops() {
    for actor in [P0, P1] {
        for (real_first, new) in CASES {
            let (mut state, elk) = elk_under(actor, HARBINGER);
            let islands = [(); 3].map(|()| put(&mut state, actor, "Island", Zone::Battlefield));
            if !real_first {
                let extra = islands[2];
                let gone = ProposedEvent::zone_change(extra, Zone::Graveyard);
                event::propose_and_commit(&mut state, gone);
            }
            let gush = put(&mut state, actor, "Gush", Zone::Hand);
            play_with_elk(&mut state, new, |state| {
                cast(state, gush, &[]);
                let first = if real_first { islands[0] } else { elk };
                for (left, pick) in [(2, Some(first)), (1, None)] {
                    match next(state) {
                        Decision::ChooseCostTargets {
                            source,
                            cost_kind,
                            remaining,
                            candidates,
                            ..
                        } => {
                            assert_eq!((source, remaining), (gush, left));
                            assert_eq!(cost_kind, CostKind::ReturnPermanentsToHand);
                            assert!(candidates.contains(&islands[1]));
                        }
                        other => panic!("expected an Island to return, got {other:?}"),
                    }
                    if let Some(pick) = pick {
                        act(state, Action::ChooseCostTarget(pick));
                    }
                }
            });
            let second = Action::ChooseCostTarget(islands[1]);
            if !real_first {
                stops(&state, gush, second);
                continue;
            }
            let mut loaded = reload_mana_game(&state);
            act(&mut loaded, second);
            settled(&mut loaded);
            for (land, zone) in [
                (islands[0], Zone::Hand),
                (islands[1], Zone::Hand),
                (islands[2], Zone::Battlefield),
                (elk, Zone::Battlefield),
                (gush, Zone::Graveyard),
            ] {
                assert_eq!(loaded.objects.get(land).zone, zone);
            }
        }
    }
}

/// Bitter Triumph waits for the card to discard, and only the Elk could pay
/// the {1} that is still due. The game stops with nothing discarded.
#[test]
fn issue1496_an_old_save_at_bitter_triumphs_discard_stops() {
    for actor in [P0, P1] {
        for (mountain, new) in CASES {
            let (mut state, _) = elk_under(actor, MOON);
            let mountain = mountain.then(|| put(&mut state, actor, "Mountain", Zone::Battlefield));
            let angler = put(&mut state, actor, "Gurmag Angler", Zone::Battlefield);
            let cards = ["Forest", "Plains"].map(|name| put(&mut state, actor, name, Zone::Hand));
            let triumph = put(&mut state, actor, "Bitter Triumph", Zone::Hand);
            play_with_elk(&mut state, new, |state| {
                pool(state, actor, &[ManaColor::B], 0);
                cast(state, triumph, &[]);
                loop {
                    match next(state) {
                        // The discard, not 3 life.
                        Decision::ChooseCastMode { .. } => {
                            act(state, Action::ChooseCastMode(CastMode::Normal));
                        }
                        Decision::ChooseTargets { .. } => {
                            act(state, Action::ChooseTarget(Target::Object(angler)));
                        }
                        Decision::Discard { choices, .. } => {
                            assert!(cards.iter().all(|card| choices.contains(card)));
                            break;
                        }
                        other => panic!("expected the card to discard, got {other:?}"),
                    }
                }
            });
            let discard = Action::Discard(vec![cards[0]]);
            let Some(mountain) = mountain else {
                stops(&state, triumph, discard);
                continue;
            };
            let mut loaded = reload_mana_game(&state);
            act(&mut loaded, discard);
            settled(&mut loaded);
            assert!(loaded.objects.get(mountain).tapped);
            assert_eq!(loaded.players[actor.index()].mana_pool, [0; 6]);
            assert_eq!(loaded.objects.get(angler).zone, Zone::Graveyard);
            assert_eq!(loaded.objects.get(cards[0]).zone, Zone::Graveyard);
            assert_eq!(loaded.objects.get(cards[1]).zone, Zone::Hand);
        }
    }
}

/// Fireblast needs two Mountains to sacrifice, and the Elk is none. As in any
/// game, a cast that became impossible before anything was paid is taken back:
/// the card is in hand again as a new object, nothing was paid, the spell below
/// it stays, and the active player has priority.
#[test]
fn issue1496_an_old_save_at_fireblasts_sacrifice_takes_the_cast_back() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        for active in [actor, opponent] {
            for (second, new) in CASES {
                let (mut state, elk) = elk_under(actor, MOON);
                let mountain = put(&mut state, actor, "Mountain", Zone::Battlefield);
                let second = second.then(|| put(&mut state, actor, "Mountain", Zone::Battlefield));
                let bolt = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
                let fireblast = put(&mut state, actor, "Fireblast", Zone::Hand);
                if active == opponent {
                    pass_until(&mut state, |state| {
                        state.active_player == opponent && state.step == Step::Main1
                    });
                    act(&mut state, Action::Pass);
                    next(&mut state);
                }
                assert_eq!(state.priority_player, actor);
                pool(&mut state, actor, &[ManaColor::R], 0);
                cast(&mut state, bolt, &[Target::Player(opponent)]);
                next(&mut state);
                let below = state.stack.clone();
                assert_eq!(below.len(), 1);
                play_with_elk(&mut state, new, |state| {
                    cast(state, fireblast, &[Target::Player(opponent)]);
                    match next(state) {
                        Decision::ChooseCostTargets {
                            source, candidates, ..
                        } => {
                            assert_eq!(source, fireblast);
                            assert!(candidates.contains(&mountain));
                        }
                        other => panic!("expected a Mountain to sacrifice, got {other:?}"),
                    }
                });

                let mut loaded = reload_mana_game(&state);
                if second.is_some() {
                    act(&mut loaded, Action::ChooseCostTarget(mountain));
                    settled(&mut loaded);
                    assert_eq!(loaded.objects.get(mountain).zone, Zone::Graveyard);
                    assert_eq!(loaded.objects.get(fireblast).zone, Zone::Graveyard);
                    assert_eq!(loaded.players[opponent.index()].life, 13);
                    continue;
                }
                match next(&mut loaded) {
                    Decision::CastSpellOrPass { player, .. } => assert_eq!(player, active),
                    other => panic!("expected priority, got {other:?}"),
                }
                check_untouched(&state, &loaded);
                assert!(loaded.stack == below);
                let [cast_card, card] = [&state, &loaded].map(|state| state.objects.get(fireblast));
                assert_eq!((cast_card.zone, card.zone), (Zone::Stack, Zone::Hand));
                assert_eq!(card.zone_change_count, cast_card.zone_change_count + 1);
                for land in [mountain, elk] {
                    let live = loaded.objects.get(land);
                    assert_eq!((live.zone, live.tapped), (Zone::Battlefield, false));
                }
                assert_eq!(loaded.players[actor.index()].mana_pool, [0; 6]);

                settled(&mut loaded);
                assert_eq!(loaded.objects.get(bolt).zone, Zone::Graveyard);
                assert_eq!(loaded.objects.get(fireblast).zone, Zone::Hand);
                assert_eq!(loaded.players[opponent.index()].life, 17);
            }
        }
    }
}

/// `actor`'s first main phase, with their animated Mishra's Foundry under
/// Witness Protection. The Aura is newer, so the Foundry is no artifact.
fn protected_foundry(actor: PlayerId) -> (GameState, ObjectId) {
    let mut state = game(actor);
    let foundry = put(&mut state, actor, FOUNDRY, Zone::Battlefield);
    animate_and_protect(&mut state, actor, foundry);
    (state, foundry)
}

/// The Foundry's controller animates it in `actor`'s main phase. Then `actor`
/// casts Witness Protection on it.
fn animate_and_protect(state: &mut GameState, actor: PlayerId, foundry: ObjectId) {
    let controller = state.objects.get(foundry).controller;
    if controller != actor {
        act(state, Action::Pass);
    }
    pool(state, controller, &[], 2);
    act(state, Action::ActivateAbility(foundry, 0));
    settled(state);
    assert!(engine::object_has_type(state, foundry, CardType::Artifact));
    let host = [Target::Object(foundry)];
    let blue = [ManaColor::U];
    cast_from_pool(state, actor, "Witness Protection", &blue, 0, &host);
    assert!(!engine::object_has_type(state, foundry, CardType::Artifact));
}

/// Makes the Foundry's animation newer than Witness Protection. Before #1442
/// the Foundry was no artifact then either. It is one now.
fn animate_later(state: &mut GameState, foundry: ObjectId) {
    let timestamp = state.engine.next_effect_timestamp;
    state.engine.next_effect_timestamp += 1;
    state.objects.get_mut(foundry).v4.animation_timestamp = Some(timestamp);
    assert!(engine::object_has_type(state, foundry, CardType::Artifact));
}

/// Nettlecyst's Germ deals its damage to two blockers. It counts the Foundry
/// too, so its power is wrong in the old save, and the game stops with no
/// damage dealt. The assignment of a creature whose power is right goes on.
#[test]
fn issue1442_an_old_save_that_assigns_the_wrong_damage_stops() {
    for actor in [P0, P1] {
        for (other_attacker, new) in [(false, false), (true, false), (false, true)] {
            let (mut state, foundry) = protected_foundry(actor);
            enable_foundations_combat_v1(&mut state).unwrap();
            let cyst = cast_from_pool(&mut state, actor, "Nettlecyst", &[], 3, &[]);
            let host = state.objects.get(cyst).v4.attached_to;
            let germ = host.expect("living weapon").object;
            state.objects.get_mut(germ).summoning_sick = false;
            // Nettlecyst itself and Witness Protection.
            assert_eq!(engine::effective_power(&state, germ), 2);
            if new {
                animate_later(&mut state, foundry);
                assert_eq!(engine::effective_power(&state, germ), 3);
            }
            let attacker = if other_attacker {
                put(&mut state, actor, "Gurmag Angler", Zone::Battlefield)
            } else {
                germ
            };
            let blockers = [(); 2].map(|()| {
                put(
                    &mut state,
                    opponent_of(actor),
                    "Gurmag Angler",
                    Zone::Battlefield,
                )
            });
            pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
            act(&mut state, Action::DeclareAttackers(vec![attacker]));
            settled(&mut state);
            while !matches!(next(&mut state), Decision::DeclareBlockers { .. }) {
                act(&mut state, Action::Pass);
            }
            let blocks = blockers.map(|blocker| (blocker, attacker)).to_vec();
            act(&mut state, Action::DeclareBlockers(blocks));
            while !matches!(next(&mut state), Decision::ChooseCombatDamageRange { .. }) {
                act(&mut state, Action::Pass);
            }

            let most = Action::ChooseCombatDamageRange { upper_half: true };
            if !new {
                animate_later(&mut state, foundry);
            }
            if !new && !other_attacker {
                stops(&state, ObjectId(0), most);
                continue;
            }
            let mut loaded = reload_mana_game(&state);
            while matches!(next(&mut loaded), Decision::ChooseCombatDamageRange { .. }) {
                act(&mut loaded, most.clone());
            }
            settled(&mut loaded);
            let [first, second] = blockers.map(|blocker| loaded.objects.get(blocker));
            if other_attacker {
                // Five damage to one of them.
                assert_ne!(first.zone, second.zone);
            } else {
                assert_eq!(first.damage + second.damage, 3);
            }
        }
    }
}

/// Kaldra Compleat's Germ tramples over the creature that blocks it. If that is
/// Nettlecyst's Germ, the old save counts too little damage as lethal, because
/// the Foundry makes the blocker bigger. The game stops with no damage dealt.
/// Llanowar Elves are as big as before, so that assignment goes on.
#[test]
fn issue1442_an_old_save_that_tramples_with_too_little_lethal_damage_stops() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        for (elves_block, new) in CASES.into_iter().chain([(false, true)]) {
            let mut state = game(opponent);
            enable_foundations_combat_v1(&mut state).unwrap();
            let cyst = cast_from_pool(&mut state, opponent, "Nettlecyst", &[], 3, &[]);
            let host = state.objects.get(cyst).v4.attached_to;
            let blocking_germ = host.expect("living weapon").object;
            let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Battlefield);
            let foundry = put(&mut state, opponent, FOUNDRY, Zone::Battlefield);
            pass_until(&mut state, |state| {
                state.active_player == actor && state.step == Step::Main1
            });
            animate_and_protect(&mut state, actor, foundry);
            assert_eq!(engine::effective_toughness(&state, blocking_germ), 1);
            if new {
                animate_later(&mut state, foundry);
                assert_eq!(engine::effective_toughness(&state, blocking_germ), 2);
            }
            let kaldra = cast_from_pool(&mut state, actor, "Kaldra Compleat", &[], 7, &[]);
            let host = state.objects.get(kaldra).v4.attached_to;
            let germ = host.expect("living weapon").object;
            pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
            act(&mut state, Action::DeclareAttackers(vec![germ]));
            settled(&mut state);
            while !matches!(next(&mut state), Decision::DeclareBlockers { .. }) {
                act(&mut state, Action::Pass);
            }
            let blocker = if elves_block { elves } else { blocking_germ };
            act(&mut state, Action::DeclareBlockers(vec![(blocker, germ)]));
            while !matches!(next(&mut state), Decision::ChooseCombatDamageRange { .. }) {
                act(&mut state, Action::Pass);
            }
            let lethal = if new && !elves_block { 2 } else { 1 };
            match next(&mut state) {
                Decision::ChooseCombatDamageRange {
                    recipient,
                    minimum,
                    maximum,
                    ..
                } => {
                    assert_eq!(recipient, Target::Object(blocker));
                    assert_eq!((minimum, maximum), (lethal, 5));
                }
                other => panic!("expected the damage for the blocker, got {other:?}"),
            }

            let least = Action::ChooseCombatDamageRange { upper_half: false };
            if !new {
                animate_later(&mut state, foundry);
            }
            if !new && !elves_block {
                stops(&state, ObjectId(0), least);
                continue;
            }
            let mut loaded = reload_mana_game(&state);
            while matches!(next(&mut loaded), Decision::ChooseCombatDamageRange { .. }) {
                act(&mut loaded, least.clone());
            }
            settled(&mut loaded);
            assert_ne!(loaded.objects.get(blocker).zone, Zone::Battlefield);
            assert_eq!(loaded.players[opponent.index()].life, 20 - (5 - lethal));
        }
    }
}

/// Treetop Village's later animation tramples over Witness Protection, which it
/// didn't before #1442. Nobody blocks it, so that changes nothing. A game saved
/// while Gurmag Angler divides its damage between two blockers goes on, as a new
/// save does.
#[test]
fn issue1442_an_old_save_with_an_unblocked_trampler_plays_on() {
    const ANGLER: &str = "Gurmag Angler";
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        let mut state = game(actor);
        enable_foundations_combat_v1(&mut state).unwrap();
        let village = put(&mut state, actor, "Treetop Village", Zone::Battlefield);
        let angler = put(&mut state, actor, ANGLER, Zone::Battlefield);
        let blockers = [(); 2].map(|()| put(&mut state, opponent, ANGLER, Zone::Battlefield));
        let aura = put(&mut state, actor, "Witness Protection", Zone::Graveyard);
        let replenish = put(&mut state, actor, "Replenish", Zone::Hand);
        // Teferi's +1 lets Replenish return the Aura in response.
        let colors = [ManaColor::W, ManaColor::U];
        let teferi = cast_from_pool(&mut state, actor, "Teferi, Time Raveler", &colors, 1, &[]);
        act(&mut state, Action::ActivateAbility(teferi, 0));
        settled(&mut state);
        for resolves in [true, false] {
            pool(&mut state, actor, &[ManaColor::G], 1);
            act(&mut state, Action::ActivateAbility(village, 0));
            if resolves {
                settled(&mut state);
            }
        }
        pool(&mut state, actor, &[ManaColor::W], 3);
        cast(&mut state, replenish, &[]);
        let host = Target::Object(village);
        match settle(&mut state) {
            Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
                assert!(legal_targets.contains(&host));
                act(&mut state, Action::ChooseEffectTarget(host));
            }
            other => panic!("expected the Aura's host, got {other:?}"),
        }
        settled(&mut state);
        assert_eq!(state.objects.get(village).attachments, [aura]);
        assert_eq!(engine::effective_power(&state, village), 3);

        pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
        act(&mut state, Action::DeclareAttackers(vec![village, angler]));
        settled(&mut state);
        while !matches!(next(&mut state), Decision::DeclareBlockers { .. }) {
            act(&mut state, Action::Pass);
        }
        let blocks = blockers.map(|blocker| (blocker, angler)).to_vec();
        act(&mut state, Action::DeclareBlockers(blocks));
        while !matches!(next(&mut state), Decision::ChooseCombatDamageRange { .. }) {
            act(&mut state, Action::Pass);
        }

        let mut old = serde_json::to_value(&state).unwrap();
        let damage = &mut old["engine"]["combat"]["foundations_v1"]["pending"]["creatures"][0];
        assert_eq!(damage["recipients"].as_array().unwrap().len(), 1);
        assert_eq!(damage["trample"], true);
        damage["trample"] = false.into();
        let old: GameState = serde_json::from_value(old).unwrap();
        for mut loaded in [old, reload_mana_game(&state)] {
            let most = Action::ChooseCombatDamageRange { upper_half: true };
            while matches!(next(&mut loaded), Decision::ChooseCombatDamageRange { .. }) {
                act(&mut loaded, most.clone());
            }
            settled(&mut loaded);
            // Five damage to one of them.
            let [first, second] = blockers.map(|blocker| loaded.objects.get(blocker).zone);
            assert_ne!(first, second);
            assert_eq!(loaded.objects.get(village).zone, Zone::Battlefield);
            assert_eq!(loaded.players[opponent.index()].life, 17);
        }
    }
}

/// Guardian Scalelord's trigger returns an Aura, which can go on more than one
/// permanent. Zoetic Glyph enchants an artifact, and the Foundry is one more
/// than the old save offers, so the game stops with the Aura in the graveyard.
/// Rancor enchants a creature, and those are the same as before.
#[test]
fn issue1442_an_old_save_with_a_new_host_for_an_aura_stops() {
    for actor in [P0, P1] {
        for (rancor, new) in [(false, false), (true, false), (false, true)] {
            let (mut state, foundry) = protected_foundry(actor);
            let spear = put(&mut state, actor, "Shadowspear", Zone::Battlefield);
            let seat = put(&mut state, actor, SEAT, Zone::Battlefield);
            let scalelord = put(&mut state, actor, "Guardian Scalelord", Zone::Battlefield);
            let name = if rancor { "Rancor" } else { "Zoetic Glyph" };
            let aura = put(&mut state, actor, name, Zone::Graveyard);
            if new {
                animate_later(&mut state, foundry);
            }
            pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
            act(&mut state, Action::DeclareAttackers(vec![scalelord]));
            match settle(&mut state) {
                Some(Decision::ChooseTargets { legal_targets, .. }) => {
                    assert!(legal_targets.contains(&Target::Object(aura)));
                    act(&mut state, Action::ChooseTarget(Target::Object(aura)));
                }
                other => panic!("expected the trigger's target, got {other:?}"),
            }
            let hosts = match settle(&mut state) {
                Some(Decision::ChooseEffectTargets { legal_targets, .. }) => legal_targets,
                other => panic!("expected the Aura's host, got {other:?}"),
            };
            let mut expected = if rancor {
                vec![foundry, scalelord]
            } else {
                vec![spear, seat]
            };
            if new {
                expected.push(foundry);
            }
            assert_eq!(hosts.len(), expected.len());
            for &host in &expected {
                assert!(hosts.contains(&Target::Object(host)));
            }

            if !new {
                animate_later(&mut state, foundry);
            }
            let host = *expected.last().unwrap();
            let attach = Action::ChooseEffectTarget(Target::Object(host));
            if !new && !rancor {
                stops(&state, scalelord, attach);
                continue;
            }
            let mut loaded = reload_mana_game(&state);
            act(&mut loaded, attach);
            settled(&mut loaded);
            assert_eq!(loaded.objects.get(aura).zone, Zone::Battlefield);
            assert!(loaded.objects.get(host).attachments.contains(&aura));
        }
    }
}

// ---- Splice ---------------------------------------------------------------------------

const RITUAL: &str = "Desperate Ritual";

/// What a Ritual can splice with eight mana, from three more and a Through the
/// Breach in hand: the number of Rituals, and 16 more with the Breach.
const EIGHT_MANA: [u16; 6] = [0, 1, 2, 3, 16, 17];
/// The same with seven mana.
const SEVEN_MANA: [u16; 4] = [0, 1, 2, 16];

/// Puts `spell`, three Desperate Rituals and a Through the Breach into
/// `actor`'s hand.
fn splice_hand(state: &mut GameState, actor: PlayerId, spell: &str) -> ObjectId {
    for name in [RITUAL, RITUAL, RITUAL, "Through the Breach"] {
        put(state, actor, name, Zone::Hand);
    }
    put(state, actor, spell, Zone::Hand)
}

/// What the paid `spell` splices.
fn spliced(state: &mut GameState, spell: ObjectId) -> u16 {
    assert!(matches!(next(state), Decision::CastSpellOrPass { .. }));
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, spell);
    state.stack[0].v4.x_value
}

/// What each option of the open splice question splices.
fn splice_options(state: &GameState, spell: ObjectId) -> Vec<u16> {
    let mut state = state.clone();
    let count = match next(&mut state) {
        Decision::ChooseEffectOption {
            source,
            option_count,
            ..
        } => {
            assert_eq!(source, spell);
            option_count
        }
        other => panic!("expected the splice question, got {other:?}"),
    };
    (0..count)
        .map(|option| {
            let mut chosen = state.clone();
            act(&mut chosen, Action::ChooseEffectOption(option));
            spliced(&mut chosen, spell)
        })
        .collect()
}

/// A Ritual asks what to splice when seven Mountains and the Elk could pay. A
/// save doesn't hold the options, so the loaded game asks with those the
/// Mountains pay. Option 3 is the Breach then instead of three Rituals. A splice
/// that was already chosen is saved itself, not as the number of its option: the
/// Breach stays the Breach, and with three Rituals the game stops. With an
/// eighth Mountain nothing changes.
#[test]
fn issue1496_an_old_save_asks_for_the_splice_again_or_keeps_the_chosen_one() {
    for actor in [P0, P1] {
        for (eighth, new) in CASES {
            let (mut state, elk) = elk_under(actor, MOON);
            for _ in 0..7 + usize::from(eighth) {
                put(&mut state, actor, "Mountain", Zone::Battlefield);
            }
            let ritual = splice_hand(&mut state, actor, RITUAL);

            let mut asked = state.clone();
            play_with_elk(&mut asked, new, |state| {
                act(state, Action::CastSpell(ritual));
                next(state);
                assert_eq!(splice_options(state, ritual), EIGHT_MANA);
            });
            let mut loaded = reload_mana_game(&asked);
            if eighth {
                assert_eq!(splice_options(&loaded, ritual), EIGHT_MANA);
            } else {
                assert_eq!(splice_options(&loaded, ritual), SEVEN_MANA);
                assert!(engine::step(&mut loaded, Action::ChooseEffectOption(4)).is_err());
                check_untouched(&asked, &loaded);
            }

            for (option, splice) in [(3, 3), (4, 16)] {
                let mut chosen = state.clone();
                play_with_elk(&mut chosen, new, |state| {
                    act(state, Action::CastSpell(ritual));
                    act(state, Action::ChooseEffectOption(option));
                });
                if splice == 3 && !eighth {
                    stops(&chosen, ritual, Action::Pass);
                    continue;
                }
                let mut loaded = reload_mana_game(&chosen);
                assert_eq!(spliced(&mut loaded, ritual), splice);
                assert!(!loaded.objects.get(elk).tapped);
            }
        }
    }
}

// ---- After an Ultima (#1519) ----------------------------------------------------------
//
// The game keeps the whole Ultima and compares it with a new run at every later
// decision. A game that was saved after it stops if the run comes out differently.

/// `actor` casts Ultima, which ends the turn. The game is at the opponent's upkeep.
#[cfg(feature = "popular-202612-fixtures")]
fn cast_ultima(state: &mut GameState, actor: PlayerId) {
    let ultima = put(state, actor, "Ultima", Zone::Hand);
    pool(state, actor, &[ManaColor::W; 2], 3);
    cast(state, ultima, &[]);
    settled(state);
    assert_eq!(state.objects.get(ultima).zone, Zone::Exile);
    let at = (state.active_player, state.step);
    assert_eq!(at, (opponent_of(actor), Step::Upkeep));
}

/// The game after `actor`'s Ultima goes on for a whole round, also from a save.
#[cfg(feature = "popular-202612-fixtures")]
fn check_goes_on(state: &GameState, actor: PlayerId) {
    for mut branch in [state.clone(), reload_mana_game(state)] {
        to_next_own_main(&mut branch, actor);
        assert_eq!(branch.active_player, actor);
    }
}

/// Dryad Arbor dies to Ultima under a moon, as a Vehicle or as the creature land it
/// is. Either way the game records first that its own abilities were gone, as it did
/// before the Vehicle had no set type. The Magus dies at the same time.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1519_popular_ultima_records_an_arbor_under_a_moon_as_before() {
    for actor in [P0, P1] {
        for moon in [MOON, MAGUS] {
            for vehicle in [true, false] {
                let mut state = game(actor);
                let moon = cast_setter(&mut state, actor, moon);
                let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
                if vehicle {
                    let targets = [Target::Object(arbor)];
                    cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
                }
                let land = engine::object_has_type(&state, arbor, CardType::Land);
                assert_eq!(land, !vehicle);
                let magus = engine::object_has_type(&state, moon, CardType::Creature);
                for mut branch in [state.clone(), reload_mana_game(&state)] {
                    cast_ultima(&mut branch, actor);
                    assert_eq!(branch.objects.get(arbor).zone, Zone::Graveyard);
                    assert!(left_without_abilities(&branch, arbor));
                    let died = branch.objects.get(moon).zone == Zone::Graveyard;
                    assert_eq!(died, magus);
                    check_goes_on(&branch, actor);
                }
            }
        }
    }
}

/// Tamiyo's Safekeeping gives the Vehicle indestructible while Blood Moon waits.
/// The moon doesn't take that away anymore, because the Vehicle is no land, and so
/// it survives the Ultima. Before #1519 it died.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1519_popular_ultima_spares_a_vehicle_that_safekeeping_protects() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, ARBOR, Zone::Battlefield);
        let target = [Target::Object(arbor)];
        let swift = cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &target);
        let moon = put(&mut state, actor, MOON, Zone::Hand);
        pool(&mut state, actor, &[ManaColor::R], 2);
        cast(&mut state, moon, &[]);
        let safekeeping = put(&mut state, actor, "Tamiyo's Safekeeping", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::G], 0);
        cast(&mut state, safekeeping, &target);
        next(&mut state);
        assert_eq!(state.stack.len(), 2);
        settled(&mut state);
        assert_eq!(state.objects.get(moon).zone, Zone::Battlefield);
        assert_eq!(state.players[actor.index()].life, 22);

        for mut branch in [state.clone(), reload_mana_game(&state)] {
            assert!(engine::has_effective_keyword(
                &branch,
                arbor,
                Keywords::INDESTRUCTIBLE
            ));
            cast_ultima(&mut branch, actor);
            for permanent in [arbor, swift, moon] {
                assert_eq!(branch.objects.get(permanent).zone, Zone::Battlefield);
            }
            let mut events = branch.engine.event_history.iter();
            assert!(!events.any(|event| matches!(
                event,
                CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange { .. }
            )));
            check_goes_on(&branch, actor);
        }
    }
}

/// Flourishing Bloom-Kin is as big as the number of Forests. Yavimaya makes itself
/// and an animated Plains Forests, but not a Plains that became a Vehicle. The game
/// records the size with which Ultima destroys the Bloom-Kin: 1/1 beside the
/// Vehicle, where it was 2/2 before #1519, and 2/2 beside the creature land.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1519_popular_ultima_records_a_bloom_kin_with_the_real_forests() {
    for actor in [P0, P1] {
        for (vehicle, size) in [(true, 1), (false, 2)] {
            let mut state = game(actor);
            let yavimaya = put(&mut state, actor, YAVIMAYA, Zone::Battlefield);
            let plains = put(&mut state, actor, "Plains", Zone::Battlefield);
            let bloom_kin = put(
                &mut state,
                actor,
                "Flourishing Bloom-Kin",
                Zone::Battlefield,
            );
            animate_with_nissa(&mut state, actor, plains);
            if vehicle {
                let targets = [Target::Object(plains)];
                cast_from_pool(&mut state, actor, SWIFT, &[ManaColor::W], 0, &targets);
            }
            for mut branch in [state.clone(), reload_mana_game(&state)] {
                for (land, forest) in [(yavimaya, true), (plains, !vehicle)] {
                    let found = engine::has_effective_subtype(&branch, land, Subtype::Forest);
                    assert_eq!(found, forest);
                }
                assert!(branch
                    .creature_stats_lki_v1
                    .iter()
                    .flatten()
                    .next()
                    .is_none());
                cast_ultima(&mut branch, actor);
                for permanent in [plains, bloom_kin] {
                    assert_eq!(branch.objects.get(permanent).zone, Zone::Graveyard);
                    assert!(!left_without_abilities(&branch, permanent));
                }
                let mut sizes = branch.creature_stats_lki_v1.iter().flatten();
                let recorded = sizes
                    .find(|row| row.source.object == bloom_kin)
                    .map(|row| (row.power, row.toughness));
                assert_eq!(recorded, Some((size, size)), "Vehicle: {vehicle}");
                check_goes_on(&branch, actor);
            }
        }
    }
}
