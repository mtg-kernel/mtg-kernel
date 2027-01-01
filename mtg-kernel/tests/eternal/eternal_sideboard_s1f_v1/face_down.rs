//! Dress Down and face-down permanents. A face-down permanent is a 2/2
//! creature (708.2a), so it loses its abilities whatever its hidden card is.
//! Any difference would tell the opponent something about that card (#1506).
use super::painter_order::{disenchant, main_phase};
use super::*;
use mtg_kernel::card_def::Keywords;
use mtg_kernel::engine::UnsupportedMechanic;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::state::ObjectLinkV4;
use ManaColor::{R, U, W};

/// A creature card and one that isn't.
const HIDDEN: [&str; 2] = ["Mother of Runes", "Lightning Bolt"];
const OCULUS: &str = "Abhorrent Oculus";
/// The index of the crew ability Swift Reconfiguration gives.
const CREW: u8 = 253;

/// `player`'s Abhorrent Oculus manifests the card `name` from their library.
/// Stops in the opponent's first main phase.
fn manifested(player: PlayerId, name: &str) -> (GameState, ObjectId) {
    let mut state = main_phase(player);
    entered(&mut state, player, OCULUS);
    let hidden = put(&mut state, player, name, Zone::Library);
    run_until(
        &mut state,
        |s| s.active_player == player.opponent() && s.step == Step::Main1,
        |_, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(hidden)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(hidden)))
            }
            _ => None,
        },
    );
    assert!(state.objects.get(hidden).v4.face_down_v1.is_some());
    (state, hidden)
}

/// `player`'s first main phase with a face-down permanent, once for each of
/// the two cards it may hide. The two games have the same object ids.
fn face_down_games(player: PlayerId, names: [&str; 2]) -> ([GameState; 2], ObjectId) {
    let [(first, hidden), (second, other)] = names.map(|name| {
        let (mut state, hidden) = manifested(player, name);
        pass_until(&mut state, |s| {
            s.active_player == player && s.step == Step::Main1
        });
        assert_eq!(state.objects.get(hidden).card_def, id(name));
        (state, hidden)
    });
    assert_eq!(hidden, other);
    ([first, second], hidden)
}

/// The active player casts Dress Down.
fn dress_down(state: &mut GameState) -> ObjectId {
    let player = state.active_player;
    let dress = put(state, player, "Dress Down", Zone::Hand);
    pool(state, player, &[U], 1);
    cast(state, dress, &[]);
    settled(state);
    assert_eq!(zone(state, dress), Zone::Battlefield);
    dress
}

/// The active player equips `host` with a Shadowspear.
fn equip_spear(state: &mut GameState, host: ObjectId) {
    let player = state.active_player;
    let spear = put(state, player, "Shadowspear", Zone::Battlefield);
    pool(state, player, &[], 2);
    activate(state, spear, 1, &[Target::Object(host)]);
    settled(state);
    assert_eq!(state.objects.get(host).attachments, [spear]);
}

/// The active player casts Dress Down and enchants their `host` with Sheltered
/// by Ghosts, the Aura first if `aura_first`. Returns Dress Down.
fn shelter_and_dress(state: &mut GameState, host: ObjectId, aura_first: bool) -> ObjectId {
    let player = state.active_player;
    let earlier = (!aura_first).then(|| dress_down(state));
    let aura = put(state, player, "Sheltered by Ghosts", Zone::Hand);
    pool(state, player, &[W], 1);
    cast(state, aura, &[Target::Object(host)]);
    settled(state);
    assert_eq!(state.objects.get(host).attachments, [aura]);
    earlier.unwrap_or_else(|| dress_down(state))
}

/// The active player makes `target` an artifact with Liquimetal Coating.
fn coat(state: &mut GameState, target: ObjectId) {
    let player = state.active_player;
    let coating = put(state, player, "Liquimetal Coating", Zone::Battlefield);
    activate(state, coating, 0, &[Target::Object(target)]);
    settled(state);
}

