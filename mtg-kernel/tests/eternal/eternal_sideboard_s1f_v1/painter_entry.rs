//! "As this creature enters, choose a color" (Painter's Servant) belongs to the
//! entry (614.12). A Painter that entered without that ability is never asked.
use super::painter_order::{disenchant, main_phase, painter, replay};
use super::*;
use mtg_kernel::card_def::mana_colors_mask;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use ManaColor::{B, R, U, W};

const PAINTER: &str = "Painter's Servant";
const DRESS: &str = "Dress Down";
/// Red's place in WUBRG order.
const RED: u16 = 3;

#[test]
fn issue1449_saheeli_copying_painter_never_chooses() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let original = painter(&mut state, R);
        let blast = put(&mut state, player, "Blue Elemental Blast", Zone::Hand);
        let ring = entered(&mut state, player, "Sol Ring");
        let saheeli = entered(&mut state, player, "Saheeli, Sublime Artificer");
        activate(
            &mut state,
            saheeli,
            0,
            &[Target::Object(ring), Target::Object(original)],
        );
        replay(&mut state, |game| {
            settled(game);
            assert_eq!(engine::effective_name(game, ring), PAINTER);
            never_chooses(game, ring, "Saheeli's copy");
            assert_eq!(chosen(game, original), Some(R));
            check_red(game, player, blast, true, "original present");
            disenchant(game, original);
            never_chooses(game, ring, "original gone");
            assert_eq!(color(game, blast), mana_color_mask(U));
            pass_until(game, |s| s.active_player != player);
            assert_eq!(engine::effective_name(game, ring), "Sol Ring");
            assert_eq!(chosen(game, ring), None);
        });
    }
}

#[test]
fn issue1449_lair_under_a_moon_never_chooses_after_removal() {
    for player in [P0, P1] {
        for (setter, mana) in [
            ("Blood Moon", &[R][..]),
            ("Magus of the Moon", &[R][..]),
            ("Harbinger of the Seas", &[U, U][..]),
        ] {
            let mut state = main_phase(player);
            let moon = put(&mut state, player, setter, Zone::Hand);
            pool(&mut state, player, mana, 3 - mana.len() as u8);
            cast(&mut state, moon, &[]);
            settled(&mut state);
            let lair = put(&mut state, player, "Valgavoth's Lair", Zone::Hand);
            act(&mut state, Action::PlayLand(lair));
            never_chooses(&mut state, lair, setter);
            assert!(!state.objects.get(lair).tapped);
            replay(&mut state, |game| {
                if setter == "Blood Moon" {
                    disenchant(game, moon);
                } else {
                    let bolt = put(game, player, "Lightning Bolt", Zone::Hand);
                    pool(game, player, &[R], 0);
                    cast(game, bolt, &[Target::Object(moon)]);
                    settled(game);
                }
                assert_eq!(zone(game, moon), Zone::Graveyard);
                never_chooses(game, lair, setter);
                let mut loaded = restored(game);
                let before = loaded.state_hash();
                assert!(engine::step(&mut loaded, Action::ChooseEffectOption(2)).is_err());
                assert_eq!(loaded.state_hash(), before);
                assert!(matches!(
                    next(game),
                    Decision::CastSpellOrPass { mana_abilities, .. }
                        if !mana_abilities.contains(&lair)
                ));
                // A genuine return of the very same card still asks once.
                for zone in [Zone::Exile, Zone::Battlefield] {
                    event::propose_and_commit(game, ProposedEvent::zone_change(lair, zone));
                }
                assert_eq!(choices(game, true, None, &[2]), [(lair, 5)]);
                assert_eq!(chosen(game, lair), Some(B));
                game.objects.get_mut(lair).tapped = false;
                act(game, Action::ActivateManaAbility(lair));
                assert_eq!(game.players[player.index()].mana_pool[B.pool_index()], 1);
            });
        }
    }
}

