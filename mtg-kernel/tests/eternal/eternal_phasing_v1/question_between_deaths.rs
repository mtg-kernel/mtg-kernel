//! #1945. Cloak and Dagger, Entwined returns the creature it exiled as soon as it
//! leaves. If that is Meddling Mage, its owner names a card first. That question
//! opens between the deaths of one check (704.3), which must all still happen,
//! once. The cards are from two stored Legacy decks: Cloak and Dagger from
//! `legacy-death-and-taxes-60-card`, Phelia and Meddling Mage (sideboard) from
//! `legacy-azorius-control`. The boards are placed; Cloak and Dagger is cast.
use super::*;

const CLOAK: &str = "Cloak and Dagger, Entwined";
const MEDDLING: &str = "Meddling Mage";
const PHELIA: &str = "Phelia, Exuberant Shepherd";
const ELVES: &str = "Llanowar Elves";
const COLOSSUS: &str = "Blightsteel Colossus";
const LAGRELLA: &str = "Lagrella, the Magpie";

fn naming(decision: &Decision) -> bool {
    matches!(decision, Decision::ChooseMeddlingMageNameV1 { .. })
}

/// The owner of `cloak` casts it and exiles `held`, a creature of the opponent.
fn cloak_exiles(state: &mut GameState, cloak: ObjectId, held: ObjectId) {
    exiles(state, cloak, (&[ManaColor::W, ManaColor::B], 1), &[held]);
}

/// The owner of `source` casts it from their hand for `mana` in their main phase,
/// and it exiles each creature of `held`, chosen in this order.
fn exiles(state: &mut GameState, source: ObjectId, mana: (&[ManaColor], u8), held: &[ObjectId]) {
    let holder = state.objects.get(source).owner;
    let opponent = Target::Player(holder.opponent());
    let wanted = |legal: &[Target]| {
        let mut held = held.iter().map(|&card| Target::Object(card));
        held.find(|card| legal.contains(card))
    };
    run_until(state, priority_for(holder));
    pool(state, holder, mana.0, mana.1);
    act(state, Action::CastSpell(source));
    for _ in 0..60 {
        let action = match next(state) {
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&opponent) => {
                Action::ChooseTarget(opponent)
            }
            Decision::ChooseTargets { legal_targets, .. } if wanted(&legal_targets).is_some() => {
                Action::ChooseTarget(wanted(&legal_targets).unwrap())
            }
            Decision::ChooseEffectTargets {
                legal_targets,
                selected_count: 0,
                ..
            } if wanted(&legal_targets).is_some() => {
                Action::ChooseEffectTarget(wanted(&legal_targets).unwrap())
            }
            _ if held.iter().all(|&card| zone(state, card) == Zone::Exile) => {
                settle(state);
                assert_eq!(zone(state, source), Zone::Battlefield);
                return;
            }
            other => routine(other),
        };
        act(state, action);
    }
    panic!("{held:?} was never exiled");
}

/// Cloak and Dagger of `holder` has exiled `held` in their main phase, and the
/// opponent has `blocker`. `cloak_first`: whether Cloak and Dagger has the lower
/// object number, and so leaves first. Returns the game, Cloak and Dagger, the
/// blocker and the exiled card.
fn board(
    holder: PlayerId,
    cloak_first: bool,
    blocker: &str,
    held: &str,
) -> (GameState, [ObjectId; 3]) {
    let other = holder.opponent();
    let mut state = main_of(holder);
    mtg_kernel::rl::enable_public_shroud_v1(&mut state);
    let held = put(&mut state, other, held, Zone::Battlefield);
    let early = cloak_first.then(|| put(&mut state, holder, CLOAK, Zone::Hand));
    let blocker = put(&mut state, other, blocker, Zone::Battlefield);
    let cloak = early.unwrap_or_else(|| put(&mut state, holder, CLOAK, Zone::Hand));
    assert_eq!(cloak < blocker, cloak_first);
    cloak_exiles(&mut state, cloak, held);
    (state, [cloak, blocker, held])
}