/// The active player makes `target` an artifact and then a creature with Karn,
/// the Great Creator.
fn animate_with_karn(state: &mut GameState, target: ObjectId) {
    let player = state.active_player;
    coat(state, target);
    let karn = entered(state, player, "Karn, the Great Creator");
    activate(state, karn, 0, &[Target::Object(target)]);
    settled(state);
    assert!(has_type(state, target, CardType::Creature));
}

/// The player who isn't active casts Lightning Bolt on `host`, live and after
/// a reload. With a `ward` that isn't 0 the Bolt is countered unless they pay
/// that much, and a game reloaded at that question asks the same. Without it
/// they are never asked to pay.
fn check_ward(state: &GameState, host: ObjectId, ward: u8, what: &str) {
    let caster = state.active_player.opponent();
    for (mut game, pays) in [
        (state.clone(), false),
        (restored(state), false),
        (state.clone(), true),
        (restored(state), true),
    ] {
        let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
        act(&mut game, Action::Pass);
        pool(&mut game, caster, &[R], if pays { 2 } else { 0 });
        cast(&mut game, bolt, &[Target::Object(host)]);
        next(&mut game);
        assert_eq!(game.stack.len(), 1 + usize::from(ward > 0), "{what}");
        let mut asked = 0;
        while let Some(decision) = settle(&mut game) {
            let action = match decision {
                Decision::ChooseEffectBoolean { player, .. } if player == caster => {
                    asked += 1;
                    game = restored(&game);
                    assert_eq!(next(&mut game), decision, "{what}");
                    Action::ChooseEffectBoolean(pays)
                }
                other => first_answer(other),
            };
            act(&mut game, action);
        }
        // Without the mana the Bolt is countered at once.
        assert_eq!(asked, usize::from(ward > 0 && pays), "{what}");
        let left: u8 = game.players[caster.index()].mana_pool.iter().sum();
        assert_eq!(left, if pays { 2 - ward } else { 0 }, "{what}");
        let expected = if ward > 0 && !pays {
            Zone::Battlefield
        } else {
            Zone::Graveyard
        };
        assert_eq!(zone(&game, host), expected, "{what}, pays: {pays}");
    }
}

/// What the player who isn't active sees: the game, their choices with
/// priority and the targets of their Lightning Bolt.
fn opponent_sees(state: &GameState) -> (serde_json::Value, [Decision; 2]) {
    let viewer = state.active_player.opponent();
    let surface = PolicySurfaceV5::new();
    let view = mtg_kernel::rl::observe_policy_v5(state, &surface, viewer, 0, 0, 0, 1).unwrap();
    let mut game = state.clone();
    let bolt = put(&mut game, viewer, "Lightning Bolt", Zone::Hand);
    pool(&mut game, viewer, &[R], 0);
    act(&mut game, Action::Pass);
    let choices = next(&mut game);
    act(&mut game, Action::CastSpell(bolt));
    let targets = next(&mut game);
    (serde_json::to_value(&view).unwrap(), [choices, targets])
}

/// The opponent sees the same in both games, live and after a reload.
fn check_same_view(games: &[GameState; 2], what: &str) {
    let seen = opponent_sees(&games[0]);
    for game in [&games[1], &restored(&games[0]), &restored(&games[1])] {
        assert_eq!(opponent_sees(game), seen, "{what}");
    }
}

/// `hidden` is a 2/2 with Shadowspear's +1/+1 in both games. It has trample
/// and lifelink as `granted` says, and the opponent sees the same.
fn check_equipped(games: &[GameState; 2], hidden: ObjectId, granted: bool, what: &str) {
    for (state, name) in games.iter().zip(HIDDEN) {
        let what = format!("{what}: {name}");
        for game in [state, &restored(state)] {
            assert!(has_type(game, hidden, CardType::Creature), "{what}");
            assert_eq!(engine::effective_power(game, hidden), 3, "{what}");
            assert_eq!(engine::effective_toughness(game, hidden), 3, "{what}");
            let both = Keywords(Keywords::TRAMPLE.0 | Keywords::LIFELINK.0);
            let found = engine::effective_keywords(game, hidden, both);
            for keyword in [Keywords::TRAMPLE, Keywords::LIFELINK] {
                let one = engine::has_effective_keyword(game, hidden, keyword);
                assert_eq!(one, granted, "{what}: {keyword:?}");
                assert_eq!(found.has(keyword), granted, "{what}: {keyword:?}");
            }
        }
    }
    check_same_view(games, what);
}

