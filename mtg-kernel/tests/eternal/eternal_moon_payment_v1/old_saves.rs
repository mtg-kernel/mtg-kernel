//! Games saved before #1442, #1496 and #1540 in the middle of a decision that
//! rests on something those correct. The loaded game stops before the next answer,
//! or takes back an unpaid cast as it does in any game. A splice question is
//! asked again with the options there are now. A decision that only stands beside
//! such a thing goes on, and so does a new save at the same place.
use super::*;
use mtg_kernel::combat_damage_v1::enable_foundations_combat_v1;
use mtg_kernel::engine::{CastMode, CostKind};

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

const CAULDRON: &str = "Agatha's Soul Cauldron";
const BALLISTA: &str = "Walking Ballista";

/// `actor`'s Council of Reeds as a Vehicle. It keeps its ability under Dress
/// Down, so two Cauldrons may stay if one of them is a creature.
fn council_vehicle(state: &mut GameState, actor: PlayerId) {
    let council = put(state, actor, "Council of Reeds", Zone::Battlefield);
    let targets = [Target::Object(council)];
    cast_from_pool(state, actor, SWIFT, &[ManaColor::W], 0, &targets);
}

/// Zoetic Glyph makes `actor`'s `artifact` a creature.
fn animate_with_glyph(state: &mut GameState, actor: PlayerId, artifact: ObjectId) {
    let targets = [Target::Object(artifact)];
    cast_from_pool(state, actor, "Zoetic Glyph", &[ManaColor::U], 2, &targets);
}

/// `actor`'s `cauldron` exiles a `name` and puts its counter on `host`, which
/// isn't the only creature. Returns the exiled card.
fn borrow_for(
    state: &mut GameState,
    actor: PlayerId,
    cauldron: ObjectId,
    host: ObjectId,
    name: &str,
) -> ObjectId {
    let donor = put(state, opponent_of(actor), name, Zone::Graveyard);
    act(state, Action::ActivateAbility(cauldron, 0));
    act(state, Action::ChooseTarget(Target::Object(donor)));
    match settle(state) {
        Some(Decision::ChooseTargets { legal_targets, .. }) => {
            assert!(legal_targets.contains(&Target::Object(host)));
            act(state, Action::ChooseTarget(Target::Object(host)));
        }
        other => panic!("expected the counter's target, got {other:?}"),
    }
    settled(state);
    donor
}

/// Seat of the Synod, which Zoetic Glyph made a creature, borrows abilities from
/// two of Agatha's Soul Cauldrons with Dress Down between them. Before #1540
/// Dress Down overlooked the Seat, so an older save still counts the first
/// Cauldron's abilities, and those of the second have lower indexes now. Walking
/// Ballista's shot from the second goes on, although its old index names Mogg
/// Fanatic's sacrifice now. The shot from the first is gone, so the game stops.
/// Council of Reeds is a Vehicle and keeps its ability under Dress Down, so the
/// first Cauldron, a creature too, may stay beside the second.
#[test]
fn issue1540_an_old_save_with_a_borrowed_shot_keeps_that_shot() {
    const ELVES: &str = "Llanowar Elves";
    const FANATIC: &str = "Mogg Fanatic";
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        for (survives, new) in CASES {
            let (first, second) = if survives {
                (ELVES, [BALLISTA, FANATIC])
            } else {
                (BALLISTA, [ELVES, FANATIC])
            };
            let mut state = game(actor);
            council_vehicle(&mut state, actor);
            let seat = put(&mut state, actor, SEAT, Zone::Battlefield);
            animate_with_glyph(&mut state, actor, seat);
            let key = put(&mut state, actor, "Voltaic Key", Zone::Battlefield);
            let early = cast_from_pool(&mut state, actor, CAULDRON, &[], 2, &[]);
            let mut ballista = borrow_from_cauldron(&mut state, actor, early, seat, first);
            animate_with_glyph(&mut state, actor, early);
            cast_dress_down(&mut state, actor);
            let late = cast_from_pool(&mut state, actor, CAULDRON, &[], 2, &[]);
            assert_eq!(state.objects.get(early).zone, Zone::Battlefield);
            for name in second {
                if state.objects.get(late).tapped {
                    pool(&mut state, actor, &[], 1);
                    act(&mut state, Action::ActivateAbility(key, 0));
                    act(&mut state, Action::ChooseTarget(Target::Object(late)));
                    settled(&mut state);
                }
                let donor = borrow_for(&mut state, actor, late, seat, name);
                if name == BALLISTA {
                    ballista = donor;
                }
            }
            assert_eq!(state.objects.get(seat).counters.plus1_plus1, 3);

            // Nobody can pay for Ballista's first ability, so its index is missing.
            let now: &[u8] = if survives { &[2, 3] } else { &[1, 2] };
            assert_eq!(saga_slots(&mut state, seat), now);
            let mut shot = 2;
            let mut record = None;
            if !new {
                record = Some(std::mem::take(dress_downs(&mut state)));
                let before: &[u8] = if survives { &[1, 3, 4] } else { &[2, 3, 4] };
                assert_eq!(saga_slots(&mut state, seat), before);
                if survives {
                    shot = 3;
                }
            }
            act(&mut state, Action::ActivateAbility(seat, shot));
            assert!(matches!(next(&mut state), Decision::ChooseTargets { .. }));
            if let Some(record) = record {
                assert_eq!(record.len(), 1);
                *dress_downs(&mut state) = record;
            }
            let pending = state.engine.pending_activation.as_ref().unwrap();
            let grant = pending.cauldron_grant.0.unwrap();
            assert_eq!((grant.donor.source, grant.local_index), (ballista, 1));

            let answer = Action::ChooseTarget(Target::Player(opponent));
            if !survives {
                stops(&state, seat, answer);
                continue;
            }
            let mut chosen = reload_mana_game(&state);
            act(&mut chosen, answer);
            next(&mut chosen);
            assert_eq!(chosen.stack.len(), 1);
            assert_eq!(chosen.stack[0].v4.cauldron_grant.0, Some(grant));
            let mut resolved = reload_mana_game(&chosen);
            settled(&mut resolved);
            assert_eq!(resolved.players[opponent.index()].life, 19);
            assert_eq!(resolved.objects.get(seat).zone, Zone::Battlefield);
            assert_eq!(resolved.objects.get(seat).counters.plus1_plus1, 2);
        }
    }
}