/// `attacker` attacks in the next combat that allows it, and `blocker` blocks it.
/// The damage is still to come.
fn fight(state: &mut GameState, attacker: ObjectId, blocker: ObjectId) {
    fight_beside(state, attacker, blocker, None);
}

/// The same, while `unblocked` attacks too.
fn fight_beside(
    state: &mut GameState,
    attacker: ObjectId,
    blocker: ObjectId,
    unblocked: Option<ObjectId>,
) {
    run_until(state, |_, decision| {
        matches!(decision, Decision::DeclareAttackers { eligible, .. }
            if eligible.contains(&attacker))
    });
    let attackers = [attacker].into_iter().chain(unblocked).collect();
    act(state, Action::DeclareAttackers(attackers));
    run_until(state, |_, decision| {
        matches!(decision, Decision::DeclareBlockers { .. })
    });
    act(state, Action::DeclareBlockers(vec![(blocker, attacker)]));
}

/// `player` casts Toxic Deluge in their main phase and pays 6 life. It is still
/// to resolve.
fn cast_deluge(state: &mut GameState, player: PlayerId) {
    let deluge = put(state, player, "Toxic Deluge", Zone::Hand);
    run_until(state, priority_for(player));
    pool(state, player, &[ManaColor::B], 2);
    act(state, Action::CastSpell(deluge));
    let choice = next(state);
    assert!(
        matches!(choice, Decision::ChooseEffectOption { option_count, .. } if option_count > 6),
        "the life to pay: {choice:?}"
    );
    act(state, Action::ChooseEffectOption(6));
}

/// Plays on to the question for `mage`, which still waits in exile. Its owner
/// names Lightning Bolt, letter first. With `restored`, the game is saved and
/// loaded before each of the two answers.
fn name_bolt(state: &mut GameState, mage: ObjectId, restored: bool) {
    run_until(state, |_, decision| naming(decision));
    for wanted in ["L", "Lightning Bolt"] {
        if restored {
            *state = reload(state);
        }
        let Decision::ChooseMeddlingMageNameV1 {
            player,
            group,
            options,
            ..
        } = next(state)
        else {
            panic!("the name to choose: {wanted}")
        };
        assert_eq!(player, state.objects.get(mage).owner);
        assert_eq!(group.is_some(), wanted != "L");
        assert_eq!(zone(state, mage), Zone::Exile);
        let option = options.iter().position(|option| option == wanted).unwrap();
        act(state, Action::ChooseEffectOption(option as u16));
    }
    let after = next(state);
    assert!(!naming(&after), "asked once: {after:?}");
}

/// How often `object` has moved from the battlefield to `end`.
fn departures(state: &GameState, object: ObjectId, end: Zone) -> usize {
    let history = state.engine.event_history.iter();
    history
        .filter(|event| {
            matches!(
                event,
                CommittedEvent::ZoneChange { object: moved, from: Zone::Battlefield, to, .. }
                    if *moved == object && *to == end
            )
        })
        .count()
}

/// Everything in `dead` died once.
fn assert_died_once(state: &GameState, dead: &[ObjectId], case: &str) {
    for &object in dead {
        assert_eq!(zone(state, object), Zone::Graveyard, "{case}");
        let times = departures(state, object, Zone::Graveyard);
        assert_eq!(times, 1, "{case}");
    }
}

/// The named Mage is back under its owner's control, and the game goes on into
/// the next turn.
fn assert_goes_on(state: &mut GameState, mage: ObjectId, case: &str) {
    let live = state.objects.get(mage);
    assert_eq!(live.zone, Zone::Battlefield, "{case}");
    let owner = live.owner;
    assert_eq!(live.controller, owner, "{case}");

    settle(state);
    let player = owner.opponent();
    let [bolt, dart] =
        ["Lightning Bolt", "Lava Dart"].map(|name| put(state, player, name, Zone::Hand));
    run_until(state, priority_for(player));
    pool(state, player, &[ManaColor::R], 0);
    let Decision::CastSpellOrPass {
        castable_spells, ..
    } = next(state)
    else {
        unreachable!()
    };
    assert!(!castable_spells.contains(&bolt), "{case}: named");
    assert!(castable_spells.contains(&dart), "{case}: another spell");

    let following = state.active_player.opponent();
    to_main_of(state, following);
}

