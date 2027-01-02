//! The land side of a modal card that is played under Blood Moon, Magus of the
//! Moon, Harbinger of the Seas or Alpine Moon (#1752). It has lost "you may pay
//! 3 life. If you don't, it enters tapped." as it enters (614.12).

use super::*;
use mtg_kernel::eternal_sideboard_s1g_v1::{alpine_name_options, alpine_option_name};
use mtg_kernel::priority_action_windows_v1::SeatPriorityWindowsV1;
use mtg_kernel::state::ObjectLinkV4;
use mtg_kernel::surface_v2::{
    HarnessSurfaceV2, PriorityModeV1, SuppressionAuditMode, SurfaceAction, SurfaceDecision,
};

const BLOOD: &str = "Blood Moon";
const MAGUS: &str = "Magus of the Moon";
const HARBINGER: &str = "Harbinger of the Seas";
const ALPINE: &str = "Alpine Moon";
const SMASHING: &str = "Shatterskull Smashing";
const ERUPTION: &str = "Sundering Eruption";
const STUPOR: &str = "Sink into Stupor";
const ENCHANTER: &str = "Witch Enchanter";
const TRAWLER: &str = "Boggart Trawler";
const BRIDGEWORKS: &str = "Bridgeworks Battle";

/// A Moon, whether the player of the land controls it, and the modal card. The
/// first six are plays of Legacy Red Stompy and Legacy 8-Cast, alone or against
/// each other. For the seventh, Legacy Sneak and Show names the opponent's land.
/// The last two are the other land sides with the same question.
const PLAYS: [(&str, bool, &str); 9] = [
    (BLOOD, true, SMASHING),
    (BLOOD, false, ERUPTION),
    (MAGUS, true, ERUPTION),
    (MAGUS, false, SMASHING),
    (HARBINGER, true, STUPOR),
    (HARBINGER, false, STUPOR),
    (ALPINE, false, ENCHANTER),
    (BLOOD, false, TRAWLER),
    (MAGUS, false, BRIDGEWORKS),
];

fn main_phase(actor: PlayerId) -> GameState {
    let mut state = plains();
    state.active_player = actor;
    state.priority_player = actor;
    state
}

fn land_side(card: &str) -> &'static str {
    def(card).transform_face.as_ref().unwrap().name
}

fn reloaded(state: &GameState) -> GameState {
    let loaded: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(&loaded, state);
    loaded
}

/// Plays on from here twice: as it is, and saved and loaded first.
fn replay(mut live: GameState, play: impl Fn(&mut GameState)) {
    let mut loaded = reloaded(&live);
    for state in [&mut live, &mut loaded] {
        play(state);
    }
    assert_eq!(live, loaded);
}

/// `actor` or the opponent casts `moon` in their own turn, and Alpine Moon names
/// `land`. Then it is `actor`'s main phase.
fn under_a_moon(actor: PlayerId, moon: &str, own: bool, land: &str) -> GameState {
    let caster = if own { actor } else { actor.opponent() };
    let mut state = main_phase(caster);
    let card = put(&mut state, caster, moon, Zone::Hand);
    match moon {
        BLOOD | MAGUS => pool(&mut state, caster, &[ManaColor::R], 2),
        HARBINGER => pool(&mut state, caster, &[ManaColor::U; 2], 1),
        ALPINE => pool(&mut state, caster, &[ManaColor::R], 0),
        other => panic!("{other} is not in these tests"),
    }
    cast(&mut state, card, &[]);
    if moon == ALPINE {
        match settle(&mut state) {
            Some(Decision::ChooseEffectOption { player, source, .. }) => {
                assert_eq!((player, source), (caster, card));
            }
            other => panic!("expected the name choice, got {other:?}"),
        }
        let option = (0..u16::try_from(alpine_name_options().len()).unwrap())
            .find(|&option| alpine_option_name(option) == Some(land))
            .unwrap();
        act(&mut state, Action::ChooseEffectOption(option));
    }
    settled(&mut state);
    assert_eq!(zone(&state, card), Zone::Battlefield);
    if !own {
        to_next_main(&mut state, actor);
    }
    state
}