#[test]
fn issue1449_lair_keeps_the_color_chosen_before_blood_moon() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let lair = put(&mut state, player, "Valgavoth's Lair", Zone::Hand);
        act(&mut state, Action::PlayLand(lair));
        assert_eq!(choices(&mut state, true, None, &[2]), [(lair, 5)]);
        let moon = put(&mut state, player, "Blood Moon", Zone::Hand);
        pool(&mut state, player, &[R], 2);
        cast(&mut state, moon, &[]);
        settled(&mut state);
        replay(&mut state, |game| {
            assert_eq!(chosen(game, lair), Some(B));
            disenchant(game, moon);
            assert_eq!(chosen(game, lair), Some(B));
            game.objects.get_mut(lair).tapped = false;
            act(game, Action::ActivateManaAbility(lair));
            assert_eq!(game.players[player.index()].mana_pool[B.pool_index()], 1);
        });
    }
}

/// Settles, putting `pick` in when offered and answering each option choice with
/// the next of `answers`. Returns who asked and how many options they had. With
/// `reload` each choice is answered by a reloaded game.
fn choices(
    state: &mut GameState,
    reload: bool,
    mut pick: Option<ObjectId>,
    answers: &[u16],
) -> Vec<(ObjectId, u16)> {
    let mut asked = Vec::new();
    while let Some(decision) = settle(state) {
        if reload {
            *state = restored(state);
            assert_eq!(next(state), decision);
        }
        let action = match decision {
            Decision::ChooseEffectOption {
                source,
                option_count,
                ..
            } => {
                let answer = answers[asked.len()];
                asked.push((source, option_count));
                Action::ChooseEffectOption(answer)
            }
            Decision::ChooseEffectTargets {
                ref legal_targets, ..
            } if pick.is_some_and(|id| legal_targets.contains(&Target::Object(id))) => {
                Action::ChooseEffectTarget(Target::Object(pick.take().unwrap()))
            }
            other => first_answer(other),
        };
        act(state, action);
    }
    asked
}

fn chosen(state: &GameState, object: ObjectId) -> Option<ManaColor> {
    state.objects.get(object).v4.chosen_color
}

/// No choice is offered or accepted, now or after a reload.
fn never_chooses(state: &mut GameState, object: ObjectId, what: &str) {
    replay(state, |game| {
        let decision = next(game);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{what}: {decision:?}"
        );
        let before = game.state_hash();
        for option in 0..5 {
            assert!(
                engine::step(game, Action::ChooseEffectOption(option)).is_err(),
                "{what}: a stray answer"
            );
        }
        assert_eq!(game.state_hash(), before);
        assert_eq!(chosen(game, object), None, "{what}");
    });
}

/// Whether some Painter makes everything red: a blue card in hand is red
/// too, and Blue Elemental Blast has a red permanent to destroy.
fn check_red(state: &GameState, player: PlayerId, blast: ObjectId, red: bool, what: &str) {
    for mut game in [state.clone(), restored(state)] {
        let colors: &[ManaColor] = if red { &[U, R] } else { &[U] };
        assert_eq!(color(&game, blast), mana_colors_mask(colors), "{what}");
        pool(&mut game, player, &[U], 0);
        assert_eq!(castable(&mut game, blast), red, "{what}");
    }
}

fn cast_dress_down(state: &mut GameState, player: PlayerId) -> ObjectId {
    let dress = put(state, player, DRESS, Zone::Hand);
    pool(state, player, &[U], 1);
    cast(state, dress, &[]);
    settled(state);
    assert_eq!(zone(state, dress), Zone::Battlefield);
    dress
}

/// `player` casts a Painter's Servant beside a Dress Down, so it enters without
/// its ability.
fn cast_without_ability(state: &mut GameState, player: PlayerId) -> ObjectId {
    let source = put(state, player, PAINTER, Zone::Hand);
    pool(state, player, &[], 2);
    cast(state, source, &[]);
    settled(state);
    assert_eq!(zone(state, source), Zone::Battlefield);
    assert_eq!(chosen(state, source), None);
    source
}

