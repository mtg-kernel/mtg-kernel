//! Export before Phyrexian Metamorph enters, including the copy question itself.
use super::copied_permanent::{
    check_hidden_land_swap, deal, pass_turns, put, reply, settle, shown, BOTH, NAMED,
};
use super::life_payment::in_hand;
use super::*;

const COPY: &str = "Phyrexian Metamorph";
const EXHUME: &str = "Exhume";
const ELVES: &str = "Llanowar Elves";
const BIRDS: &str = "Birds of Paradise";
const WELDER: &str = "Goblin Welder";
const BLACK: &[(ManaColor, u8)] = &[(ManaColor::B, 1), (ManaColor::C, 1)];

fn wait_for_exhume(game: &mut GameState, me: PlayerId, picks: bool, donor: bool) {
    let them = me.opponent();
    let spell = in_hand(game, me, EXHUME);
    let card = in_hand(game, me, COPY);
    put(game, card, Zone::Graveyard);
    if donor {
        let elves = in_hand(game, them, ELVES);
        put(game, elves, Zone::Battlefield);
    }
    if picks {
        for (owner, name) in [(me, BIRDS), (them, BIRDS), (them, WELDER)] {
            let other = in_hand(game, owner, name);
            put(game, other, Zone::Graveyard);
        }
    }
    float(game, me, BLACK);
    float(game, them, &[(ManaColor::R, 1)]);
    act(game, Action::CastSpell(spell)).unwrap();
    assert!(matches!(
        advance_until_decision(game),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(game.stack.last().unwrap().source, spell);
}

/// Stop at the copy menu, or after the 0/0 has died if there was no donor.
fn resolve_exhume(game: &mut GameState, me: PlayerId, picks: bool, donor: bool) -> ObjectId {
    let card = *game.players[me.index()]
        .graveyard
        .iter()
        .find(|&&id| shown(game, id) == COPY)
        .unwrap();
    let generation = game.objects.get(card).zone_change_count;
    let mut answered = 0;
    for _ in 0..16 {
        let decision = advance_until_decision(game);
        let action = match decision {
            Decision::CastSpellOrPass { .. } if !game.stack.is_empty() => Action::Pass,
            Decision::CastSpellOrPass { .. } if !donor => {
                assert_eq!(game.objects.get(card).zone, Zone::Graveyard);
                assert_eq!(game.objects.get(card).zone_change_count, generation + 2);
                return card;
            }
            Decision::ChooseEffectTargets { source, player, .. } if source == card => {
                assert!(donor);
                assert_eq!(player, me);
                assert_eq!(answered, if picks { 2 } else { 0 });
                return card;
            }
            Decision::ChooseEffectTargets {
                legal_targets,
                player,
                ..
            } if picks => {
                let (owner, name) = [(me, COPY), (me.opponent(), BIRDS)][answered];
                assert_eq!(owner, player);
                assert_eq!(legal_targets.len(), 2);
                answered += 1;
                let pick = legal_targets.into_iter().find(
                    |target| matches!(target, Target::Object(id) if shown(game, *id) == name),
                );
                Action::ChooseEffectTarget(pick.unwrap())
            }
            other => panic!("unexpected Exhume decision {other:?}"),
        };
        act(game, action).unwrap();
    }
    panic!("Exhume did not resolve");
}

#[test]
fn issue1728_exhume_on_the_stack_reaches_the_copy_menu_or_finishes() {
    for me in BOTH {
        for (picks, donor) in [(false, true), (true, true), (false, false)] {
            let theirs = ["Lightning Bolt", ELVES, BIRDS, WELDER];
            let mine = [EXHUME, COPY, BIRDS];
            let (mut game, lists) = deal(me, &mine, &theirs);
            wait_for_exhume(&mut game, me, picks, donor);
            let play = |mut state: GameState| {
                let card = resolve_exhume(&mut state, me, picks, donor);
                if donor {
                    let elves = state.players[me.opponent().index()].battlefield[0];
                    assert_eq!(shown(&state, elves), ELVES);
                    act(
                        &mut state,
                        Action::ChooseEffectTarget(Target::Object(elves)),
                    )
                    .unwrap();
                    settle(&mut state, &[]);
                    assert_eq!(shown(&state, card), ELVES);
                    assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
                    if picks {
                        let others = &state.players[me.opponent().index()].battlefield;
                        assert!(others.iter().any(|&id| shown(&state, id) == BIRDS));
                    }
                }
                pass_turns(&mut state, 1, &[]);
                state
            };
            let expected = play(game.clone());
            for viewer in BOTH {
                for (mode, export) in &EXPORT_MODES[1..] {
                    let at = format!("Exhume {me:?} {picks} {donor} {viewer:?} {mode}");
                    let out = export(&token_input(&game, viewer, &lists))
                        .unwrap_or_else(|err| panic!("{at}: {err:?}"));
                    // Start before the session can force passes past the no-donor case.
                    let loaded = super::super::timestamps::imported(&out, viewer, &at);
                    assert_same_outcome(Next::Turns(1), &play(loaded), &expected, &at);
                }
            }
            check_hidden_land_swap(me, &mine, &theirs, |game| {
                wait_for_exhume(game, me, picks, donor);
            });
        }
    }
}

/// Both graveyards are empty at export. Exhume still needs its receipt
/// when a response makes Metamorph eligible before resolution.
#[test]
fn issue1728_exhume_returns_a_metamorph_killed_in_response() {
    use super::copied_permanent::{play_copy, reply_until};
    use super::life_payment::decks;

    const BOLT: &str = "Lightning Bolt";
    let template = import_template();
    for me in BOTH {
        let them = me.opponent();
        let wait = |game: &mut GameState| {
            let donor = in_hand(game, them, ELVES);
            let card = in_hand(game, me, COPY);
            let spell = in_hand(game, me, EXHUME);
            put(game, donor, Zone::Battlefield);
            play_copy(game, me, card, donor);
            float(game, me, BLACK);
            float(game, them, &[(ManaColor::R, 1)]);
            act(game, Action::CastSpell(spell)).unwrap();
            reply_until(game, &[], |g| g.priority_player == them);
            assert_eq!(game.stack.last().unwrap().source, spell);
            assert!(game.players.iter().all(|p| p.graveyard.is_empty()));
        };
        let play = |mut game: GameState| {
            let card = game.players[me.index()].battlefield[0];
            assert_eq!(shown(&game, card), ELVES);
            let bolt = in_hand(&game, them, BOLT);
            act(&mut game, Action::CastSpell(bolt)).unwrap();
            reply_until(&mut game, &[card], |g| {
                g.objects.get(bolt).zone == Zone::Graveyard
            });
            assert_eq!(game.objects.get(card).zone, Zone::Graveyard);
            assert_eq!(shown(&game, card), COPY);
            assert_eq!(resolve_exhume(&mut game, me, false, true), card);
            answer(&game, me, EXHUME, false, true)
        };
        // Legacy projections can refill the hidden hand. With one library
        // slot and two Bolts, every projection still has a legal response.
        let mine = [COPY, EXHUME, "Swamp", "Island", "Forest", "Forest"];
        let theirs = [ELVES, BOLT, BOLT, "Mountain", "Plains", "Swamp"];
        let lists = decks(me, &mine, &theirs);
        let draws = [&ALTERNATE_THREE[..], &ALTERNATE_THREE[..4]].concat();
        let mut game = copy_game_starting(&lists, &draws, me);
        wait(&mut game);
        let expected = play(game.clone());
        for viewer in BOTH {
            for (mode, export) in &EXPORT_MODES[1..] {
                let at = format!("Exhume after Bolt {me:?} {viewer:?} {mode}");
                let out = export(&token_input(&game, viewer, &lists))
                    .unwrap_or_else(|err| panic!("{at}: {err:?}"));
                let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                let loaded = payload.import().unwrap_or_else(|err| panic!("{at}: {err}"));
                let result = play(loaded.game_state().clone());
                assert_same_outcome(Next::Turns(1), &result, &expected, &at);
            }
        }
        check_hidden_land_swap(me, &mine[..2], &theirs[..2], wait);
    }
}

const AURA: &str = "Animate Dead";
const NIGHTMARE: &str = "Recurring Nightmare";
const OATH: &str = "Oath of Druids";
const MOX: &str = "Mox Emerald";
const TINKER: &str = "Tinker";
const FLASH: &str = "Flash";
const BREACH: &str = "Through the Breach";
const SHALLOW: &str = "Shallow Grave";
const DANCE: &str = "Corpse Dance";

fn wait_for_spell(game: &mut GameState, me: PlayerId, route: &str) {
    use super::copied_permanent::{BLUE, THREE};

    let spell = in_hand(game, me, route);
    let donor = in_hand(game, me.opponent(), ELVES);
    put(game, donor, Zone::Battlefield);
    if matches!(route, SHALLOW | DANCE) {
        let card = in_hand(game, me, COPY);
        put(game, card, Zone::Graveyard);
    }
    let mana: &[(ManaColor, u8)] = match route {
        SHALLOW => BLACK,
        DANCE => &[(ManaColor::B, 1), (ManaColor::C, 2)],
        FLASH => &BLUE,
        BREACH => &[(ManaColor::R, 1), (ManaColor::C, 4)],
        TINKER => {
            let mox = in_hand(game, me, MOX);
            put(game, mox, Zone::Battlefield);
            &THREE
        }
        _ => unreachable!(),
    };
    float(game, me, mana);
    float(game, me.opponent(), &[(ManaColor::R, 1)]);
    act(game, Action::CastSpell(spell)).unwrap();
    if route == TINKER {
        let mox = game.players[me.index()].battlefield[0];
        act(game, Action::ChooseCostTarget(mox)).unwrap();
    }
    if route == FLASH {
        // Pay for the Elves after copying them.
        float(game, me, &[(ManaColor::G, 1)]);
    }
    assert!(matches!(
        advance_until_decision(game),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(game.stack.last().unwrap().source, spell);
}

fn reach_copy(game: &mut GameState, route: &str) {
    let spell = game.stack.last().unwrap();
    assert_eq!(shown(game, spell.source), route);
    if route == TINKER {
        let paid = &spell.v4.paid_cost_refs;
        assert_eq!(paid.len(), 1);
        let mox = paid[0].object;
        assert_eq!(shown(game, mox), MOX);
        assert_eq!(game.objects.get(mox).zone, Zone::Graveyard);
    }
    for _ in 0..12 {
        let action = match advance_until_decision(game) {
            Decision::CastSpellOrPass { .. } if !game.stack.is_empty() => Action::Pass,
            Decision::ChooseEffectTargets { source, .. } if shown(game, source) == COPY => return,
            Decision::ChooseEffectTargets {
                source,
                legal_targets,
                ..
            } if shown(game, source) == route => {
                let pick = legal_targets.into_iter().find(
                    |target| matches!(target, Target::Object(id) if shown(game, *id) == COPY),
                );
                Action::ChooseEffectTarget(pick.unwrap())
            }
            other => panic!("expected a copy question from {route}: {other:?}"),
        };
        act(game, action).unwrap();
    }
    panic!("{route} did not offer a copy");
}

fn check_waiting_spell(route: &'static str) {
    use super::life_payment::decks;

    for me in BOTH {
        let them = me.opponent();
        // No hand slots after paying for Tinker. For Flash and Breach,
        // two copies and only one library slot guarantee a legal pick
        // even when the opponent's projection refills the hidden hand.
        let mine = match route {
            TINKER => [route, MOX, "Island", COPY, "Sol Ring", "Forest"],
            FLASH | BREACH => [route, COPY, "Island", COPY, "Plains", "Forest"],
            _ => [route, COPY, "Island", "Swamp", "Plains", "Forest"],
        };
        let theirs = [ELVES, "Lightning Bolt", "Mountain", "Island", "Swamp"];
        let lists = decks(me, &mine, &theirs);
        let draws = [me, them, me, them, them, me, me, me];
        let count = if route == TINKER { 5 } else { 8 };
        let mut game = copy_game_starting(&lists, &draws[..count], me);
        wait_for_spell(&mut game, me, route);
        let mut menu = game.clone();
        reach_copy(&mut menu, route);
        let expected = answer(&menu, me, route, false, true);
        for viewer in BOTH {
            for (mode, export) in &EXPORT_MODES[1..] {
                let at = format!("{route} {me:?} {viewer:?} {mode}");
                let out = export(&token_input(&game, viewer, &lists))
                    .unwrap_or_else(|err| panic!("{at}: {err:?}"));
                let mut loaded = super::super::timestamps::imported(&out, viewer, &at);
                reach_copy(&mut loaded, route);
                let result = answer(&loaded, me, route, false, true);
                assert_same_outcome(Next::Turns(1), &result, &expected, &at);
                if matches!(route, TINKER | FLASH | BREACH) {
                    let read = export(&token_input(&menu, viewer, &lists));
                    assert_export_refused(read, RefusalCodeV1::R3, NAMED, &at);
                }
            }
        }
        check_hidden_land_swap(me, &[route, MOX, COPY], &theirs[..2], |state| {
            wait_for_spell(state, me, route);
        });
    }
}

/// Moving the only Metamorph between hand and library changes whether
/// the spell can put it into play. Its opponent cannot see that yet.
#[test]
fn issue1728_waiting_spell_does_not_locate_a_hidden_metamorph() {
    for me in BOTH {
        for route in [TINKER, FLASH, BREACH] {
            let world = |swap| {
                let mut mine = [route, MOX, "Plains", "Island", COPY, "Swamp"];
                if swap {
                    mine.swap(4, 5);
                }
                let (mut game, lists) = deal(me, &mine, &[ELVES, "Lightning Bolt"]);
                wait_for_spell(&mut game, me, route);
                (game, lists)
            };
            let (hand, lists) = world(false);
            let (library, _) = world(true);
            for (mode, export) in &EXPORT_MODES[1..] {
                let read = |g| export(&token_input(g, me.opponent(), &lists)).unwrap();
                assert!(read(&hand).bytes == read(&library).bytes, "{route} {mode}");
            }
        }
    }
}

#[test]
fn issue1728_waiting_tinker_keeps_its_sacrifice_and_finds_metamorph() {
    check_waiting_spell(TINKER);
}

#[test]
fn issue1728_waiting_flash_can_put_metamorph_from_hand() {
    check_waiting_spell(FLASH);
}

#[test]
fn issue1728_waiting_breach_can_put_metamorph_from_hand() {
    check_waiting_spell(BREACH);
}

#[test]
fn issue1728_waiting_shallow_grave_can_return_metamorph() {
    check_waiting_spell(SHALLOW);
}

#[test]
fn issue1728_waiting_corpse_dance_can_return_metamorph() {
    check_waiting_spell(DANCE);
}

/// Oath reveals a land and then the creature. The fifth hand card can
/// trade places with a land below that prefix without changing the play.
fn question(
    me: PlayerId,
    route: &str,
    picks: bool,
    swap: Option<PlayerId>,
) -> (GameState, [Vec<u16>; 2]) {
    let mut mine = [
        route, COPY, BIRDS, MOX, "Plains", "Forest", "Forest", "Swamp",
    ];
    if route == OATH {
        mine.swap(1, 6);
    }
    let mut theirs = [
        "Lightning Bolt",
        ELVES,
        BIRDS,
        WELDER,
        "Plains",
        "Island",
        "Island",
        "Swamp",
    ];
    if let Some(seat) = swap {
        if seat == me {
            mine.swap(4, 7);
        } else {
            theirs.swap(4, 7);
        }
    }
    let (mut game, lists) = deal(me, &mine, &theirs);
    if route == EXHUME {
        wait_for_exhume(&mut game, me, picks, true);
        resolve_exhume(&mut game, me, picks, true);
        return (game, lists);
    }
    if matches!(route, SHALLOW | DANCE) {
        wait_for_spell(&mut game, me, route);
        reach_copy(&mut game, route);
        return (game, lists);
    }
    let source = in_hand(&game, me, route);
    let donor = in_hand(&game, me.opponent(), ELVES);
    put(&mut game, donor, Zone::Battlefield);
    let mut targets = Vec::new();
    if route != OATH {
        let card = in_hand(&game, me, COPY);
        put(&mut game, card, Zone::Graveyard);
        targets.push(card);
    }
    if route == AURA {
        float(&mut game, me, BLACK);
        act(&mut game, Action::CastSpell(source)).unwrap();
    } else {
        put(&mut game, source, Zone::Battlefield);
        if route != OATH {
            let cost = in_hand(&game, me, if route == WELDER { MOX } else { BIRDS });
            put(&mut game, cost, Zone::Battlefield);
            if route == WELDER {
                pass_turns(&mut game, 2, &[]);
            }
            targets.push(cost);
            act(&mut game, Action::ActivateAbility(source, 0)).unwrap();
        }
    }
    for _ in 0..160 {
        let decision = advance_until_decision(&mut game);
        let action = match &decision {
            Decision::ChooseEffectTargets { source, .. } if shown(&game, *source) == COPY => {
                return (game, lists);
            }
            Decision::ChooseEffectOption { .. } if route == OATH => Action::ChooseEffectOption(0),
            Decision::ChooseCostTargets { candidates, .. } => {
                Action::ChooseCostTarget(candidates[0])
            }
            _ => reply(&decision, &targets),
        };
        act(&mut game, action).unwrap();
    }
    panic!("no copy question for {route}");
}

fn answer(game: &GameState, me: PlayerId, route: &str, picks: bool, copy: bool) -> GameState {
    let mut game = game.clone();
    let decision = advance_until_decision(&mut game);
    let Decision::ChooseEffectTargets {
        source,
        player,
        legal_targets,
        can_finish: true,
        ..
    } = decision
    else {
        panic!("{route}: {decision:?}");
    };
    assert_eq!(player, me);
    assert_eq!(shown(&game, source), COPY);
    let from = match route {
        OATH | TINKER => Zone::Library,
        FLASH | BREACH => Zone::Hand,
        _ => Zone::Graveyard,
    };
    assert_eq!(game.objects.get(source).zone, from);
    let mut menu: Vec<_> = legal_targets
        .iter()
        .map(|target| match target {
            Target::Object(id) => (shown(&game, *id), *target),
            _ => panic!("unexpected donor"),
        })
        .collect();
    menu.sort_by_key(|&(name, _)| name);
    let names: Vec<_> = menu.iter().map(|&(name, _)| name).collect();
    let donor = if route == WELDER {
        assert_eq!(names, [WELDER, ELVES, MOX]);
        MOX
    } else {
        assert_eq!(names, [ELVES]);
        ELVES
    };
    if route == OATH {
        for viewer in BOTH {
            let top = game.known_library_cards(viewer, me);
            assert_eq!(top.len(), 2);
            assert_eq!(shown(&game, top[0].object), "Forest");
            assert_eq!(top[1].object, source);
        }
    }
    let pick = menu.iter().find(|(name, _)| *name == donor).unwrap().1;
    let action = if copy {
        Action::ChooseEffectTarget(pick)
    } else {
        Action::FinishEffectSelection
    };
    act(&mut game, action).unwrap();
    if route == FLASH && copy {
        assert!(matches!(
            advance_until_decision(&mut game),
            Decision::ChooseEffectOption { .. }
        ));
        act(&mut game, Action::ChooseEffectOption(0)).unwrap();
    }
    settle(&mut game, &[]);
    let mine = &game.players[me.index()];
    let buried = |name| mine.graveyard.iter().any(|&id| shown(&game, id) == name);
    if copy {
        assert!(mine.battlefield.contains(&source));
        assert_eq!(shown(&game, source), donor);
    } else {
        assert!(mine.graveyard.contains(&source));
    }
    match route {
        TINKER => assert!(buried(MOX)),
        AURA if copy => {
            let aura = mine
                .battlefield
                .iter()
                .find(|&&id| shown(&game, id) == AURA);
            let link = game.objects.get(*aura.unwrap()).v4.attached_to.unwrap();
            assert_eq!(link.object, source);
        }
        AURA => assert!(buried(AURA)),
        WELDER => {
            assert!(buried(MOX));
            let welder = mine
                .battlefield
                .iter()
                .find(|&&id| shown(&game, id) == WELDER);
            assert!(game.objects.get(*welder.unwrap()).tapped);
        }
        NIGHTMARE => {
            assert!(buried(BIRDS));
            assert!(mine.hand.iter().any(|&id| shown(&game, id) == NIGHTMARE));
        }
        OATH => {
            assert!(buried("Forest"));
            assert_eq!(mine.graveyard.len(), if copy { 1 } else { 2 });
        }
        EXHUME if picks => {
            let theirs = &game.players[me.opponent().index()];
            assert!(theirs
                .battlefield
                .iter()
                .any(|&id| shown(&game, id) == BIRDS));
            assert!(theirs
                .graveyard
                .iter()
                .any(|&id| shown(&game, id) == WELDER));
        }
        _ => {}
    }
    pass_turns(&mut game, 1, &[]);
    if copy {
        match route {
            SHALLOW | DANCE => assert_eq!(game.objects.get(source).zone, Zone::Exile),
            BREACH => assert_eq!(game.objects.get(source).zone, Zone::Graveyard),
            _ => {}
        }
    }
    game
}

fn check_question(route: &str, picks: bool) {
    let template = import_template();
    for me in BOTH {
        let (game, lists) = question(me, route, picks, None);
        let expected = [true, false].map(|copy| (copy, answer(&game, me, route, picks, copy)));
        for viewer in BOTH {
            let hidden = viewer.opponent();
            let (other, _) = question(me, route, picks, Some(hidden));
            in_hand(&game, hidden, "Plains");
            in_hand(&other, hidden, "Swamp");
            for (mode, export) in EXPORT_MODES {
                let at = format!("{route} {picks} {me:?} {viewer:?} {mode}");
                let read = |state| export(&token_input(state, viewer, &lists));
                if mode == "v1" {
                    assert_export_refused(read(&game), RefusalCodeV1::R3, NAMED, &at);
                    continue;
                }
                let out = read(&game).unwrap_or_else(|err| panic!("{at}: {err:?}"));
                assert!(out.bytes == read(&other).unwrap().bytes, "{at}");
                let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                let loaded = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                let session = loaded.import().unwrap_or_else(|err| panic!("{at}: {err}"));
                for (copy, original) in &expected {
                    let result = answer(session.game_state(), me, route, picks, *copy);
                    assert_same_outcome(Next::Turns(1), &result, original, &at);
                }
            }
        }
    }
}

#[test]
fn issue1728_animate_dead_attaches_after_the_copy_question() {
    check_question(AURA, false);
}

#[test]
fn issue1728_welder_can_copy_the_outgoing_artifact() {
    check_question(WELDER, false);
}

#[test]
fn issue1728_nightmare_is_paid_once_at_the_copy_question() {
    check_question(NIGHTMARE, false);
}

#[test]
fn issue1728_oath_keeps_the_revealed_prefix_at_the_copy_question() {
    check_question(OATH, false);
}

#[test]
fn issue1728_exhume_keeps_the_graveyard_picks_at_the_copy_question() {
    check_question(EXHUME, false);
    check_question(EXHUME, true);
}

#[test]
fn issue1728_shallow_grave_exiles_the_copy_after_the_question() {
    check_question(SHALLOW, false);
}

#[test]
fn issue1728_corpse_dance_exiles_the_copy_after_the_question() {
    check_question(DANCE, false);
}