/// The equipped `hidden` attacks and the opponent's Llanowar Elves block it.
/// Returns the choices of both players in combat and their life after it, the
/// active player's first.
fn fight(state: &GameState, hidden: ObjectId) -> (Vec<Decision>, [i32; 2]) {
    let mut state = state.clone();
    let seats = [state.active_player, state.active_player.opponent()];
    let elves = put(&mut state, seats[1], "Llanowar Elves", Zone::Battlefield);
    let mut offered = Vec::new();
    run_until(
        &mut state,
        |s| s.step == Step::Main2,
        |_, decision| {
            let action = match decision {
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(vec![hidden]),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(vec![(elves, hidden)]),
                _ => return None,
            };
            offered.push(decision.clone());
            Some(action)
        },
    );
    assert_eq!(offered.len(), 2, "{offered:?}");
    assert_eq!(zone(&state, elves), Zone::Graveyard);
    (offered, seats.map(|seat| state.players[seat.index()].life))
}

/// The same fight in both games, live and after a reload.
fn check_fight(games: &[GameState; 2], hidden: ObjectId, life: [i32; 2], what: &str) {
    let first = fight(&games[0], hidden);
    assert_eq!(first.1, life, "{what}");
    for game in [&games[1], &restored(&games[0]), &restored(&games[1])] {
        assert_eq!(fight(game, hidden), first, "{what}");
    }
}

/// Dress Down takes trample and lifelink from a face-down creature that was
/// equipped before it, whatever card is hidden, until Dress Down leaves. The
/// Equipment's +1/+1 stays.
#[test]
fn issue1506_dress_down_takes_earlier_grants_from_any_face_down_creature() {
    for player in [P0, P1] {
        for disenchanted in [false, true] {
            let (mut games, hidden) = face_down_games(player, HIDDEN);
            check_same_view(&games, "face down");
            for state in &mut games {
                equip_spear(state, hidden);
            }
            check_equipped(&games, hidden, true, "equipped");
            check_fight(&games, hidden, [23, 18], "equipped");

            let dresses = games.each_mut().map(dress_down);
            assert_eq!(dresses[0], dresses[1]);
            check_equipped(&games, hidden, false, "under Dress Down");
            check_fight(&games, hidden, [20, 20], "under Dress Down");

            for state in &mut games {
                if disenchanted {
                    disenchant(state, dresses[0]);
                } else {
                    pass_until(state, |s| zone(s, dresses[0]) == Zone::Graveyard);
                }
            }
            check_equipped(&games, hidden, true, "Dress Down gone");
            if disenchanted {
                check_fight(&games, hidden, [23, 18], "Dress Down gone");
            }
        }
    }
}

/// An ability granted after Dress Down applies to a face-down creature while
/// Dress Down stays and after it leaves (613.7).
#[test]
fn issue1506_a_face_down_creature_keeps_grants_later_than_dress_down() {
    for player in [P0, P1] {
        let (mut games, hidden) = face_down_games(player, HIDDEN);
        let dresses = games.each_mut().map(dress_down);
        check_same_view(&games, "Dress Down alone");
        for state in &mut games {
            equip_spear(state, hidden);
        }
        check_equipped(&games, hidden, true, "equipped later");
        check_fight(&games, hidden, [23, 18], "equipped later");
        for (state, dress) in games.iter_mut().zip(dresses) {
            disenchant(state, dress);
        }
        check_equipped(&games, hidden, true, "Dress Down gone");
    }
}