/// A main phase of `player` with a Painter's Servant that never chose,
/// Dress Down gone and a Blue Elemental Blast in hand.
fn colorless_painter(player: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut state = main_phase(player);
    let blast = put(&mut state, player, "Blue Elemental Blast", Zone::Hand);
    let dress = cast_dress_down(&mut state, player);
    let source = cast_without_ability(&mut state, player);
    disenchant(&mut state, dress);
    (state, source, blast)
}

/// Disenchant destroys `target`. Returns who asked then; the answer is red.
fn disenchant_and_choose(
    state: &mut GameState,
    reload: bool,
    target: ObjectId,
) -> Vec<(ObjectId, u16)> {
    let player = state.active_player;
    let remove = put(state, player, "Disenchant", Zone::Hand);
    pool(state, player, &[W], 1);
    cast(state, remove, &[Target::Object(target)]);
    let asked = choices(state, reload, None, &[RED]);
    assert_eq!(zone(state, target), Zone::Graveyard);
    asked
}

/// Reanimate returns `card`. Returns who asked then; the answer is red.
fn reanimate_and_choose(
    state: &mut GameState,
    reload: bool,
    card: ObjectId,
) -> Vec<(ObjectId, u16)> {
    let player = state.active_player;
    let reanimate = put(state, player, "Reanimate", Zone::Hand);
    pool(state, player, &[B], 0);
    cast(state, reanimate, &[Target::Object(card)]);
    let asked = choices(state, reload, None, &[RED]);
    assert_eq!(zone(state, card), Zone::Battlefield);
    asked
}