/// Two Cauldrons with Dress Down between them each exile a Walking Ballista. The
/// menu shows their equal shots as one, that of the first Cauldron if the host
/// has both. An older save knows which Ballista its shot came from.
///
/// Dress Down is Oko's Elk now and takes nothing from Dryad Arbor (613.8a). Before
/// #1540 it still did, so an older save has the second Ballista's shot. That one
/// is still there and goes on, although the menu shows the first one's now. A
/// Seat of the Synod that Zoetic Glyph made a creature does lose the first
/// Ballista's shot to Dress Down, which overlooked it before. The second one's
/// doesn't take its place: the game stops.
#[test]
fn issue1540_an_old_save_keeps_to_its_own_one_of_two_equal_shots() {
    for actor in [P0, P1] {
        let opponent = opponent_of(actor);
        for (arbor, new) in CASES {
            let mut state = game(actor);
            council_vehicle(&mut state, actor);
            let name = if arbor { ARBOR } else { SEAT };
            let host = put(&mut state, actor, name, Zone::Battlefield);
            if !arbor {
                animate_with_glyph(&mut state, actor, host);
            }
            let early = cast_from_pool(&mut state, actor, CAULDRON, &[], 2, &[]);
            let first = borrow_from_cauldron(&mut state, actor, early, host, BALLISTA);
            animate_with_glyph(&mut state, actor, early);
            let dress = cast_dress_down(&mut state, actor);
            if arbor {
                coat_and_make_elk(&mut state, actor, dress);
            }
            let late = cast_from_pool(&mut state, actor, CAULDRON, &[], 2, &[]);
            let second = borrow_for(&mut state, actor, late, host, BALLISTA);
            for cauldron in [early, late] {
                assert_eq!(state.objects.get(cauldron).zone, Zone::Battlefield);
            }
            assert_eq!(state.objects.get(host).counters.plus1_plus1, 2);

            // One shot, with the same index before and now.
            let shoot = |state: &mut GameState| {
                assert_eq!(saga_slots(state, host), [2]);
                act(state, Action::ActivateAbility(host, 2));
                assert!(matches!(next(state), Decision::ChooseTargets { .. }));
            };
            if arbor {
                play_with_elk(&mut state, new, shoot);
            } else {
                let record = std::mem::take(dress_downs(&mut state));
                assert_eq!(record.len(), 1);
                shoot(&mut state);
                *dress_downs(&mut state) = record;
            }
            let pending = state.engine.pending_activation.as_ref().unwrap();
            let grant = pending.cauldron_grant.0.unwrap();
            let donor = if arbor && !new { second } else { first };
            assert_eq!((grant.donor.source, grant.local_index), (donor, 1));

            let answer = Action::ChooseTarget(Target::Player(opponent));
            if !arbor {
                stops(&state, host, answer);
                continue;
            }
            let mut chosen = reload_mana_game(&state);
            act(&mut chosen, answer);
            next(&mut chosen);
            assert_eq!(chosen.stack.len(), 1);
            assert_eq!(chosen.stack[0].v4.cauldron_grant.0, Some(grant));
            assert_eq!(chosen.objects.get(host).counters.plus1_plus1, 1);
            let mut resolved = reload_mana_game(&chosen);
            settled(&mut resolved);
            assert_eq!(resolved.players[opponent.index()].life, 19);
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