/// The line of #1945: Cloak and Dagger and Phelia fight and both die.
#[test]
fn issue1945_both_creatures_die_in_combat_and_the_mage_is_named() {
    for holder in SEATS {
        for cloak_first in [true, false] {
            let (mut state, [cloak, phelia, mage]) = board(holder, cloak_first, PHELIA, MEDDLING);
            fight(&mut state, cloak, phelia);
            for (mut state, restored) in [(reload(&state), true), (state, false)] {
                let case = format!("{holder:?} cloak_first={cloak_first} restored={restored}");
                name_bolt(&mut state, mage, restored);
                assert_died_once(&state, &[cloak, phelia], &case);
                assert_goes_on(&mut state, mage, &case);
            }
        }
    }
}

/// Blightsteel Colossus blocks and stays, so Cloak and Dagger dies alone.
#[test]
fn issue1945_cloak_and_dagger_dies_alone_in_combat() {
    for holder in SEATS {
        let (mut state, [cloak, colossus, mage]) = board(holder, true, COLOSSUS, MEDDLING);
        fight(&mut state, cloak, colossus);
        for (mut state, restored) in [(reload(&state), true), (state, false)] {
            let case = format!("{holder:?} restored={restored}");
            name_bolt(&mut state, mage, restored);
            assert_died_once(&state, &[cloak], &case);
            assert_eq!(zone(&state, colossus), Zone::Battlefield, "{case}");
            assert_goes_on(&mut state, mage, &case);
        }
    }
}

/// The same with two other creatures that hold a card until they leave. They block
/// Tishana's Tidebinder (3/2) in the turn after they exiled the Mage, while it is
/// still day and Brutal Cathar has its front face.
#[test]
fn issue1945_brutal_cathar_and_lagrella_die_in_combat() {
    let cards: [(&str, (&[ManaColor], u8)); 2] = [
        ("Brutal Cathar", (&[ManaColor::W], 2)),
        (
            "Lagrella, the Magpie",
            (&[ManaColor::G, ManaColor::W, ManaColor::U], 0),
        ),
    ];
    for (name, mana) in cards {
        for holder in SEATS {
            for holder_first in [true, false] {
                let other = holder.opponent();
                let mut state = main_of(holder);
                let mage = put(&mut state, other, MEDDLING, Zone::Battlefield);
                let early = holder_first.then(|| put(&mut state, holder, name, Zone::Hand));
                let attacker = put(&mut state, other, TIDEBINDER, Zone::Battlefield);
                let source = early.unwrap_or_else(|| put(&mut state, holder, name, Zone::Hand));
                assert_eq!(source < attacker, holder_first);
                exiles(&mut state, source, mana, &[mage]);
                fight(&mut state, attacker, source);
                for (mut state, restored) in [(reload(&state), true), (state, false)] {
                    let case =
                        format!("{name} {holder:?} first={holder_first} restored={restored}");
                    name_bolt(&mut state, mage, restored);
                    assert_died_once(&state, &[source, attacker], &case);
                    assert_goes_on(&mut state, mage, &case);
                }
            }
        }
    }
}

/// Plays on until `winner` has won. Nobody is asked for a name on the way, `dead`
/// died once, and `mage` stays in exile.
fn assert_won_without_a_name(
    state: &mut GameState,
    winner: PlayerId,
    dead: &[ObjectId],
    mage: ObjectId,
    case: &str,
) {
    let end = run_until(state, |_, decision| {
        assert!(!naming(decision), "{case}: {decision:?}");
        matches!(decision, Decision::GameOver { .. })
    });
    assert!(
        matches!(end, Decision::GameOver { winner: Some(player) } if player == winner),
        "{case}: {end:?}"
    );
    assert_died_once(state, dead, case);
    assert_eq!(zone(state, mage), Zone::Exile, "{case}");
    let mut history = state.engine.event_history.iter();
    assert!(
        !history.any(|event| matches!(event, CommittedEvent::MeddlingMageEntryV1 { .. })),
        "{case}"
    );
}