fn expect_life_question(state: &mut GameState, actor: PlayerId, land: ObjectId, options: u16) {
    match next(state) {
        Decision::ChooseEffectOption {
            player,
            source,
            option_count,
        } => assert_eq!((player, source, option_count), (actor, land, options)),
        other => panic!("expected the life question, got {other:?}"),
    }
}

/// The land side of `card` is in play untapped, `actor` has priority and still
/// has `before` life.
fn check_untapped(state: &mut GameState, actor: PlayerId, land: ObjectId, card: &str, before: i32) {
    assert!(matches!(
        next(state),
        Decision::CastSpellOrPass { player, .. } if player == actor
    ));
    let live = state.objects.get(land);
    assert_eq!((live.zone, live.v4.face_index), (Zone::Battlefield, 1));
    assert!(!live.tapped, "{card}");
    assert_eq!(engine::effective_name(state, land), land_side(card));
    assert_eq!(life(state, actor), before, "{card}");
    assert_eq!(state.players[actor.index()].lands_played_this_turn, 1);
}

/// Blood Moon and Magus make the land a Mountain, and Harbinger an Island. Alpine
/// Moon takes all its abilities. So it enters untapped and nobody is asked, also a
/// player who couldn't pay 3 life.
#[test]
fn issue1752_a_land_side_enters_untapped_under_a_moon() {
    for actor in [P0, P1] {
        for (moon, own, card) in PLAYS {
            for before in [20, 3, 2] {
                let mut state = under_a_moon(actor, moon, own, land_side(card));
                state.players[actor.index()].life = before;
                let land = put(&mut state, actor, card, Zone::Hand);
                replay(state, |state| {
                    act(state, Action::PlayLand(land));
                    check_untapped(state, actor, land, card, before);
                    let becomes = match moon {
                        BLOOD | MAGUS => Some(Subtype::Mountain),
                        HARBINGER => Some(Subtype::Island),
                        _ => None,
                    };
                    for subtype in [Subtype::Mountain, Subtype::Island] {
                        assert_eq!(
                            has_subtype(state, land, subtype),
                            becomes == Some(subtype),
                            "{moon}, {card}"
                        );
                    }
                    replay(state.clone(), |state| {
                        check_untapped(state, actor, land, card, before);
                        to_next_main(state, actor.opponent());
                        assert!(!state.objects.get(land).tapped);
                        assert_eq!(life(state, actor), before);
                    });
                });
            }
        }
    }
}

/// The question keeps its land in the `e3` record. Without a question, a game that
/// has no such record doesn't get one.
#[test]
fn issue1752_a_land_side_under_a_moon_leaves_no_e3_record() {
    for actor in [P0, P1] {
        for (moon, own, card) in PLAYS {
            let mut state = under_a_moon(actor, moon, own, land_side(card));
            let record = |state: &GameState| {
                let eternal = state.eternal_v1.as_ref()?;
                eternal.e3.clone()
            };
            assert!(record(&state).is_none(), "{moon}, {card}");
            let land = put(&mut state, actor, card, Zone::Hand);
            act(&mut state, Action::PlayLand(land));
            check_untapped(&mut state, actor, land, card, 20);
            assert!(record(&state).is_none(), "{moon}, {card}");
        }
    }
}