/// The active player makes `creature` unblockable for this turn with Manifold Key.
fn cant_be_blocked(state: &mut GameState, creature: ObjectId) {
    let player = state.active_player;
    let key = put(state, player, "Manifold Key", Zone::Battlefield);
    pool(state, player, &[], 3);
    activate(state, key, 1, &[Target::Object(creature)]);
    settled(state);
}

/// The player who isn't active casts Dress Down in this main phase.
fn opponent_dresses_down(state: &mut GameState) -> ObjectId {
    let caster = state.active_player.opponent();
    let dress = put(state, caster, "Dress Down", Zone::Hand);
    act(state, Action::Pass);
    pool(state, caster, &[U], 1);
    cast(state, dress, &[]);
    settled(state);
    assert_eq!(zone(state, dress), Zone::Battlefield);
    dress
}

/// Whether both readers of keywords say that `object` has `keyword`.
fn has_keyword(state: &GameState, object: ObjectId, keyword: Keywords) -> bool {
    let one = engine::has_effective_keyword(state, object, keyword);
    let all = engine::effective_keywords(state, object, keyword);
    assert_eq!(all.has(keyword), one);
    one
}

/// `attacker` attacks beside the opponent's Llanowar Elves, who block it if they may.
/// Returns whether they could, and the life the opponent lost.
fn attack(state: &GameState, attacker: ObjectId) -> (bool, i32) {
    let mut state = state.clone();
    let defender = state.active_player.opponent();
    let life = state.players[defender.index()].life;
    let elves = put(&mut state, defender, "Llanowar Elves", Zone::Battlefield);
    let mut could = false;
    run_until(
        &mut state,
        |s| s.step == Step::Main2,
        |_, decision| match decision {
            Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(vec![attacker])),
            Decision::DeclareBlockers { legal_blockers, .. } => {
                let mut offers = legal_blockers.iter();
                could = offers.any(|(host, by)| *host == attacker && by.contains(&elves));
                could.then(|| Action::DeclareBlockers(vec![(elves, attacker)]))
            }
            _ => None,
        },
    );
    (could, life - state.players[defender.index()].life)
}

/// "Can't be blocked this turn" is no ability (113.12), so Dress Down doesn't end it
/// on a face-down creature, whether its card is a creature, a spell or a land.
/// Without the Key the creature can be blocked.
#[test]
fn issue1506_dress_down_leaves_a_face_down_creature_unblockable() {
    for player in [P0, P1] {
        for names in [HIDDEN, ["Mother of Runes", "Forest"]] {
            let (games, hidden) = face_down_games(player, names);
            for with_key in [true, false] {
                let games = games.clone().map(|mut state| {
                    if with_key {
                        cant_be_blocked(&mut state, hidden);
                    }
                    opponent_dresses_down(&mut state);
                    for game in [&state, &restored(&state)] {
                        let what = format!("{names:?}, the Key: {with_key}");
                        let kept = has_keyword(game, hidden, Keywords::CANT_BE_BLOCKED);
                        assert_eq!(kept, with_key, "{what}");
                        let expected = if with_key { (false, 2) } else { (true, 0) };
                        assert_eq!(attack(game, hidden), expected, "{what}");
                    }
                    state
                });
                if names == HIDDEN {
                    check_same_view(&games, "under Dress Down");
                }
            }
        }
    }
}