/// Cloak and Dagger blocks the Tidebinder and both die, while an unblocked
/// Blightsteel Colossus gives its controller 11 poison counters. All of that is one
/// check (704.3), and the game is over.
#[test]
fn issue1945_no_name_is_asked_when_combat_ends_the_game() {
    for holder in SEATS {
        for cloak_first in [true, false] {
            let other = holder.opponent();
            let (mut state, [cloak, tidebinder, mage]) =
                board(holder, cloak_first, TIDEBINDER, MEDDLING);
            let colossus = put(&mut state, other, COLOSSUS, Zone::Battlefield);
            fight_beside(&mut state, tidebinder, cloak, Some(colossus));
            for (mut state, restored) in [(reload(&state), true), (state, false)] {
                let case = format!("{holder:?} cloak_first={cloak_first} restored={restored}");
                assert_won_without_a_name(&mut state, other, &[cloak, tidebinder], mage, &case);
            }
        }
    }
}

/// A Mox Diamond of `player` that is a 3/3 Robot, as an emblem of Tezzeret, Cruel
/// Captain makes it. Placed by hand.
fn robot_mox(state: &mut GameState, player: PlayerId) -> ObjectId {
    let mox = put(state, player, "Mox Diamond", Zone::Battlefield);
    state.objects.get_mut(mox).counters.plus1_plus1 = 3;
    let eternal = state.eternal_v1.get_or_insert_with(Default::default);
    eternal.vintage.robots.push(ObjectLinkV4 {
        object: mox,
        zone_change_count: 0,
    });
    mox
}

/// The owner of `lagrella` casts her, and she exiles `held`.
fn lagrella_exiles(state: &mut GameState, lagrella: ObjectId, held: &[ObjectId]) {
    let mana = [ManaColor::G, ManaColor::W, ManaColor::U];
    exiles(state, lagrella, (&mana, 0), held);
}

/// Each player has a Lagrella. The one of `holder` has exiled the opponent's Mage,
/// the other one the Mox of `holder`. They fight in the next turn of `holder`, each
/// with 1 damage placed by hand, so that both die. With `wins`, an unblocked
/// Blightsteel Colossus of `holder` attacks too. `mage_first`: whether the Lagrella
/// with the Mage has the lower object number. Returns the game before the damage,
/// both Lagrellas, the Mage and the Mox.
fn two_lagrellas(holder: PlayerId, mage_first: bool, wins: bool) -> (GameState, [ObjectId; 4]) {
    let other = holder.opponent();
    let mut state = main_of(holder);
    let mage = put(&mut state, other, MEDDLING, Zone::Battlefield);
    let mox = robot_mox(&mut state, holder);
    let early = mage_first.then(|| put(&mut state, holder, LAGRELLA, Zone::Hand));
    let second = put(&mut state, other, LAGRELLA, Zone::Hand);
    let first = early.unwrap_or_else(|| put(&mut state, holder, LAGRELLA, Zone::Hand));
    assert_eq!(first < second, mage_first);
    lagrella_exiles(&mut state, first, &[mage]);
    to_main_of(&mut state, other);
    lagrella_exiles(&mut state, second, &[mox]);
    let colossus = wins.then(|| put(&mut state, holder, COLOSSUS, Zone::Battlefield));
    fight_beside(&mut state, first, second, colossus);
    for lagrella in [first, second] {
        state.objects.get_mut(lagrella).damage = 1;
    }
    (state, [first, second, mage, mox])
}