/// Root Maze: "Artifacts and lands enter the battlefield tapped." That still taps
/// a land side under Blood Moon, without the question about life. In an older save
/// that is at the question, no answer untaps the land or costs life.
#[test]
fn issue1752_root_maze_still_taps_a_land_side_under_a_moon() {
    for actor in [P0, P1] {
        for card in [TRAWLER, SMASHING] {
            let mut state = under_a_moon(actor, BLOOD, false, land_side(card));
            put(&mut state, actor.opponent(), "Root Maze", Zone::Battlefield);
            let land = put(&mut state, actor, card, Zone::Hand);
            let check = |state: &mut GameState| {
                assert!(matches!(
                    next(state),
                    Decision::CastSpellOrPass { player, .. } if player == actor
                ));
                let live = state.objects.get(land);
                assert_eq!((live.zone, live.v4.face_index), (Zone::Battlefield, 1));
                assert!(live.tapped, "{actor:?}, {card}");
                assert_eq!(life(state, actor), 20, "{actor:?}, {card}");
            };
            act(&mut state, Action::PlayLand(land));
            let mut asked = state.clone();
            replay(state, check);

            let entering = ObjectLinkV4 {
                object: land,
                zone_change_count: asked.objects.get(land).zone_change_count,
            };
            let eternal = asked.eternal_v1.get_or_insert_with(Default::default);
            let e3 = eternal.e3.get_or_insert_with(Default::default);
            e3.springs_entering = vec![entering];
            expect_life_question(&mut asked, actor, land, 2);
            for option in [0, 1] {
                replay(asked.clone(), |state| {
                    act(state, Action::ChooseEffectOption(option));
                    check(state);
                });
            }
        }
    }
}

/// The question stays without a Moon, beside an Alpine Moon that names another
/// land, and beside your own Alpine Moon. With 2 life the only answer is not to
/// pay. With 3 life you can pay, and then you lose the game.
#[test]
fn issue1752_a_land_side_still_asks_for_life_if_no_moon_affects_it() {
    for actor in [P0, P1] {
        for card in [SMASHING, ERUPTION, STUPOR, ENCHANTER, TRAWLER, BRIDGEWORKS] {
            for alpine in [None, Some((false, "Volcanic Island")), Some((true, card))] {
                for (before, pay) in [(20, true), (20, false), (3, true), (3, false), (2, false)] {
                    let mut state = match alpine {
                        None => main_phase(actor),
                        Some((own, named)) => {
                            let named = if named == card {
                                land_side(card)
                            } else {
                                named
                            };
                            under_a_moon(actor, ALPINE, own, named)
                        }
                    };
                    state.players[actor.index()].life = before;
                    let land = put(&mut state, actor, card, Zone::Hand);
                    act(&mut state, Action::PlayLand(land));
                    let options = if before == 2 { 1 } else { 2 };
                    expect_life_question(&mut state, actor, land, options);
                    replay(state, |state| {
                        act(state, Action::ChooseEffectOption(u16::from(pay)));
                        let paid = if pay { 3 } else { 0 };
                        assert_eq!(life(state, actor), before - paid, "{card}");
                        assert_eq!(state.objects.get(land).tapped, !pay, "{card}");
                        if before == paid {
                            let decision = engine::advance_until_decision(state);
                            assert!(
                                matches!(
                                    decision,
                                    Decision::GameOver { winner } if winner == Some(actor.opponent())
                                ),
                                "{card}: {decision:?}"
                            );
                        } else {
                            settled(state);
                            assert_eq!(engine::effective_name(state, land), land_side(card));
                        }
                    });
                }
            }
        }
    }
}

/// The 2 life question of Steam Vents uses the same list, and doesn't change. It
/// already wasn't asked under Blood Moon.
#[test]
fn issue1752_a_shockland_asks_as_before() {
    for actor in [P0, P1] {
        for pay in [true, false] {
            let mut state = main_phase(actor);
            let vents = put(&mut state, actor, "Steam Vents", Zone::Hand);
            act(&mut state, Action::PlayLand(vents));
            expect_life_question(&mut state, actor, vents, 2);
            replay(state, |state| {
                act(state, Action::ChooseEffectOption(u16::from(pay)));
                settled(state);
                assert_eq!(state.objects.get(vents).tapped, !pay);
                assert_eq!(life(state, actor), if pay { 18 } else { 20 });
            });
        }

        let mut state = under_a_moon(actor, BLOOD, false, "");
        let vents = put(&mut state, actor, "Steam Vents", Zone::Hand);
        replay(state, |state| {
            act(state, Action::PlayLand(vents));
            settled(state);
            assert!(!state.objects.get(vents).tapped);
            assert_eq!(life(state, actor), 20);
        });
    }
}