/// The same for a face-up creature that Oko makes an Elk, or that meets Dress Down.
/// The effect still ends with the turn.
#[test]
fn issue1506_a_loss_of_abilities_leaves_a_face_up_creature_unblockable() {
    for player in [P0, P1] {
        for elk in [true, false] {
            let mut state = main_phase(player);
            let angler = put(&mut state, player, "Gurmag Angler", Zone::Battlefield);
            cant_be_blocked(&mut state, angler);
            if elk {
                let oko = entered(&mut state, player, "Oko, Thief of Crowns");
                activate(&mut state, oko, 1, &[Target::Object(angler)]);
                settled(&mut state);
            } else {
                opponent_dresses_down(&mut state);
            }
            for mut game in [state.clone(), restored(&state)] {
                assert!(has_keyword(&game, angler, Keywords::CANT_BE_BLOCKED));
                let damage = if elk { 3 } else { 5 };
                assert_eq!(attack(&game, angler), (false, damage), "Oko: {elk}");
                pass_until(&mut game, |s| s.active_player != player);
                assert!(!has_keyword(&game, angler, Keywords::CANT_BE_BLOCKED));
            }
        }
    }
}

/// First strike from Granger Guildmage is an ability. It is stored in the same way, and
/// an ability that is older than Dress Down still goes, face up or face down.
#[test]
fn issue1506_dress_down_still_takes_a_first_strike_for_the_turn() {
    for player in [P0, P1] {
        let (games, hidden) = face_down_games(player, HIDDEN);
        for mut state in games {
            let angler = put(&mut state, player, "Gurmag Angler", Zone::Battlefield);
            for creature in [hidden, angler] {
                let mage = put(&mut state, player, "Granger Guildmage", Zone::Battlefield);
                pool(&mut state, player, &[W], 0);
                activate(&mut state, mage, 1, &[Target::Object(creature)]);
                settled(&mut state);
                assert!(has_keyword(&state, creature, Keywords::FIRST_STRIKE));
            }
            opponent_dresses_down(&mut state);
            for game in [&state, &restored(&state)] {
                for creature in [hidden, angler] {
                    assert!(!has_keyword(game, creature, Keywords::FIRST_STRIKE));
                }
            }
        }
    }
}

/// Lightning Greaves gives a face-down creature shroud. Dress Down takes it if it is
/// the later one (613.7), from a face-down Forest as from a face-down Brainstorm.
#[test]
fn issue1506_a_face_down_land_loses_an_earlier_shroud_too() {
    for player in [P0, P1] {
        for greaves_first in [true, false] {
            let (games, hidden) = face_down_games(player, ["Forest", "Brainstorm"]);
            for mut state in games {
                if !greaves_first {
                    dress_down(&mut state);
                }
                let greaves = put(&mut state, player, "Lightning Greaves", Zone::Battlefield);
                activate(&mut state, greaves, 0, &[Target::Object(hidden)]);
                settled(&mut state);
                if greaves_first {
                    dress_down(&mut state);
                }
                for game in [&state, &restored(&state)] {
                    let shroud = engine::has_effective_keyword(game, hidden, Keywords::SHROUD);
                    assert_eq!(shroud, !greaves_first);
                }
            }
        }
    }
}

/// Dress Down takes an earlier ward of Sheltered by Ghosts from any face-down
/// creature. The ward comes back when Dress Down leaves.
#[test]
fn issue1506_dress_down_takes_an_earlier_ward() {
    for player in [P0, P1] {
        let (mut games, hidden) = face_down_games(player, HIDDEN);
        let dresses = games
            .each_mut()
            .map(|state| shelter_and_dress(state, hidden, true));
        check_same_view(&games, "under Dress Down");
        for (state, dress) in games.iter_mut().zip(dresses) {
            check_ward(state, hidden, 0, "under Dress Down");
            disenchant(state, dress);
            check_ward(state, hidden, 2, "Dress Down gone");
        }
    }
}

/// A later ward stays as it was. A face-down card that isn't a creature card has it,
/// which is right (613.7). A hidden creature card doesn't have it yet (#1719).
#[test]
fn issue1506_a_ward_later_than_dress_down_stays_as_it_was() {
    for player in [P0, P1] {
        let (mut games, hidden) = face_down_games(player, HIDDEN);
        for (state, ward) in games.iter_mut().zip([0, 2]) {
            let dress = shelter_and_dress(state, hidden, false);
            check_ward(state, hidden, ward, "under Dress Down");
            disenchant(state, dress);
            check_ward(state, hidden, 2, "Dress Down gone");
        }
    }
}