/// Plays on to the question for `mox`, which has entered by then. Its owner has only
/// lands in hand, and discards one if `discards`. With `restored`, the game is saved
/// and loaded before the answer.
fn answer_mox(state: &mut GameState, mox: ObjectId, discards: bool, restored: bool, case: &str) {
    run_until(state, |_, decision| {
        matches!(decision, Decision::ChooseEffectOption { source, .. }
            if *source == mox)
    });
    if restored {
        *state = reload(state);
    }
    let owner = state.objects.get(mox).owner;
    let lands = state.players[owner.index()].hand.len();
    assert!(lands > 0, "{case}");
    assert_eq!(zone(state, mox), Zone::Battlefield, "{case}: after entry");
    let Decision::ChooseEffectOption {
        player,
        option_count,
        ..
    } = next(state)
    else {
        panic!("{case}: the land to discard")
    };
    assert_eq!(player, owner, "{case}");
    assert_eq!(usize::from(option_count), lands + 1, "{case}");
    act(state, Action::ChooseEffectOption(u16::from(discards)));
    let (end, left) = if discards {
        (Zone::Battlefield, lands - 1)
    } else {
        (Zone::Graveyard, lands)
    };
    assert_eq!(zone(state, mox), end, "{case}");
    assert_eq!(state.players[owner.index()].hand.len(), left, "{case}");
}

/// Two Lagrellas die together. One holds the Mage, the other a Mox Diamond that was
/// a creature. The name is asked for first, and the Mox asks after it has entered.
#[test]
fn issue1945_two_lagrellas_return_the_mage_and_a_mox() {
    for holder in SEATS {
        for mage_first in [true, false] {
            let (state, [first, second, mage, mox]) = two_lagrellas(holder, mage_first, false);
            for restored in [true, false] {
                for discards in [true, false] {
                    let case =
                        format!("{holder:?} first={mage_first} restored={restored} {discards}");
                    let mut state = if restored {
                        reload(&state)
                    } else {
                        state.clone()
                    };
                    name_bolt(&mut state, mage, restored);
                    answer_mox(&mut state, mox, discards, restored, &case);
                    assert_died_once(&state, &[first, second], &case);
                    assert_goes_on(&mut state, mage, &case);
                }
            }
        }
    }
}

/// One Lagrella holds both cards and dies alone. They return together, whichever she
/// exiled first, and again the Mox asks after it has entered.
#[test]
fn issue1945_one_lagrella_returns_the_mage_and_a_mox() {
    for holder in SEATS {
        for mage_first in [true, false] {
            let other = holder.opponent();
            let mut state = main_of(holder);
            let mage = put(&mut state, other, MEDDLING, Zone::Battlefield);
            let mox = robot_mox(&mut state, holder);
            let colossus = put(&mut state, other, COLOSSUS, Zone::Battlefield);
            let lagrella = put(&mut state, holder, LAGRELLA, Zone::Hand);
            let held = if mage_first { [mage, mox] } else { [mox, mage] };
            lagrella_exiles(&mut state, lagrella, &held);
            fight(&mut state, lagrella, colossus);
            for (mut state, restored) in [(reload(&state), true), (state, false)] {
                let case = format!("{holder:?} mage_first={mage_first} restored={restored}");
                name_bolt(&mut state, mage, restored);
                answer_mox(&mut state, mox, true, restored, &case);
                assert_died_once(&state, &[lagrella], &case);
                assert_goes_on(&mut state, mage, &case);
            }
        }
    }
}

/// Two Lagrellas die while an unblocked Blightsteel Colossus wins the game, under the
/// rule that a loss ends it at once. The finished game keeps no open question, which
/// player exports would refuse.
#[test]
fn issue1945_a_finished_game_keeps_no_question_for_a_mox() {
    for holder in SEATS {
        for mage_first in [true, false] {
            let (mut state, [first, second, mage, mox]) = two_lagrellas(holder, mage_first, true);
            state.engine.runtime_rules.loss_ends_game = true;
            for (mut state, restored) in [(reload(&state), true), (state, false)] {
                let case = format!("{holder:?} mage_first={mage_first} restored={restored}");
                assert_won_without_a_name(&mut state, holder, &[first, second], mage, &case);
                let pending = mtg_kernel::linked_aura_operation_v1::has_pending(&state);
                assert!(!pending, "{case}");
                assert_eq!(zone(&state, mox), Zone::Battlefield, "{case}");
            }
        }
    }
}