/// `player`'s Abhorrent Oculus manifests the card `name` from their library in
/// the opponent's upkeep. Stops in the opponent's first main phase.
fn manifests_for_the_opponent(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    entered(state, player, "Abhorrent Oculus");
    let hidden = put(state, player, name, Zone::Library);
    run_until(
        state,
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
    hidden
}

/// As above. Stops in the first main phase of `player` after it.
fn manifests(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let hidden = manifests_for_the_opponent(state, player, name);
    pass_until(state, |s| {
        s.active_player == player && s.step == Step::Main1
    });
    assert!(state.objects.get(hidden).v4.face_down_v1.is_some());
    hidden
}

/// What `viewer` sees of the game, and the question that is open.
fn seen_by(state: &GameState, viewer: PlayerId) -> (serde_json::Value, Decision) {
    let surface = PolicySurfaceV5::new();
    let view = mtg_kernel::rl::observe_policy_v5(state, &surface, viewer, 0, 0, 0, 1).unwrap();
    let question = next(&mut state.clone());
    (serde_json::to_value(&view).unwrap(), question)
}

/// A manifested Painter that is turned face up doesn't enter, so it chooses no
/// color. Once it has left and returned face up it chooses as usual.
#[test]
fn issue1449_a_painter_turned_face_up_never_chooses_a_color() {
    for player in [P0, P1] {
        for reload in [false, true] {
            let mut state = main_phase(player);
            let blast = put(&mut state, player, "Blue Elemental Blast", Zone::Hand);
            let source = manifests(&mut state, player, PAINTER);
            if reload {
                state = restored(&state);
            }
            pool(&mut state, player, &[], 2);
            activate(&mut state, source, 255, &[]);
            assert!(state.objects.get(source).v4.face_down_v1.is_none());
            assert_eq!(zone(&state, source), Zone::Battlefield);
            never_chooses(&mut state, source, "turned face up");
            assert_eq!(color(&state, source), 0);
            check_red(&state, player, blast, false, "turned face up");

            disenchant(&mut state, source);
            assert_eq!(
                reanimate_and_choose(&mut state, reload, source),
                [(source, 5)]
            );
            assert_eq!(chosen(&state, source), Some(R));
            check_red(&state, player, blast, true, "returned");
        }
    }
}

/// A Painter cast beside Dress Down has no color to choose, however Dress Down
/// leaves afterwards.
#[test]
fn issue1449_a_painter_cast_under_dress_down_never_chooses_a_color() {
    for player in [P0, P1] {
        for way in [
            "Disenchant",
            "Seal of Cleansing",
            "Echoing Truth",
            "its end step",
        ] {
            let mut state = main_phase(player);
            let blast = put(&mut state, player, "Blue Elemental Blast", Zone::Hand);
            let bolt = put(&mut state, player, "Lightning Bolt", Zone::Hand);
            let seal = entered(&mut state, player, "Seal of Cleansing");
            let dress = cast_dress_down(&mut state, player);
            let source = cast_without_ability(&mut state, player);
            never_chooses(&mut state, source, "beside Dress Down");
            match way {
                "Disenchant" => disenchant(&mut state, dress),
                "Seal of Cleansing" => {
                    activate(&mut state, seal, 0, &[Target::Object(dress)]);
                    settled(&mut state);
                    assert_eq!(zone(&state, dress), Zone::Graveyard);
                }
                "Echoing Truth" => {
                    let bounce = put(&mut state, player, way, Zone::Hand);
                    pool(&mut state, player, &[U], 1);
                    cast(&mut state, bounce, &[Target::Object(dress)]);
                    settled(&mut state);
                    assert_eq!(zone(&state, dress), Zone::Hand);
                }
                "its end step" => pass_until(&mut state, |s| zone(s, dress) == Zone::Graveyard),
                other => panic!("{other}"),
            }
            never_chooses(&mut state, source, way);
            assert_eq!(color(&state, bolt), mana_color_mask(R), "{way}");
            assert_eq!(color(&state, source), 0, "{way}");
            check_red(&state, player, blast, false, way);
        }
    }
}

/// An older Painter that never chose doesn't stop or answer the choice of one
/// that enters now. The older one chooses when it leaves and returns, with
/// the same object id. A Dress Down that was gone by then doesn't matter.
#[test]
fn issue1449_each_fresh_entry_still_chooses() {
    for player in [P0, P1] {
        for reload in [false, true] {
            let (mut state, older, blast) = colorless_painter(player);

            let mut fresh = state.clone();
            let second = put(&mut fresh, player, PAINTER, Zone::Hand);
            pool(&mut fresh, player, &[], 2);
            cast(&mut fresh, second, &[]);
            assert_eq!(choices(&mut fresh, reload, None, &[RED]), [(second, 5)]);
            assert_eq!(chosen(&fresh, second), Some(R));
            check_red(&fresh, player, blast, true, "the second Painter");
            never_chooses(&mut fresh, older, "beside the second Painter");

            // Phantasmal Image: copy the only creature, then the color.
            let mut copied = state.clone();
            let image = put(&mut copied, player, "Phantasmal Image", Zone::Hand);
            pool(&mut copied, player, &[U], 1);
            cast(&mut copied, image, &[]);
            assert_eq!(
                choices(&mut copied, reload, None, &[1, RED]),
                [(image, 2), (image, 5)]
            );
            assert_eq!(chosen(&copied, image), Some(R));
            check_red(&copied, player, blast, true, "a copy as it enters");
            never_chooses(&mut copied, older, "beside the copy");

            disenchant(&mut state, older);
            let mut token = state.clone();
            assert_eq!(
                reanimate_and_choose(&mut state, reload, older),
                [(older, 5)]
            );
            assert_eq!(chosen(&state, older), Some(R));
            check_red(&state, player, blast, true, "returned");

            // Lazotep Quarry: a token that's a copy of the exiled card.
            let quarry = put(&mut token, player, "Lazotep Quarry", Zone::Battlefield);
            pool(&mut token, player, &[], 4);
            activate(&mut token, quarry, 0, &[Target::Object(older)]);
            let asked = choices(&mut token, reload, None, &[RED]);
            let tokens = named(&token, player, PAINTER);
            assert_eq!(tokens.len(), 1);
            assert!(token.objects.get(tokens[0]).v4.is_token);
            assert_eq!(asked, [(tokens[0], 5)]);
            assert_eq!(chosen(&token, tokens[0]), Some(R));
            check_red(&token, player, blast, true, "a token");
        }
    }
}

/// Flash's payment waits for the color (#1104), also beside an older Painter
/// that never chose.
#[test]
fn issue1449_flash_still_asks_for_the_color_before_its_payment() {
    for player in [P0, P1] {
        for reload in [false, true] {
            for (payment, expected) in [(0, Zone::Battlefield), (1, Zone::Graveyard)] {
                let (mut state, older, blast) = colorless_painter(player);
                let entering = put(&mut state, player, PAINTER, Zone::Hand);
                let flash = put(&mut state, player, "Flash", Zone::Hand);
                pool(&mut state, player, &[U], 1);
                cast(&mut state, flash, &[]);
                assert_eq!(
                    choices(&mut state, reload, Some(entering), &[RED, payment]),
                    [(entering, 5), (flash, 2)]
                );
                assert_eq!(zone(&state, entering), expected);
                let stays = expected == Zone::Battlefield;
                check_red(&state, player, blast, stays, "after Flash");
                never_chooses(&mut state, older, "after Flash");
            }
        }
    }
}

/// A color chosen before Dress Down is kept through it and after it. So is one
/// that a Painter has in an older save although it had none to choose.
#[test]
fn issue1449_a_stored_color_is_kept() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let blast = put(&mut state, player, "Blue Elemental Blast", Zone::Hand);
        let source = painter(&mut state, R);
        let dress = cast_dress_down(&mut state, player);
        disenchant(&mut state, dress);
        let (mut old, late, old_blast) = colorless_painter(player);
        old.objects.get_mut(late).v4.chosen_color = Some(R);
        for (mut game, source, blast) in [(state, source, blast), (old, late, old_blast)] {
            replay(&mut game, |game| {
                assert!(matches!(next(game), Decision::CastSpellOrPass { .. }));
                assert_eq!(chosen(game, source), Some(R));
            });
            check_red(&game, player, blast, true, "a stored color");
        }
    }
}