/// A Dress Down that Oko made an Elk has no ability and takes nothing from a
/// face-down creature, whatever card is hidden.
#[test]
fn issue1506_a_dress_down_without_its_ability_takes_nothing() {
    for player in [P0, P1] {
        for warded in [false, true] {
            let (mut games, hidden) = face_down_games(player, HIDDEN);
            for state in &mut games {
                let dress = if warded {
                    shelter_and_dress(state, hidden, true)
                } else {
                    equip_spear(state, hidden);
                    dress_down(state)
                };
                coat(state, dress);
                let oko = entered(state, player, "Oko, Thief of Crowns");
                activate(state, oko, 1, &[Target::Object(dress)]);
                settled(state);
                assert!(has_type(state, dress, CardType::Creature));
                if warded {
                    check_ward(state, hidden, 2, "an Elk");
                }
            }
            if warded {
                check_same_view(&games, "an Elk");
            } else {
                check_equipped(&games, hidden, true, "an Elk");
            }
        }
    }
}

/// The first of two Dress Downs takes the ability of the second one, which Karn made
/// a creature. So only the first one counts, and a face-down Lightning Bolt has the
/// ward of an Aura that came between them.
#[test]
fn issue1506_a_dress_down_that_another_one_affects_does_not_count() {
    for player in [P0, P1] {
        let ([_, mut state], hidden) = face_down_games(player, HIDDEN);
        shelter_and_dress(&mut state, hidden, false);
        check_ward(&state, hidden, 2, "one Dress Down");
        let second = dress_down(&mut state);
        check_ward(&state, hidden, 0, "two that work");
        animate_with_karn(&mut state, second);
        check_ward(&state, hidden, 2, "an animated one");
    }
}

/// Two Opalescences make both Dress Downs creatures. The earlier one takes the
/// ability of the later one and still works, so an earlier ward stays gone.
#[test]
fn issue1506_one_of_two_animated_dress_downs_still_works() {
    for player in [P0, P1] {
        let (mut games, hidden) = face_down_games(player, HIDDEN);
        for state in &mut games {
            let dresses = [shelter_and_dress(state, hidden, true), dress_down(state)];
            for _ in 0..2 {
                entered(state, player, "Opalescence");
            }
            for dress in dresses {
                assert!(has_type(state, dress, CardType::Creature));
            }
            check_ward(state, hidden, 0, "Opalescence");
        }
    }
}

/// The records of the Dress Downs in play.
fn dress_downs(state: &mut GameState) -> &mut Vec<(ObjectLinkV4, u64)> {
    &mut state.eternal_v1.as_mut().unwrap().e7a.dress_downs
}

/// The active player equips `host` with Viridian Longbow.
fn equip_longbow(state: &mut GameState, host: ObjectId) {
    let player = state.active_player;
    let bow = put(state, player, "Viridian Longbow", Zone::Battlefield);
    pool(state, player, &[], 3);
    activate(state, bow, 0, &[Target::Object(host)]);
    settled(state);
    assert_eq!(state.objects.get(host).attachments, [bow]);
}

/// The abilities that `source` offers now.
fn offered(state: &mut GameState, source: ObjectId) -> Vec<u8> {
    let (_, abilities, _) = priority(state);
    abilities
        .into_iter()
        .filter_map(|(object, index)| (object == source).then_some(index))
        .collect()
}