// ---- What the two old answers left --------------------------------------------

/// The game as it was before #1752 once `actor` had paid 3 life, or hadn't.
fn answered(state: &GameState, actor: PlayerId, land: ObjectId, paid: bool) -> GameState {
    let mut old = state.clone();
    let result = if paid {
        ProposedEvent::life_loss(actor, 3)
    } else {
        ProposedEvent::tap(land)
    };
    event::propose_and_commit(&mut old, result);
    assert_eq!(old.objects.get(land).tapped, !paid);
    assert_eq!(life(&old, actor), if paid { 17 } else { 20 });
    old
}

/// `new` offers all that `old` offers. If `same`, it offers nothing else.
fn check_menus(new: &mut GameState, old: &mut GameState, same: bool, context: &str) {
    let (new, old) = (next(new), next(old));
    if same {
        assert_eq!(new, old, "{context}");
        return;
    }
    match (new, old) {
        (
            Decision::CastSpellOrPass {
                player,
                castable_spells,
                mana_abilities,
                land_drops,
                activatable_abilities,
                plot_actions,
            },
            Decision::CastSpellOrPass {
                player: old_player,
                castable_spells: old_spells,
                mana_abilities: old_mana,
                land_drops: old_lands,
                activatable_abilities: old_abilities,
                plot_actions: old_plots,
            },
        ) => {
            assert_eq!(player, old_player, "{context}");
            for (now, before) in [
                (castable_spells, old_spells),
                (mana_abilities, old_mana),
                (land_drops, old_lands),
                (plot_actions, old_plots),
            ] {
                assert!(
                    before.iter().all(|card| now.contains(card)),
                    "{context}: {before:?} became {now:?}"
                );
            }
            assert!(
                old_abilities
                    .iter()
                    .all(|ability| activatable_abilities.contains(ability)),
                "{context}: {old_abilities:?} became {activatable_abilities:?}"
            );
        }
        (new, old) => assert_eq!(new, old, "{context}"),
    }
}

/// `actor` has played the land side of `card` under `moon`, with `green` mana
/// floating and Spinewoods Paladin in hand. The Paladin's plot costs four mana.
fn before_the_plot(
    actor: PlayerId,
    (moon, own, card): (&str, bool, &str),
    green: usize,
    bolts: bool,
) -> (GameState, ObjectId, ObjectId) {
    let mut state = under_a_moon(actor, moon, own, land_side(card));
    let land = put(&mut state, actor, card, Zone::Hand);
    let paladin = put(&mut state, actor, "Spinewoods Paladin", Zone::Hand);
    if bolts {
        for player in [actor, actor.opponent()] {
            put(&mut state, player, "Lightning Bolt", Zone::Hand);
            put(&mut state, player, "Mountain", Zone::Battlefield);
        }
    }
    pool(&mut state, actor, &vec![ManaColor::G; green], 0);
    act(&mut state, Action::PlayLand(land));
    (state, land, paladin)
}

/// From the land drop to `actor`'s next main phase, every menu of both players
/// has all that it had after either old answer. After the old payment the menus
/// are the same. After the old "no" they are the same once the land has untapped.
#[test]
fn issue1752_later_menus_offer_all_that_either_old_answer_left() {
    for actor in [P0, P1] {
        for play in PLAYS {
            for green in [4, 3] {
                for paid in [true, false] {
                    let (state, land, paladin) = before_the_plot(actor, play, green, true);
                    let old = answered(&state, actor, land, paid);
                    let loaded = (reloaded(&state), reloaded(&old));
                    for (mut new, mut old) in [(state, old), loaded] {
                        let mut left = false;
                        for menu in 0..200 {
                            let context = format!("{actor:?}, {play:?}, {green}, {paid}, {menu}");
                            let same = !old.objects.get(land).tapped;
                            assert!(same || !paid, "{context}");
                            check_menus(&mut new, &mut old, same, &context);
                            assert_eq!(
                                (new.active_player, new.step),
                                (old.active_player, old.step),
                                "{context}"
                            );
                            if menu == 0 && green == 4 {
                                match next(&mut new) {
                                    Decision::CastSpellOrPass { plot_actions, .. } => {
                                        assert_eq!(plot_actions, [paladin], "{context}")
                                    }
                                    other => panic!("{context}: {other:?}"),
                                }
                            }
                            left |= new.active_player != actor;
                            if left && new.active_player == actor && new.step == Step::Main1 {
                                assert!(same, "{context}");
                                break;
                            }
                            let action = match next(&mut new) {
                                Decision::CastSpellOrPass { .. } => Action::Pass,
                                Decision::DeclareAttackers { .. } => {
                                    Action::DeclareAttackers(Vec::new())
                                }
                                other => first_answer(other),
                            };
                            act(&mut new, action.clone());
                            act(&mut old, action);
                            assert!(menu < 199, "{context}: the turn doesn't come");
                        }
                    }
                }
            }
        }
    }
}