/// `player`'s Show and Tell puts `first` from their hand and `second` from the
/// other player's onto the battlefield together. Returns the Painter and Dress Down.
fn enter_together(
    state: &mut GameState,
    player: PlayerId,
    [first, second]: [&str; 2],
) -> (ObjectId, ObjectId) {
    let cards = [
        put(state, player, first, Zone::Hand),
        put(state, player.opponent(), second, Zone::Hand),
    ];
    let show = put(state, player, "Show and Tell", Zone::Hand);
    pool(state, player, &[U], 2);
    cast(state, show, &[]);
    for card in cards {
        match settle(state) {
            Some(Decision::ChooseEffectTargets { legal_targets, .. }) => {
                assert!(legal_targets.contains(&Target::Object(card)));
                act(state, Action::ChooseEffectTarget(Target::Object(card)));
            }
            other => panic!("expected the card to put in, got {other:?}"),
        }
    }
    settled(state);
    for card in cards {
        assert_eq!(zone(state, card), Zone::Battlefield);
        assert_eq!(chosen(state, card), None);
    }
    if first == PAINTER {
        (cards[0], cards[1])
    } else {
        (cards[1], cards[0])
    }
}

/// This pins the late prompt kept since December.
/// Show and Tell puts both cards in together, so CR 614.12 requires the color
/// before either enters. The engine still waits until Dress Down leaves.
#[test]
fn issue1449_a_painter_that_enters_together_with_dress_down_still_chooses() {
    for player in [P0, P1] {
        for reload in [false, true] {
            for cards in [[PAINTER, DRESS], [DRESS, PAINTER]] {
                let mut state = main_phase(player);
                let (source, dress) = enter_together(&mut state, player, cards);
                assert_eq!(
                    disenchant_and_choose(&mut state, reload, dress),
                    [(source, 5)],
                    "{cards:?}"
                );
                assert_eq!(chosen(&state, source), Some(R));
            }
        }
    }
}