/// The printed slots precede Longbow's slot in the controller's action.
/// They must not show up in the opponent's view of the shot (708.2, 708.5).
#[test]
fn issue1506_a_longbow_shot_does_not_reveal_a_manifests_printed_abilities() {
    use mtg_kernel::infoset_v1::{export_reveal_v4, export_v2, export_v3, ExportInputV1};
    use mtg_kernel::rl::{observe_policy_v5, policy_legal_action_candidates_v5};

    for player in [P0, P1] {
        let viewer = player.opponent();
        let (mut games, hidden) = face_down_games(player, HIDDEN);
        for (state, other) in games.iter_mut().zip(HIDDEN.into_iter().rev()) {
            dress_down(state);
            equip_longbow(state, hidden);
            let index = offered(state, hidden)[0];
            activate(state, hidden, index, &[Target::Player(viewer)]);
            settled(state);
            assert_eq!(state.players[viewer.index()].life, 19);
            assert_eq!(state.objects.get(hidden).v4.ability_uses_this_turn.len(), 1);
            // The same two cards trade places between library and battlefield.
            put(state, player, other, Zone::Library);
            put(state, viewer, "Lightning Bolt", Zone::Hand);
            pool(state, viewer, &[R], 0);
            act(state, Action::Pass);
            assert!(matches!(
                next(state),
                Decision::CastSpellOrPass { player: p, .. } if p == viewer
            ));
        }
        let mut decks = [Vec::new(), Vec::new()];
        for (_, card) in games[0].objects.iter() {
            decks[card.owner.index()].push(card.card_def);
        }
        let seen = |state: &GameState| {
            let input = ExportInputV1 {
                state,
                journal: state.observation_journal.notes(),
                viewer,
                decklists: [&decks[0], &decks[1]],
                marks: None,
            };
            // Active manifests currently refuse export for a nonlooker.
            let exports = [
                export_v2(&input),
                export_v3(&input),
                export_reveal_v4(&input),
            ]
            .map(|result| result.map(|out| out.bytes));
            let mut surface = PolicySurfaceV5::new();
            let mut game = state.clone();
            let decision = surface.next_decision(&mut game).unwrap();
            assert_eq!(decision.actor(&game), Some(viewer));
            let actions = policy_legal_action_candidates_v5(&decision, &surface, &game).unwrap();
            let view = observe_policy_v5(&game, &surface, viewer, 0, 0, 0, 1).unwrap();
            (view, actions, exports)
        };
        let first = seen(&games[0]);
        for game in [&games[1], &restored(&games[0]), &restored(&games[1])] {
            assert_eq!(seen(game), first);
        }
    }
}

/// An older save can be in the middle of using an earlier Viridian Longbow on a
/// face-down Brainstorm under Dress Down. While its target is chosen the loaded game
/// stops, and nothing was paid. On the stack the ability resolves (113.7a). A later
/// Longbow still works, and a save at its target plays on.
#[test]
fn issue1506_older_saves_with_longbows_ability() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        let shot = Action::ChooseTarget(Target::Player(opponent));
        let (games, hidden) = face_down_games(player, ["Forest", "Brainstorm"]);
        for (mut old, later) in games.into_iter().flat_map(|game| {
            let mut later = game.clone();
            dress_down(&mut later);
            equip_longbow(&mut later, hidden);
            let mut earlier = game;
            equip_longbow(&mut earlier, hidden);
            dress_down(&mut earlier);
            [(earlier, false), (later, true)]
        }) {
            assert_eq!(offered(&mut old, hidden).len(), usize::from(later));
            // Without Dress Down's record the ability is there, as it was before.
            let record = std::mem::take(dress_downs(&mut old));
            let index = offered(&mut old, hidden)[0];
            act(&mut old, Action::ActivateAbility(hidden, index));
            assert!(matches!(next(&mut old), Decision::ChooseTargets { .. }));

            let mut choosing = old.clone();
            *dress_downs(&mut choosing) = record.clone();
            let mut loaded = restored(&choosing);
            if later {
                act(&mut loaded, shot.clone());
                settled(&mut loaded);
                assert_eq!(loaded.players[opponent.index()].life, 19);
            } else {
                assert_eq!(
                    engine::advance_until_decision(&mut loaded),
                    Decision::Halted {
                        mechanic: UnsupportedMechanic::InvalidEffectContinuation,
                        source: hidden,
                    }
                );
                assert!(!loaded.objects.get(hidden).tapped);
                assert!(loaded.stack.is_empty());
            }

            act(&mut old, shot.clone());
            next(&mut old);
            assert_eq!(old.stack.len(), 1);
            *dress_downs(&mut old) = record;
            let mut loaded = restored(&old);
            settled(&mut loaded);
            assert!(loaded.objects.get(hidden).tapped);
            assert_eq!(loaded.players[opponent.index()].life, 19);
        }
    }
}