/// The land can be tapped for red mana at once. That casts Lightning Bolt as it
/// did after the old payment, and couldn't be done after the old "no".
#[test]
fn issue1752_the_untapped_mountain_pays_for_a_spell() {
    for actor in [P0, P1] {
        let play = (BLOOD, true, SMASHING);
        let (state, land, _) = before_the_plot(actor, play, 0, false);
        let paid = answered(&state, actor, land, true);
        let tapped = answered(&state, actor, land, false);
        for (state, usable) in [(state, true), (paid, true), (tapped, false)] {
            replay(state, |state| {
                let bolt = put(state, actor, "Lightning Bolt", Zone::Hand);
                match next(state) {
                    Decision::CastSpellOrPass { mana_abilities, .. } => {
                        assert_eq!(mana_abilities.contains(&land), usable)
                    }
                    other => panic!("expected priority, got {other:?}"),
                }
                if usable {
                    act(state, Action::ActivateManaAbility(land));
                    assert_eq!(mana(state, actor, ManaColor::R), 1);
                    cast(state, bolt, &[Target::Player(actor.opponent())]);
                    settled(state);
                    assert_eq!(life(state, actor.opponent()), 17);
                }
            });
        }
    }
}

/// Whether a player who sees the game through `windows` can plot `paladin` this
/// turn. They pass at every other question and plot it if they can.
fn can_plot_through(state: &GameState, windows: SeatPriorityWindowsV1, paladin: ObjectId) -> bool {
    let mut state = state.clone();
    let actor = state.active_player;
    let mut surface = if windows == SeatPriorityWindowsV1::EngineWindowsV1 {
        HarnessSurfaceV2::new_with_priority_mode_v1(
            PriorityModeV1::EngineWindowsV1,
            SuppressionAuditMode::Full,
        )
    } else {
        let mut surface = HarnessSurfaceV2::new();
        surface.set_action_window_seats_v1([windows; 2]).unwrap();
        surface
    };
    for _ in 0..50 {
        let decision = surface.next_decision(&mut state);
        if state.active_player != actor {
            return false;
        }
        let plots = match decision {
            SurfaceDecision::Decision(Decision::CastSpellOrPass { plot_actions, .. }) => {
                plot_actions.contains(&paladin)
            }
            other => panic!("{windows:?}: {other:?}"),
        };
        let action = if plots {
            Action::PlotSpell(paladin)
        } else {
            Action::Pass
        };
        surface
            .apply(&mut state, SurfaceAction::Action(action))
            .unwrap();
        if plots {
            assert_eq!(zone(&state, paladin), Zone::Exile);
            return true;
        }
    }
    panic!("{windows:?}: the turn doesn't end");
}