/// An older save can be open at the color question of a Painter that was cast under
/// Dress Down. The question is gone after loading, an answer to it is refused, and
/// the game plays on. A question that the Painter does owe stays open.
#[test]
fn issue1449_an_older_save_at_the_wrong_question_plays_on() {
    for player in [P0, P1] {
        let mut state = main_phase(player);
        let blast = put(&mut state, player, "Blue Elemental Blast", Zone::Hand);
        let (source, dress) = enter_together(&mut state, player, [DRESS, PAINTER]);
        let remove = put(&mut state, player, "Disenchant", Zone::Hand);
        pool(&mut state, player, &[W], 1);
        cast(&mut state, remove, &[Target::Object(dress)]);
        let question = settle(&mut state);
        assert!(matches!(
            question,
            Some(Decision::ChooseEffectOption { source: asked, option_count: 5, .. })
                if asked == source
        ));
        let mut owed = restored(&state);
        assert_eq!(choices(&mut owed, true, None, &[RED]), [(source, 5)]);
        check_red(&owed, player, blast, true, "a color it owes");

        // The same save, but Dress Down was cast before the Painter entered.
        let mut entries = 0;
        for event in state.engine.event_history.iter_mut() {
            if let CommittedEvent::ZoneChange {
                object,
                from,
                to: Zone::Battlefield,
                ..
            } = event
            {
                if *object == dress {
                    *from = Zone::Stack;
                    entries += 1;
                }
            }
        }
        assert_eq!(entries, 1);
        let mut old = restored(&state);
        never_chooses(&mut old, source, "after loading");
        check_red(&old, player, blast, false, "after loading");
        pass_until(&mut old, |s| s.active_player != player);
    }
}

/// Liquimetal Coating and Oko take the ability of a Dress Down. The history can't
/// tell when that happened, so a Painter that entered beside it, before or after, is
/// asked as before.
#[test]
fn issue1449_a_painter_beside_a_dress_down_without_its_ability_is_asked_as_before() {
    for player in [P0, P1] {
        for painter_first in [false, true] {
            let mut state = main_phase(player);
            let dress = cast_dress_down(&mut state, player);
            let early = painter_first.then(|| cast_without_ability(&mut state, player));
            let coating = put(&mut state, player, "Liquimetal Coating", Zone::Battlefield);
            activate(&mut state, coating, 0, &[Target::Object(dress)]);
            settled(&mut state);
            let oko = entered(&mut state, player, "Oko, Thief of Crowns");
            activate(&mut state, oko, 1, &[Target::Object(dress)]);
            settled(&mut state);
            let source = early.unwrap_or_else(|| cast_without_ability(&mut state, player));
            // Oko's Elk is no longer an enchantment or artifact.
            let bolt = put(&mut state, player, "Lightning Bolt", Zone::Hand);
            pool(&mut state, player, &[R], 0);
            cast(&mut state, bolt, &[Target::Object(dress)]);
            assert_eq!(
                choices(&mut state, true, None, &[RED]),
                [(source, 5)],
                "the Painter first: {painter_first}"
            );
            assert_eq!(zone(&state, dress), Zone::Graveyard);
        }
    }
}

/// A Painter that dies as a copy of Enduring Innocence returns as an
/// enchantment that isn't a creature. Dress Down is in play by then but doesn't
/// affect it, so it owes a color. The question comes once Dress Down is gone.
#[test]
fn issue1449_a_painter_that_returns_as_an_enchantment_still_chooses() {
    for player in [P0, P1] {
        let other = player.opponent();
        let mut state = main_phase(player);
        let blast = put(&mut state, player, "Blue Elemental Blast", Zone::Hand);
        let source = painter(&mut state, W);
        let innocence = entered(&mut state, player, "Enduring Innocence");
        let saheeli = entered(&mut state, player, "Saheeli, Sublime Artificer");
        let targets = [Target::Object(source), Target::Object(innocence)];
        activate(&mut state, saheeli, 0, &targets);
        settled(&mut state);
        assert_eq!(engine::effective_name(&state, source), "Enduring Innocence");

        let bolt = put(&mut state, other, "Lightning Bolt", Zone::Hand);
        act(&mut state, Action::Pass);
        pool(&mut state, other, &[R], 0);
        cast(&mut state, bolt, &[Target::Object(source)]);
        pass_until(&mut state, |s| zone(s, source) == Zone::Graveyard);
        assert_eq!(state.stack.len(), 1, "it returns");
        let dress = put(&mut state, other, DRESS, Zone::Hand);
        act(&mut state, Action::Pass);
        pool(&mut state, other, &[U], 1);
        cast(&mut state, dress, &[]);
        settled(&mut state);
        assert_eq!(zone(&state, dress), Zone::Battlefield);
        assert_eq!(zone(&state, source), Zone::Battlefield);
        assert_eq!(engine::effective_name(&state, source), PAINTER);
        assert!(!has_type(&state, source, CardType::Creature));
        assert_eq!(chosen(&state, source), None);

        assert_eq!(
            disenchant_and_choose(&mut state, true, dress),
            [(source, 5)]
        );
        assert_eq!(chosen(&state, source), Some(R));
        check_red(&state, player, blast, true, "an enchantment");
    }
}