/// Swift Reconfiguration makes a face-down permanent a Vehicle that isn't a
/// creature, so a later Dress Down leaves it the crew ability. Once crewed it
/// is a creature and loses that ability until Dress Down leaves, although a
/// second Oculus could crew it again.
#[test]
fn issue1506_a_face_down_vehicle_loses_nothing_until_it_is_crewed() {
    for player in [P0, P1] {
        let (mut games, hidden) = face_down_games(player, HIDDEN);
        let mut dresses = Vec::new();
        for state in &mut games {
            put(state, player, OCULUS, Zone::Battlefield);
            let aura = put(state, player, "Swift Reconfiguration", Zone::Hand);
            pool(state, player, &[W], 0);
            cast(state, aura, &[Target::Object(hidden)]);
            settled(state);
            dresses.push(dress_down(state));
            for mut game in [state.clone(), restored(state)] {
                assert!(!has_type(&game, hidden, CardType::Creature));
                assert!(activatable(&mut game, hidden, CREW));
            }
        }
        check_same_view(&games, "a Vehicle");

        for (state, dress) in games.iter_mut().zip(dresses) {
            let oculi = named(state, player, OCULUS);
            let oculus = Target::Object(oculi[0]);
            activate(state, hidden, CREW, &[]);
            settle_with(state, |_, decision| match decision {
                Decision::ChooseEffectTargets { legal_targets, .. }
                    if legal_targets.contains(&oculus) =>
                {
                    Action::ChooseEffectTarget(oculus)
                }
                other => first_answer(other),
            });
            for mut game in [state.clone(), restored(state)] {
                assert!(has_type(&game, hidden, CardType::Creature));
                assert_eq!(engine::effective_power(&game, oculi[1]), 5);
                assert!(!game.objects.get(oculi[1]).tapped);
                assert!(!activatable(&mut game, hidden, CREW));
                disenchant(&mut game, dress);
                assert!(activatable(&mut game, hidden, CREW));
            }
        }
        check_same_view(&games, "a crewed Vehicle");
    }
}

/// Anger came to the graveyard before Dress Down, so a face-down creature loses its
/// haste, too, whatever its hidden card is (#1749). If Dress Down was there first, the
/// creature has the haste, again whatever its card is. In both orders the opponent sees
/// the same, live and after a reload.
#[test]
fn issue1749_dress_down_takes_angers_haste_from_every_face_down_creature() {
    for player in [P0, P1] {
        let (games, hidden) = face_down_games(player, HIDDEN);
        for anger_first in [true, false] {
            let games = games.clone().map(|mut state| {
                let haste = |state: &GameState| {
                    [state, &restored(state)].map(|state| {
                        engine::effective_keywords(state, hidden, Keywords::HASTE)
                            .has(Keywords::HASTE)
                    })
                };
                put(&mut state, player, "Mountain", Zone::Battlefield);
                let anger = put(&mut state, player, "Anger", Zone::Hand);
                if !anger_first {
                    dress_down(&mut state);
                }
                assert_eq!(haste(&state), [false; 2]);
                let discarded = ProposedEvent::zone_change(anger, Zone::Graveyard);
                event::propose_and_commit(&mut state, discarded);
                settled(&mut state);
                assert_eq!(haste(&state), [true; 2]);
                if anger_first {
                    dress_down(&mut state);
                    assert_eq!(haste(&state), [false; 2]);
                }
                state
            });
            check_same_view(&games, &format!("Anger first: {anger_first}"));
        }
    }
}