/// The same under a spell. The controller of Cloak and Dagger has no library.
/// Traumatic Critique for X = 2 kills Cloak and Dagger, and its caster has to draw.
#[test]
fn issue1945_no_name_is_asked_when_a_spell_ends_the_game() {
    for holder in SEATS {
        let other = holder.opponent();
        let mut libraries = [(); 2].map(|()| vec![id("Island"); 30]);
        libraries[holder.index()].clear();
        let mut state = GameState::new_from_libraries(
            &libraries[0],
            &libraries[1],
            |id| CARD_DEFS[id as usize].object_name.into(),
            0x1945,
        );
        state.active_player = holder;
        state.priority_player = holder;
        state.step = Step::Main1;
        let mage = put(&mut state, other, MEDDLING, Zone::Battlefield);
        let cloak = put(&mut state, holder, CLOAK, Zone::Hand);
        cloak_exiles(&mut state, cloak, mage);

        let critique = put(&mut state, holder, "Traumatic Critique", Zone::Hand);
        run_until(&mut state, priority_for(holder));
        pool(&mut state, holder, &[ManaColor::U, ManaColor::R], 2);
        act(&mut state, Action::CastSpell(critique));
        let wanted = Target::Object(cloak);
        while state.stack.is_empty()
            || !matches!(next(&mut state), Decision::CastSpellOrPass { .. })
        {
            let action = match next(&mut state) {
                Decision::ChooseEffectOption { option_count, .. } => {
                    assert_eq!(option_count, 3, "X is 0, 1 or 2");
                    Action::ChooseEffectOption(2)
                }
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&wanted), "{legal_targets:?}");
                    Action::ChooseTarget(wanted)
                }
                other => panic!("X and the target: {other:?}"),
            };
            act(&mut state, action);
        }
        for (mut state, restored) in [(reload(&state), true), (state, false)] {
            let case = format!("{holder:?} restored={restored}");
            assert_won_without_a_name(&mut state, other, &[cloak], mage, &case);
        }
    }
}

/// Toxic Deluge kills Cloak and Dagger and Phelia.
fn check_deluge(cloak_first: bool) {
    for holder in SEATS {
        let (mut state, [cloak, phelia, mage]) = board(holder, cloak_first, PHELIA, MEDDLING);
        cast_deluge(&mut state, holder);
        for (mut state, restored) in [(reload(&state), true), (state, false)] {
            let case = format!("{holder:?} cloak_first={cloak_first} restored={restored}");
            name_bolt(&mut state, mage, restored);
            assert_died_once(&state, &[cloak, phelia], &case);
            assert_goes_on(&mut state, mage, &case);
        }
    }
}

/// Phelia's death is still to come when the question opens. In the December build
/// this is a control: it passes without the repair too.
#[test]
fn issue1945_toxic_deluge_when_cloak_and_dagger_leaves_first() {
    check_deluge(true);
}

/// Control in both builds: no death is still to come when the question opens. This
/// passes without the repair too.
#[test]
fn issue1945_control_toxic_deluge_when_cloak_and_dagger_leaves_last() {
    check_deluge(false);
}

/// Blightsteel Colossus moves in another way: it is shuffled into its owner's
/// library. Its -1/-1 counters are placed by hand, so that 6 life is enough.
fn check_colossus(cloak_first: bool) {
    for holder in SEATS {
        let (mut state, [cloak, colossus, mage]) = board(holder, cloak_first, COLOSSUS, MEDDLING);
        state.objects.get_mut(colossus).counters.minus1_minus1 = 5;
        cast_deluge(&mut state, holder);
        for (mut state, restored) in [(reload(&state), true), (state, false)] {
            let case = format!("{holder:?} cloak_first={cloak_first} restored={restored}");
            name_bolt(&mut state, mage, restored);
            assert_died_once(&state, &[cloak], &case);
            assert_eq!(zone(&state, colossus), Zone::Library, "{case}");
            assert_eq!(departures(&state, colossus, Zone::Library), 1, "{case}");
            assert_goes_on(&mut state, mage, &case);
        }
    }
}

/// In the December build this is a control: it passes without the repair too.
#[test]
fn issue1945_blightsteel_still_leaves_after_cloak_and_dagger() {
    check_colossus(true);
}

/// Control in both builds: Blightsteel has left before the question opens. This
/// passes without the repair too.
#[test]
fn issue1945_control_blightsteel_leaves_before_cloak_and_dagger() {
    check_colossus(false);
}