/// A Dress Down that has come and gone, cast or not, changes nothing for a Painter
/// that enters later.
#[test]
fn issue1449_a_dress_down_that_left_before_takes_no_choice() {
    for player in [P0, P1] {
        for was_cast in [false, true] {
            let mut state = main_phase(player);
            let blast = put(&mut state, player, "Blue Elemental Blast", Zone::Hand);
            let dress = if was_cast {
                cast_dress_down(&mut state, player)
            } else {
                entered(&mut state, player, DRESS)
            };
            disenchant(&mut state, dress);
            let source = put(&mut state, player, PAINTER, Zone::Hand);
            pool(&mut state, player, &[], 2);
            cast(&mut state, source, &[]);
            assert_eq!(choices(&mut state, true, None, &[RED]), [(source, 5)]);
            check_red(&state, player, blast, true, "after Dress Down");
        }
    }
}

/// The opponent of `player` has a face-down `hidden` card in play, and casts a Dress
/// Down while the Painter of `player` is on the stack. Gives what `player` sees with
/// the Painter in play, and after that Dress Down was sacrificed in the end step.
fn painter_beside_a_face_down_card(
    player: PlayerId,
    reload: bool,
    hidden: &str,
) -> [(serde_json::Value, Decision); 2] {
    let other = player.opponent();
    let mut state = main_phase(other);
    let face_down = manifests_for_the_opponent(&mut state, other, hidden);
    let source = put(&mut state, player, PAINTER, Zone::Hand);
    let dress = put(&mut state, other, DRESS, Zone::Hand);
    pool(&mut state, player, &[], 2);
    cast(&mut state, source, &[]);
    act(&mut state, Action::Pass);
    pool(&mut state, other, &[U], 1);
    cast(&mut state, dress, &[]);
    settled(&mut state);
    for object in [face_down, source, dress] {
        assert_eq!(zone(&state, object), Zone::Battlefield, "{hidden}");
    }
    if reload {
        state = restored(&state);
    }
    let under = seen_by(&state, player);
    never_chooses(&mut state, source, hidden);
    pass_until(&mut state, |s| zone(s, dress) == Zone::Graveyard);
    let after = seen_by(&state, player);
    never_chooses(&mut state, source, hidden);
    assert_eq!(zone(&state, face_down), Zone::Battlefield, "{hidden}");
    assert!(state.objects.get(face_down).v4.face_down_v1.is_some());
    [under, after]
}

/// A Painter that was cast under a Dress Down isn't asked for a color, whatever
/// face-down cards are in play. A question only for a face-down Dress Down would name
/// that card. The Painter's controller sees the same for each hidden card.
#[test]
fn issue1449_a_face_down_dress_down_does_not_show_itself() {
    for player in [P0, P1] {
        for reload in [false, true] {
            let [dress, others @ ..] = [DRESS, "Seal of Cleansing", "Mother of Runes"]
                .map(|hidden| painter_beside_a_face_down_card(player, reload, hidden));
            for other in others {
                assert_eq!(other, dress, "{player:?}, reload: {reload}");
            }
        }
    }
}