/// Every priority mode that let the player plot Spinewoods Paladin after either
/// old answer still does, with four mana and with three, and with or without
/// another spell to cast. With four mana, the engine's own windows and
/// `ActionWindowsV1` always offer the plot.
#[test]
fn issue1752_no_mode_loses_a_plot_that_either_old_answer_left() {
    use SeatPriorityWindowsV1::{
        ActionWindowsEndStepV1, ActionWindowsV1, EngineWindowsV1, HarnessV2,
    };
    for actor in [P0, P1] {
        for (own, card) in [(true, SMASHING), (false, ERUPTION)] {
            for green in [4, 3] {
                for bolts in [true, false] {
                    let (state, land, paladin) =
                        before_the_plot(actor, (BLOOD, own, card), green, bolts);
                    let paid = answered(&state, actor, land, true);
                    let tapped = answered(&state, actor, land, false);
                    for windows in [
                        HarnessV2,
                        ActionWindowsEndStepV1,
                        ActionWindowsV1,
                        EngineWindowsV1,
                    ] {
                        let context = format!("{actor:?}, {card}, {green}, {bolts}, {windows:?}");
                        let [now, after_paying, after_no] = [&state, &paid, &tapped].map(|game| {
                            let live = can_plot_through(game, windows, paladin);
                            let loaded = can_plot_through(&reloaded(game), windows, paladin);
                            assert_eq!(live, loaded, "{context}");
                            live
                        });
                        assert_eq!(now, after_paying, "{context}");
                        assert!(now || !after_no, "{context}");
                        if green == 4 && matches!(windows, ActionWindowsV1 | EngineWindowsV1) {
                            assert!(now, "{context}");
                        }
                    }
                }
            }
        }
    }
}

// ---- Older saves --------------------------------------------------------------

/// A game saved before #1752 can be at the question under a Moon. The test doesn't
/// load a file from an older program: it writes that question into the game as the
/// land enters, and saves once it is asked. It can be answered right after loading
/// or after it is asked again. The land stays untapped either way, and nobody pays.
/// Then the game is the same as one that never asked: the land has triggered
/// Tireless Tracker once. A player with 2 life is offered only the first answer, as
/// before.
#[test]
fn issue1752_an_older_save_at_the_question_plays_on() {
    for actor in [P0, P1] {
        for (moon, own, card) in PLAYS {
            for (before, option) in [(20, 0), (20, 1), (2, 0)] {
                let mut state = under_a_moon(actor, moon, own, land_side(card));
                state.players[actor.index()].life = before;
                put(&mut state, actor, "Tireless Tracker", Zone::Battlefield);
                let land = put(&mut state, actor, card, Zone::Hand);
                act(&mut state, Action::PlayLand(land));
                let entering = ObjectLinkV4 {
                    object: land,
                    zone_change_count: state.objects.get(land).zone_change_count,
                };
                // An answered question leaves an empty list behind.
                let eternal = state.eternal_v1.get_or_insert_with(Default::default);
                let e3 = eternal.e3.get_or_insert_with(Default::default);
                assert!(e3.springs_entering.is_empty());

                let options = if before == 2 { 1 } else { 2 };
                let mut asked = state.clone();
                let eternal = asked.eternal_v1.as_mut().unwrap();
                eternal.e3.as_mut().unwrap().springs_entering = vec![entering];
                expect_life_question(&mut asked, actor, land, options);
                let saved = serde_json::to_vec(&asked).unwrap();
                let loaded: GameState = serde_json::from_slice(&saved).unwrap();
                let mut asked_again: GameState = serde_json::from_slice(&saved).unwrap();
                expect_life_question(&mut asked_again, actor, land, options);
                if before == 2 {
                    let mut refused = asked_again.clone();
                    assert!(engine::step(&mut refused, Action::ChooseEffectOption(1)).is_err());
                    expect_life_question(&mut refused, actor, land, options);
                }

                check_untapped(&mut state, actor, land, card, before);
                settled(&mut state);
                assert_eq!(named(&state, actor, "Clue Token").len(), 1);
                for mut older in [asked, loaded, asked_again] {
                    engine::step(&mut older, Action::ChooseEffectOption(option)).unwrap();
                    check_untapped(&mut older, actor, land, card, before);
                    settled(&mut older);
                    assert_eq!(named(&older, actor, "Clue Token").len(), 1);
                    assert_eq!(older, state, "{moon}, {card}");
                }
            }
        }
    }
}