/// Enduring Innocence dies with Cloak and Dagger. It triggers as often as when the
/// returned creature asks nothing, and comes back.
#[test]
fn issue1945_triggers_are_the_same_as_without_a_question() {
    for holder in SEATS {
        for cloak_first in [true, false] {
            for restored in [true, false] {
                let triggers = [MEDDLING, ELVES].map(|held| {
                    let case =
                        format!("{holder:?} cloak_first={cloak_first} restored={restored} {held}");
                    let (mut state, [cloak, innocence, returned]) =
                        board(holder, cloak_first, INNOCENCE, held);
                    fight(&mut state, cloak, innocence);
                    if restored {
                        state = reload(&state);
                    }
                    if held == MEDDLING {
                        name_bolt(&mut state, returned, restored);
                    } else {
                        run_until(&mut state, |state, _| {
                            zone(state, cloak) != Zone::Battlefield
                        });
                    }
                    assert_died_once(&state, &[cloak, innocence], &case);
                    assert_eq!(zone(&state, returned), Zone::Battlefield, "{case}");
                    let triggers = triggers_of(&state, innocence);
                    assert_returned(&mut state, innocence, true, &case);
                    triggers
                });
                let case = format!("{holder:?} cloak_first={cloak_first} restored={restored}");
                assert_eq!(triggers[0], triggers[1], "{case}");
            }
        }
    }
}

/// With #1796: a Tidebinder that dies in the same check had stripped Innocence.
/// Cloak and Dagger leaves first. The two deaths after the question still use the
/// answers from before all three. In the December build this is a control.
#[test]
fn issue1945_deaths_after_the_question_look_back_to_before_all_of_them() {
    for owner in SEATS {
        for strips in [true, false] {
            let mut state = main_of(owner);
            let other = owner.opponent();
            let cloak = put(&mut state, owner, CLOAK, Zone::Hand);
            let tidebinder = put(&mut state, other, TIDEBINDER, Zone::Hand);
            let innocence = put(&mut state, owner, INNOCENCE, Zone::Battlefield);
            draw_meets_tidebinder(&mut state, innocence, tidebinder, strips);
            let mage = put(&mut state, other, MEDDLING, Zone::Battlefield);
            cloak_exiles(&mut state, cloak, mage);
            cast_deluge(&mut state, owner);
            for (mut state, restored) in [(reload(&state), true), (state, false)] {
                let case = format!("{owner:?} strips={strips} restored={restored}");
                name_bolt(&mut state, mage, restored);
                assert_died_once(&state, &[cloak, tidebinder, innocence], &case);
                assert_eq!(zone(&state, mage), Zone::Battlefield, "{case}");
                let losses = recorded_losses(&state, innocence);
                assert_eq!(losses, usize::from(strips), "{case}");
                let triggers = triggers_of(&state, innocence);
                assert_eq!(triggers, usize::from(!strips), "{case}");
                assert_returned(&mut state, innocence, !strips, &case);
            }
        }
    }
}

/// At the question each player sees the same whatever card the other one holds.
#[test]
fn issue1945_the_question_shows_no_hidden_card() {
    for holder in SEATS {
        let (state, [cloak, phelia, _]) = board(holder, true, PHELIA, MEDDLING);
        for viewer in SEATS {
            let [one, two] = ["Lava Dart", "Counterspell"].map(|hidden| {
                let mut state = state.clone();
                put(&mut state, viewer.opponent(), hidden, Zone::Hand);
                fight(&mut state, cloak, phelia);
                run_until(&mut state, |_, decision| naming(decision));
                let mut surface = PolicySurfaceV5::new();
                surface.next_decision(&mut state).unwrap();
                let seen = mtg_kernel::rl::observe_policy_v5(&state, &surface, viewer, 0, 0, 0, 1)
                    .unwrap_or_else(|error| panic!("schema 5 observation: {error:?}"));
                serde_json::to_value(&seen).unwrap()
            });
            assert_eq!(one, two, "{holder:?} viewer={viewer:?}");
        }
    }
}
